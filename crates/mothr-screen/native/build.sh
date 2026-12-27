#!/usr/bin/env bash
# Builds mothr-media: a minimal, static FFmpeg (LGPL: H.264 and the GPUs' own encoders and
# decoders, nothing else) behind media.c's small C interface, as one library that Mothr loads at
# run time (mothr_screen::media). Without it, screen sharing encodes and decodes in software.
#
#   build.sh <target> <out-dir>
#
# target: linux-x64 (here), windows-x64 (cross-built here with mingw-w64), macos-arm64 or
# macos-x64 (on a Mac). Writes libmothr-media.so, mothr-media.dll or libmothr-media.dylib to
# <out-dir>, with licenses/ (FFmpeg's LGPL and NOTICE-media.md) to ship beside it. Sources are downloaded once, checked against their SHA-256, into $MOTHR_MEDIA_WORK
# (default: target/mothr-media in the repository).
#
# Needs: a C compiler, make, nasm (x86), pkg-config; on Linux the libva headers
# (libva-dev); for windows-x64 the x86_64-w64-mingw32 toolchain. Bash 3.2 (macOS) is enough.

set -euo pipefail

FFMPEG_VERSION=9.1
FFMPEG_SHA256=1a4d394ae63d190a526cd052eb4415c156b5c5e2df37efab41a7de0b8fde2433
# NVENC/NVDEC API 12.0: NVIDIA drivers 520 and newer (Linux), 522 (Windows).
NVHEADERS_VERSION=n12.0.16.1
NVHEADERS_SHA256=37e31c7ed0c9bf2da74646a3ec426c38a6d29e60b1fb7bff3e03a99b9412e050
AMF_VERSION=v1.5.3
AMF_SHA256=0f521ad98041f8001147cded4a660127f18b1c27a801a5cd691bda1fa48381be

target="${1:?usage: build.sh <linux-x64|windows-x64|macos-arm64|macos-x64> <out-dir>}"
out="${2:?usage: build.sh <target> <out-dir>}"
here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../../.." && pwd)"
work="${MOTHR_MEDIA_WORK:-$repo/target/mothr-media}"
jobs="$(getconf _NPROCESSORS_ONLN 2>/dev/null || echo 4)"
mkdir -p "$work/src" "$out"
out="$(cd "$out" && pwd)"

sha256() {
    if command -v sha256sum >/dev/null; then sha256sum "$1" | cut -d' ' -f1; else shasum -a 256 "$1" | cut -d' ' -f1; fi
}

# fetch <url> <file> <sha256>
fetch() {
    local file="$work/src/$2"
    if [ ! -f "$file" ] || [ "$(sha256 "$file")" != "$3" ]; then
        echo "mothr-media: downloading $2"
        curl -fsSL "$1" -o "$file.part"
        mv "$file.part" "$file"
    fi
    if [ "$(sha256 "$file")" != "$3" ]; then
        echo "mothr-media: $2 doesn't match its checksum" >&2
        exit 1
    fi
}

fetch "https://ffmpeg.org/releases/ffmpeg-$FFMPEG_VERSION.tar.xz" "ffmpeg-$FFMPEG_VERSION.tar.xz" "$FFMPEG_SHA256"
fetch "https://github.com/FFmpeg/nv-codec-headers/archive/refs/tags/$NVHEADERS_VERSION.tar.gz" "nv-codec-headers-$NVHEADERS_VERSION.tar.gz" "$NVHEADERS_SHA256"

build="$work/$target"
prefix="$build/prefix"
rm -rf "$build"
mkdir -p "$build" "$prefix/include"
tar -xJf "$work/src/ffmpeg-$FFMPEG_VERSION.tar.xz" -C "$build"
tar -xzf "$work/src/nv-codec-headers-$NVHEADERS_VERSION.tar.gz" -C "$build"

# FFmpeg starts NVENC over, with a full frame, for every change of bitrate. NVENC follows one
# without (resetEncoder and forceIDR are optional), and on a link that keeps changing those full
# frames are what makes the picture pulse.
nvenc="$build/ffmpeg-$FFMPEG_VERSION/libavcodec/nvenc.c"
awk '/if \(reconfig_bitrate\) \{/ && !done { inside = 1 }
     inside && /params\.(resetEncoder|forceIDR) = 1;/ { sub(/= 1;/, "= 0;"); if (++n == 2) { inside = 0; done = 1 } }
     { print } END { exit !done }' "$nvenc" >"$nvenc.mothr" || {
    echo "mothr-media: FFmpeg's nvenc.c changed; look at the bitrate patch in build.sh" >&2
    exit 1
}
mv "$nvenc.mothr" "$nvenc"

# The NVIDIA headers (loaded at run time from the driver, nothing linked).
case "$target" in
linux-x64 | windows-x64)
    make -C "$build/nv-codec-headers-$NVHEADERS_VERSION" PREFIX="$prefix" install >/dev/null
    ;;
esac
export PKG_CONFIG_PATH="$prefix/lib/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"

