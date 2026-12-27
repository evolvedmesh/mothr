/* mothr-media: see media.h. */

#include "media.h"

#include <limits.h>
#include <stdio.h>
#include <string.h>

#include <libavcodec/avcodec.h>
#include <libavutil/hwcontext.h>
#include <libavutil/imgutils.h>
#include <libavutil/opt.h>

struct mm_enc {
    AVCodecContext *ctx;
    AVFrame *frame;   /* the picture as handed over (NV12, in memory) */
    AVFrame *hw;      /* its copy on the GPU, for encoders that take only that (VA-API) */
    AVPacket *pkt;
    int dynamic_bitrate;
    int fps;
};

struct mm_dec {
    AVCodecContext *ctx;
    AVPacket *pkt;
    AVFrame *frame;
    AVFrame *sw;      /* a hardware picture copied to memory */
    enum AVPixelFormat hw_format;
    uint8_t *buf;
    int buf_size;
};

static void say(char *err, int errlen, const char *what, int code) {
    if (!err || errlen <= 0)
        return;
    if (code < 0) {
        char why[AV_ERROR_MAX_STRING_SIZE] = {0};
        av_strerror(code, why, sizeof why);
        snprintf(err, (size_t)errlen, "%s: %s", what, why);
    } else {
        snprintf(err, (size_t)errlen, "%s", what);
    }
}

static void quiet(void) {
    static int done;
    if (!done) {
        /* Probing an encoder a computer lacks (NVENC without NVIDIA) is expected: errors come
         * back through `err`, not the log. */
        av_log_set_level(AV_LOG_FATAL);
        done = 1;
    }
}

MM_API int32_t mm_abi(void) {
    return MM_ABI;
}

/* ------------------------------------------------------------------ encoding */

static void set(AVCodecContext *ctx, const char *key, const char *value) {
    /* An option a version or a driver lacks is no reason to fail. */
    av_opt_set(ctx->priv_data, key, value, 0);
}

static void tune(AVCodecContext *ctx, const char *name) {
    if (!strcmp(name, "h264_nvenc")) {
        /* Ultra-low-latency tuning: no lookahead, no reordering, one frame in, one out. Capped
         * VBR everywhere: an easy frame (typing, a cursor) costs what it needs, not the cap.
         * p2 takes half as long as p3 (3 ms against 5.6 for 1440p on an RTX 4070) for about 1 dB. */
        set(ctx, "preset", "p2");
        set(ctx, "tune", "ull");
        set(ctx, "rc", "vbr");
        set(ctx, "multipass", "disabled");
        set(ctx, "zerolatency", "1");
        set(ctx, "delay", "0");
        set(ctx, "forced-idr", "1");
        set(ctx, "spatial-aq", "1");
        set(ctx, "profile", "high");
    } else if (!strcmp(name, "h264_vaapi")) {
        set(ctx, "rc_mode", "VBR");
        set(ctx, "async_depth", "1");
        set(ctx, "sei", "0");
        set(ctx, "profile", "high");
    } else if (!strcmp(name, "h264_amf")) {
        set(ctx, "usage", "ultralowlatency");
        set(ctx, "quality", "speed");
        set(ctx, "rc", "vbr_latency");
        set(ctx, "latency", "1");
        set(ctx, "header_insertion_mode", "idr");
        set(ctx, "profile", "high");
    } else if (!strcmp(name, "h264_mf")) {
        set(ctx, "rate_control", "pc_vbr");
        set(ctx, "scenario", "display_remoting");
        set(ctx, "hw_encoding", "1");
    } else if (!strcmp(name, "h264_videotoolbox")) {
        set(ctx, "realtime", "1");
        set(ctx, "prio_speed", "1");
        set(ctx, "allow_sw", "0");
        set(ctx, "profile", "high");
    }
}

static void rate(AVCodecContext *ctx, int bitrate, int fps) {
    ctx->bit_rate = bitrate;
    ctx->rc_max_rate = bitrate;
    /* Two frames' worth: a burst (a full frame, a scroll) goes out without waiting long. */
    ctx->rc_buffer_size = (int)((int64_t)bitrate * 2 / (fps > 0 ? fps : 60));
}

