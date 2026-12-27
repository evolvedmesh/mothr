# mothr-media

`@LIB@` is Mothr's hardware video library for screen sharing. It is built by
`crates/mothr-screen/native/build.sh` in Mothr's repository (https://github.com/evolvedmesh/mothr)
from these parts:

## FFmpeg @FFMPEG_VERSION@

Copyright (c) the FFmpeg developers. https://ffmpeg.org

Licensed under the GNU Lesser General Public License, version 2.1 or later
(`LGPL-2.1-FFmpeg.txt` beside this file). Only LGPL parts are built in (no `--enable-gpl`, no
`--enable-nonfree`): libavcodec's H.264 decoder and parser, the GPU encoders and decoders, and
libavutil. The source is the release tarball
https://ffmpeg.org/releases/ffmpeg-@FFMPEG_VERSION@.tar.xz (SHA-256 @FFMPEG_SHA256@); `build.sh`
lists the exact configuration and the one change made to it (NVENC follows a new bitrate without
starting over). FFmpeg is linked into this library and nothing else, and Mothr
loads the library at run time, so it can be replaced with one built from a modified FFmpeg: keep
the `mm_*` functions of `media.h` (`crates/mothr-screen/native`), and Mothr uses it.

## nv-codec-headers @NVHEADERS_VERSION@ (NVIDIA Video Codec SDK headers)

Copyright (c) 2010-2022 NVIDIA Corporation. https://github.com/FFmpeg/nv-codec-headers

Permission is hereby granted, free of charge, to any person obtaining a copy of this software and
associated documentation files (the "Software"), to deal in the Software without restriction,
including without limitation the rights to use, copy, modify, merge, publish, distribute,
sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or
substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT
NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT
OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.

The NVIDIA driver's own libraries are loaded from the system when an NVIDIA GPU is present; none
are shipped.

## AMD Advanced Media Framework headers @AMF_VERSION@ (Windows only)

Copyright (c) Advanced Micro Devices, Inc. https://github.com/GPUOpen-LibrariesAndSDKs/AMF

Licensed under the MIT license (the same terms as above, with AMD as the copyright holder). The
AMD driver's runtime is loaded from the system when an AMD GPU is present; none is shipped.
