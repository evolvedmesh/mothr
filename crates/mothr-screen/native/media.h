/* mothr-media: hardware H.264 for Mothr's screen sharing, over a minimal FFmpeg build.
 *
 * The one place that touches FFmpeg. Mothr loads this library at run time
 * (mothr_screen::media); without it, or when no GPU can do the work, Mothr encodes and
 * decodes in software instead. Built by build.sh, next to this file.
 *
 * Pictures are NV12 (Y plane, then interleaved U and V at half size) or I420 (three planes),
 * BT.709, limited range. */

#ifndef MOTHR_MEDIA_H
#define MOTHR_MEDIA_H

#include <stdint.h>

#if defined(_WIN32)
#define MM_API __declspec(dllexport)
#else
#define MM_API __attribute__((visibility("default")))
#endif

/* Raised whenever a signature or a struct below changes. */
#define MM_ABI 1

#define MM_NV12 0
#define MM_I420 1

typedef struct mm_enc mm_enc;
typedef struct mm_dec mm_dec;

/* An encoded frame: Annex B, valid until the next call on its encoder. */
typedef struct mm_packet {
    const uint8_t *data;
    int32_t size;
    int32_t key;
    int64_t pts;
} mm_packet;

/* A decoded picture, valid until the next call on its decoder. */
typedef struct mm_picture {
    int32_t width;
    int32_t height;
    int32_t format;
    int32_t hardware;
    const uint8_t *planes[3];
    int32_t strides[3];
} mm_picture;

MM_API int32_t mm_abi(void);

/* Open the FFmpeg encoder `name` (h264_nvenc, h264_vaapi, h264_amf, h264_mf,
 * h264_videotoolbox) for NV12 pictures of width x height. NULL when the hardware or its driver
 * isn't there; `err` says why. */
MM_API mm_enc *mm_enc_open(const char *name, int32_t width, int32_t height, int32_t fps, int32_t bitrate, char *err, int32_t errlen);
/* Hand over a picture. `pts` comes back on its packet; `keyframe` makes it a full frame. */
MM_API int32_t mm_enc_send(mm_enc *e, const uint8_t *y, int32_t ystride, const uint8_t *uv, int32_t uvstride, int64_t pts, int32_t keyframe);
/* 1: `pkt` is the next encoded frame; 0: none ready; below 0: the encoder failed. */
MM_API int32_t mm_enc_receive(mm_enc *e, mm_packet *pkt);
/* Aim for `bitrate` from the next frame. 1 when the encoder follows it as it runs; 0 when it
 * can't (the caller reopens it to change). */
MM_API int32_t mm_enc_bitrate(mm_enc *e, int32_t bitrate);
MM_API void mm_enc_close(mm_enc *e);

/* Open an H.264 decoder on `hw` (cuda, vaapi, d3d11va, videotoolbox) or in software ("").
 * NULL when that hardware isn't there. */
MM_API mm_dec *mm_dec_open(const char *hw, char *err, int32_t errlen);
/* Hand over one frame's H.264 (Annex B). Below 0 when it couldn't be decoded. */
MM_API int32_t mm_dec_send(mm_dec *d, const uint8_t *data, int32_t size);
/* 1: `pic` is the next picture; 0: none ready; below 0: the decoder failed. */
MM_API int32_t mm_dec_receive(mm_dec *d, mm_picture *pic);
MM_API void mm_dec_close(mm_dec *d);

#endif