MM_API mm_enc *mm_enc_open(const char *name, int32_t width, int32_t height, int32_t fps, int32_t bitrate, char *err, int32_t errlen) {
    quiet();
    const AVCodec *codec = avcodec_find_encoder_by_name(name);
    if (!codec) {
        say(err, errlen, "this build has no such encoder", 0);
        return NULL;
    }
    mm_enc *e = av_mallocz(sizeof *e);
    if (!e)
        return NULL;
    e->fps = fps > 0 ? fps : 60;
    e->ctx = avcodec_alloc_context3(codec);
    e->frame = av_frame_alloc();
    e->pkt = av_packet_alloc();
    if (!e->ctx || !e->frame || !e->pkt) {
        say(err, errlen, "out of memory", 0);
        goto fail;
    }
    AVCodecContext *ctx = e->ctx;
    ctx->width = width;
    ctx->height = height;
    ctx->time_base = (AVRational){1, e->fps};
    ctx->framerate = (AVRational){e->fps, 1};
    ctx->pix_fmt = AV_PIX_FMT_NV12;
    /* No B-frames, and a full frame only when asked for. */
    ctx->max_b_frames = 0;
    ctx->gop_size = INT_MAX;
    ctx->flags |= AV_CODEC_FLAG_LOW_DELAY;
    ctx->color_range = AVCOL_RANGE_MPEG;
    ctx->colorspace = AVCOL_SPC_BT709;
    ctx->color_primaries = AVCOL_PRI_BT709;
    ctx->color_trc = AVCOL_TRC_BT709;
    rate(ctx, bitrate, e->fps);
    tune(ctx, name);
    e->dynamic_bitrate = !strcmp(name, "h264_nvenc");

    int rc;
    if (!strcmp(name, "h264_vaapi")) {
        /* VA-API encodes from pictures on the GPU: a pool of them to upload into. */
        AVBufferRef *device = NULL;
        rc = av_hwdevice_ctx_create(&device, AV_HWDEVICE_TYPE_VAAPI, NULL, NULL, 0);
        if (rc < 0) {
            say(err, errlen, "no VA-API device", rc);
            goto fail;
        }
        AVBufferRef *frames = av_hwframe_ctx_alloc(device);
        av_buffer_unref(&device);
        if (!frames) {
            say(err, errlen, "out of memory", 0);
            goto fail;
        }
        AVHWFramesContext *fc = (AVHWFramesContext *)frames->data;
        fc->format = AV_PIX_FMT_VAAPI;
        fc->sw_format = AV_PIX_FMT_NV12;
        fc->width = width;
        fc->height = height;
        fc->initial_pool_size = 4;
        rc = av_hwframe_ctx_init(frames);
        if (rc < 0) {
            av_buffer_unref(&frames);
            say(err, errlen, "VA-API can't hold these pictures", rc);
            goto fail;
        }
        ctx->hw_frames_ctx = frames;
        ctx->pix_fmt = AV_PIX_FMT_VAAPI;
        e->hw = av_frame_alloc();
        if (!e->hw)
            goto fail;
    }
    rc = avcodec_open2(ctx, codec, NULL);
    if (rc < 0) {
        say(err, errlen, "the encoder didn't start", rc);
        goto fail;
    }
    e->frame->format = AV_PIX_FMT_NV12;
    e->frame->width = width;
    e->frame->height = height;
    e->frame->color_range = AVCOL_RANGE_MPEG;
    e->frame->colorspace = AVCOL_SPC_BT709;
    e->frame->color_primaries = AVCOL_PRI_BT709;
    e->frame->color_trc = AVCOL_TRC_BT709;
    return e;
fail:
    mm_enc_close(e);
    return NULL;
}