common=(
    --prefix="$prefix"
    --enable-static --disable-shared --enable-pic
    --disable-programs --disable-doc --disable-debug --disable-network
    --disable-autodetect --disable-everything
    --disable-avformat --disable-avfilter --disable-avdevice --disable-swresample --disable-swscale
    --enable-decoder=h264 --enable-parser=h264
)
cc=cc
case "$target" in
linux-x64)
    extra=(
        --enable-pthreads
        --enable-ffnvcodec --enable-nvenc --enable-nvdec
        --enable-encoder=h264_nvenc --enable-hwaccel=h264_nvdec
        --enable-vaapi --enable-encoder=h264_vaapi --enable-hwaccel=h264_vaapi
    )
    lib=libmothr-media.so
    ;;
windows-x64)
    fetch "https://github.com/GPUOpen-LibrariesAndSDKs/AMF/releases/download/$AMF_VERSION/AMF-headers-$AMF_VERSION.tar.gz" "AMF-headers-$AMF_VERSION.tar.gz" "$AMF_SHA256"
    tar -xzf "$work/src/AMF-headers-$AMF_VERSION.tar.gz" -C "$build"
    cp -R "$build/amf-headers-$AMF_VERSION/AMF" "$prefix/include/"
    cc=x86_64-w64-mingw32-gcc
    extra=(
        --target-os=mingw32 --arch=x86_64 --cross-prefix=x86_64-w64-mingw32- --pkg-config=pkg-config
        --enable-w32threads
        --enable-ffnvcodec --enable-nvenc --enable-nvdec
        --enable-encoder=h264_nvenc --enable-hwaccel=h264_nvdec
        --enable-amf --enable-encoder=h264_amf
        --enable-mediafoundation --enable-encoder=h264_mf
        --enable-d3d11va --enable-dxva2 --enable-hwaccel=h264_d3d11va,h264_d3d11va2,h264_dxva2
        --extra-cflags="-I$prefix/include"
    )
    lib=mothr-media.dll
    ;;
macos-arm64 | macos-x64)
    arch=arm64
    [ "$target" = macos-x64 ] && arch=x86_64
    extra=(
        --enable-pthreads
        --arch="$arch" --extra-cflags="-arch $arch -mmacosx-version-min=11.0" --extra-ldflags="-arch $arch -mmacosx-version-min=11.0"
        --enable-videotoolbox --enable-encoder=h264_videotoolbox --enable-hwaccel=h264_videotoolbox
    )
    [ "$arch" = x86_64 ] || extra+=(--enable-cross-compile)
    lib=libmothr-media.dylib
    ;;
*)
    echo "mothr-media: unknown target $target" >&2
    exit 1
    ;;
esac
command -v nasm >/dev/null || extra+=(--disable-x86asm)

echo "mothr-media: building FFmpeg $FFMPEG_VERSION for $target"
(cd "$build/ffmpeg-$FFMPEG_VERSION" && ./configure "${common[@]}" "${extra[@]}" >"$build/configure.log" 2>&1) || {
    tail -30 "$build/ffmpeg-$FFMPEG_VERSION/ffbuild/config.log" >&2
    exit 1
}
make -C "$build/ffmpeg-$FFMPEG_VERSION" -j"$jobs" install >"$build/make.log" 2>&1 || {
    tail -30 "$build/make.log" >&2
    exit 1
}

# What the static libraries need from the system.
libs="$(pkg-config --static --libs-only-l --libs-only-other libavcodec libavutil | sed 's/-lavcodec//; s/-lavutil//')"
echo "mothr-media: linking $lib ($libs)"
case "$target" in
linux-x64)
    $cc -O2 -fPIC -shared -fvisibility=hidden -I"$prefix/include" "$here/media.c" -o "$out/$lib" \
        -Wl,-soname,$lib -Wl,--exclude-libs,ALL -Wl,-Bsymbolic -Wl,--as-needed -Wl,-z,defs \
        "$prefix/lib/libavcodec.a" "$prefix/lib/libavutil.a" $libs -lm -pthread
    strip --strip-unneeded "$out/$lib"
    ;;
windows-x64)
    $cc -O2 -shared -I"$prefix/include" "$here/media.c" -o "$out/$lib" \
        -static -Wl,--exclude-libs,ALL \
        "$prefix/lib/libavcodec.a" "$prefix/lib/libavutil.a" $libs
    x86_64-w64-mingw32-strip --strip-unneeded "$out/$lib"
    ;;
macos-*)
    $cc -O2 -arch "$arch" -mmacosx-version-min=11.0 -dynamiclib -fvisibility=hidden -I"$prefix/include" "$here/media.c" -o "$out/$lib" \
        -install_name "@rpath/$lib" "$prefix/lib/libavcodec.a" "$prefix/lib/libavutil.a" $libs
    strip -x "$out/$lib"
    ;;
esac
# The licenses that travel with the library: FFmpeg's LGPL and the notice for every part.
mkdir -p "$out/licenses"
cp "$build/ffmpeg-$FFMPEG_VERSION/COPYING.LGPLv2.1" "$out/licenses/LGPL-2.1-FFmpeg.txt"
sed -e "s|@LIB@|$lib|g" -e "s|@FFMPEG_VERSION@|$FFMPEG_VERSION|g" -e "s|@FFMPEG_SHA256@|$FFMPEG_SHA256|g" \
    -e "s|@NVHEADERS_VERSION@|$NVHEADERS_VERSION|g" -e "s|@AMF_VERSION@|$AMF_VERSION|g" \
    "$here/NOTICE.md" >"$out/licenses/NOTICE-media.md"
echo "mothr-media: $out/$lib (and its licenses in $out/licenses)"