MM_API int32_t mm_enc_send(mm_enc *e, const uint8_t *y, int32_t ystride, const uint8_t *uv, int32_t uvstride, int64_t pts, int32_t keyframe) {
    AVFrame *f = e->frame;
    /* The caller's memory, borrowed for this call: encoders that keep pictures (VA-API's
     * upload aside) copy them, since the frame has no buffer of its own to keep. */
    f->data[0] = (uint8_t *)y;
    f->linesize[0] = ystride;
    f->data[1] = (uint8_t *)uv;
    f->linesize[1] = uvstride;
    f->pts = pts;
    f->pict_type = keyframe ? AV_PICTURE_TYPE_I : AV_PICTURE_TYPE_NONE;
    int rc;
    if (e->hw) {
        av_frame_unref(e->hw);
        rc = av_hwframe_get_buffer(e->ctx->hw_frames_ctx, e->hw, 0);
        if (rc < 0)
            return rc;
        rc = av_hwframe_transfer_data(e->hw, f, 0);
        if (rc < 0)
            return rc;
        e->hw->pts = pts;
        e->hw->pict_type = f->pict_type;
        rc = avcodec_send_frame(e->ctx, e->hw);
    } else {
        /* A frame without buffers is copied by avcodec_send_frame into one of its own. */
        rc = avcodec_send_frame(e->ctx, f);
    }
    f->data[0] = f->data[1] = NULL;
    return rc == AVERROR(EAGAIN) ? 0 : rc;
}

MM_API int32_t mm_enc_receive(mm_enc *e, mm_packet *out) {
    av_packet_unref(e->pkt);
    int rc = avcodec_receive_packet(e->ctx, e->pkt);
    if (rc == AVERROR(EAGAIN) || rc == AVERROR_EOF)
        return 0;
    if (rc < 0)
        return rc;
    out->data = e->pkt->data;
    out->size = e->pkt->size;
    out->key = (e->pkt->flags & AV_PKT_FLAG_KEY) != 0;
    out->pts = e->pkt->pts;
    return 1;
}

MM_API int32_t mm_enc_bitrate(mm_enc *e, int32_t bitrate) {
    if (!e->dynamic_bitrate)
        return 0;
    rate(e->ctx, bitrate, e->fps);
    return 1;
}

MM_API void mm_enc_close(mm_enc *e) {
    if (!e)
        return;
    if (e->frame) {
        e->frame->data[0] = e->frame->data[1] = NULL;
        av_frame_free(&e->frame);
    }
    av_frame_free(&e->hw);
    av_packet_free(&e->pkt);
    avcodec_free_context(&e->ctx);
    av_free(e);
}

/* ------------------------------------------------------------------ decoding */

static enum AVPixelFormat pick_format(AVCodecContext *ctx, const enum AVPixelFormat *offered) {
    mm_dec *d = ctx->opaque;
    for (const enum AVPixelFormat *p = offered; *p != AV_PIX_FMT_NONE; p++)
        if (*p == d->hw_format)
            return *p;
    /* The hardware can't take this stream: decode it in software. */
    d->hw_format = AV_PIX_FMT_NONE;
    for (const enum AVPixelFormat *p = offered; *p != AV_PIX_FMT_NONE; p++) {
        const AVPixFmtDescriptor *desc = av_pix_fmt_desc_get(*p);
        if (desc && !(desc->flags & AV_PIX_FMT_FLAG_HWACCEL))
            return *p;
    }
    return AV_PIX_FMT_NONE;
}

MM_API mm_dec *mm_dec_open(const char *hw, char *err, int32_t errlen) {
    quiet();
    const AVCodec *codec = avcodec_find_decoder(AV_CODEC_ID_H264);
    if (!codec) {
        say(err, errlen, "this build has no H.264 decoder", 0);
        return NULL;
    }
    mm_dec *d = av_mallocz(sizeof *d);
    if (!d)
        return NULL;
    d->hw_format = AV_PIX_FMT_NONE;
    d->ctx = avcodec_alloc_context3(codec);
    d->pkt = av_packet_alloc();
    d->frame = av_frame_alloc();
    d->sw = av_frame_alloc();
    if (!d->ctx || !d->pkt || !d->frame || !d->sw) {
        say(err, errlen, "out of memory", 0);
        goto fail;
    }
    AVCodecContext *ctx = d->ctx;
    ctx->opaque = d;
    /* Every picture out as soon as it's decoded. */
    ctx->flags |= AV_CODEC_FLAG_LOW_DELAY;
    ctx->flags2 |= AV_CODEC_FLAG2_FAST;
    int rc;
    if (hw && *hw) {
        enum AVHWDeviceType type = av_hwdevice_find_type_by_name(hw);
        if (type == AV_HWDEVICE_TYPE_NONE) {
            say(err, errlen, "this build has no such hardware decoder", 0);
            goto fail;
        }
        for (int i = 0;; i++) {
            const AVCodecHWConfig *c = avcodec_get_hw_config(codec, i);
            if (!c)
                break;
            if ((c->methods & AV_CODEC_HW_CONFIG_METHOD_HW_DEVICE_CTX) && c->device_type == type) {
                d->hw_format = c->pix_fmt;
                break;
            }
        }
        if (d->hw_format == AV_PIX_FMT_NONE) {
            say(err, errlen, "H.264 can't be decoded on it", 0);
            goto fail;
        }
        rc = av_hwdevice_ctx_create(&ctx->hw_device_ctx, type, NULL, NULL, 0);
        if (rc < 0) {
            say(err, errlen, "no such device here", rc);
            goto fail;
        }
        ctx->get_format = pick_format;
        ctx->thread_count = 1;
    } else {
        /* Software: slices in parallel (frame threads would hold pictures back). */
        ctx->thread_type = FF_THREAD_SLICE;
        ctx->thread_count = 0;
    }
    rc = avcodec_open2(ctx, codec, NULL);
    if (rc < 0) {
        say(err, errlen, "the decoder didn't start", rc);
        goto fail;
    }
    return d;
fail:
    mm_dec_close(d);
    return NULL;
}

MM_API int32_t mm_dec_send(mm_dec *d, const uint8_t *data, int32_t size) {
    /* The decoder reads a little past the end: a padded copy. */
    int need = size + AV_INPUT_BUFFER_PADDING_SIZE;
    if (need > d->buf_size) {
        av_free(d->buf);
        d->buf = av_malloc((size_t)need);
        d->buf_size = d->buf ? need : 0;
        if (!d->buf)
            return AVERROR(ENOMEM);
    }
    memcpy(d->buf, data, (size_t)size);
    memset(d->buf + size, 0, AV_INPUT_BUFFER_PADDING_SIZE);
    av_packet_unref(d->pkt);
    d->pkt->data = d->buf;
    d->pkt->size = size;
    int rc = avcodec_send_packet(d->ctx, d->pkt);
    d->pkt->data = NULL;
    d->pkt->size = 0;
    return rc == AVERROR(EAGAIN) ? 0 : rc;
}

MM_API int32_t mm_dec_receive(mm_dec *d, mm_picture *pic) {
    av_frame_unref(d->frame);
    int rc = avcodec_receive_frame(d->ctx, d->frame);
    if (rc == AVERROR(EAGAIN) || rc == AVERROR_EOF)
        return 0;
    if (rc < 0)
        return rc;
    AVFrame *f = d->frame;
    int hardware = d->hw_format != AV_PIX_FMT_NONE && f->format == d->hw_format;
    if (hardware) {
        /* Into memory, as NV12 (what every one of these decoders gives for 8-bit 4:2:0). */
        av_frame_unref(d->sw);
        d->sw->format = AV_PIX_FMT_NV12;
        rc = av_hwframe_transfer_data(d->sw, f, 0);
        if (rc < 0)
            return rc;
        f = d->sw;
    }
    memset(pic, 0, sizeof *pic);
    pic->width = f->width;
    pic->height = f->height;
    pic->hardware = hardware;
    switch (f->format) {
    case AV_PIX_FMT_NV12:
        pic->format = MM_NV12;
        break;
    case AV_PIX_FMT_YUV420P:
    case AV_PIX_FMT_YUVJ420P:
        pic->format = MM_I420;
        break;
    default:
        return AVERROR_PATCHWELCOME;
    }
    for (int i = 0; i < 3; i++) {
        pic->planes[i] = f->data[i];
        pic->strides[i] = f->linesize[i];
    }
    return 1;
}

MM_API void mm_dec_close(mm_dec *d) {
    if (!d)
        return;
    av_frame_free(&d->frame);
    av_frame_free(&d->sw);
    av_packet_free(&d->pkt);
    avcodec_free_context(&d->ctx);
    av_free(d->buf);
    av_free(d);
}
