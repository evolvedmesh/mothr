#!/usr/bin/env bash
# Package a macOS build of Mothr for a release:
#
#   [WEBVIEW_BINARY=<mothr-webview binary>] [MEDIA_DIR=<dir>] apps/desktop/macos/bundle.sh <version> <arch> <mothr binary> [out dir]
#
# The background hub's program, mothr-hubd, is taken from the folder of <mothr binary> and goes
# next to it in the bundle.
#
# WEBVIEW_BINARY is the helper window (crates/mothr-webview, built with --features window) for
# the Design studio; it goes next to the main executable and is signed with the bundle. Without
# it the app still works and opens pages in the browser.
#
# MEDIA_DIR is where crates/mothr-screen/native/build.sh wrote libmothr-media.dylib (hardware
# video for screen sharing, VideoToolbox) and its licenses. Without it screen sharing encodes and
# decodes in software.
#
# <arch> is arm64 (Apple silicon) or x64 (Intel). Writes, in <out dir> (default .):
#   mothr_<version>_macos_<arch>.tar.gz   one folder mothr_<version>_macos_<arch>/ with Mothr.app;
#                                         install.sh and the in-app updater install it
#   mothr_<version>_macos_<arch>.dmg      Mothr.app and an Applications link, to drag across
# The tarball's name and shape are what installed copies update from: keep them.
#
# The app is signed ad hoc (Apple silicon only runs signed code), not with a Developer ID, so a
# disk image downloaded in a browser needs a right-click → Open (or Privacy & Security → Open
# Anyway) the first time. install.sh downloads with curl, which doesn't mark the app as
# downloaded, so it opens directly. Without codesign/hdiutil (on Linux) only the tarball is made,
# unsigned.

set -euo pipefail

[ $# -ge 3 ] || { echo "usage: $0 <version> <arch> <mothr binary> [out dir]" >&2; exit 2; }
version="$1" arch="$2" binary="$3" out="${4:-.}"
case "$arch" in arm64|x64) ;; *) echo "arch must be arm64 or x64, not $arch" >&2; exit 2 ;; esac
here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../../.." && pwd)"
name="mothr_${version}_macos_${arch}"
mkdir -p "$out"
out="$(cd "$out" && pwd)"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
app="$work/$name/Mothr.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources/licenses"
install -m 755 "$binary" "$app/Contents/MacOS/mothr"
hub="$(dirname "$binary")/mothr-hubd"
[ -f "$hub" ] || { echo "no mothr-hubd next to $binary" >&2; exit 2; }
install -m 755 "$hub" "$app/Contents/MacOS/mothr-hubd"
# The helper sits next to the main executable, where the app looks for it.
if [ -n "${WEBVIEW_BINARY:-}" ]; then
    install -m 755 "$WEBVIEW_BINARY" "$app/Contents/MacOS/mothr-webview"
fi
# Hardware video for screen sharing (crates/mothr-screen/native/build.sh's output), beside the
# app's binary too, and its licenses.
if [ -n "${MEDIA_DIR:-}" ]; then
    install -m 755 "$MEDIA_DIR/libmothr-media.dylib" "$app/Contents/MacOS/libmothr-media.dylib"
    install -m 644 "$MEDIA_DIR"/licenses/* "$app/Contents/Resources/licenses/"
fi
sed "s/@VERSION@/$version/g" "$here/Info.plist" > "$app/Contents/Info.plist"
printf 'APPL????' > "$app/Contents/PkgInfo"
install -m 644 "$here/Mothr.icns" "$app/Contents/Resources/Mothr.icns"
install -m 644 "$repo/LICENSE" "$app/Contents/Resources/LICENSE"
install -m 644 "$repo/crates/mothr-ui/assets/fonts/OFL.txt" "$app/Contents/Resources/licenses/OFL-Geist.txt"
install -m 644 "$repo/crates/mothr-ui/assets/fonts/OFL-JetBrainsMono.txt" "$repo/crates/mothr-ui/assets/fonts/LICENSE-NerdFonts.txt" "$app/Contents/Resources/licenses/"
install -m 644 "$repo/crates/mothr-ui/assets/logos/NOTICE.md" "$app/Contents/Resources/licenses/NOTICE-logos.md"

if command -v plutil >/dev/null; then
    plutil -lint "$app/Contents/Info.plist"
fi
if command -v codesign >/dev/null; then
    # Nested executables first, then the bundle, which seals them.
    if [ -x "$app/Contents/MacOS/mothr-webview" ]; then
        codesign --force --sign - --timestamp=none "$app/Contents/MacOS/mothr-webview"
    fi
    if [ -f "$app/Contents/MacOS/libmothr-media.dylib" ]; then
        codesign --force --sign - --timestamp=none "$app/Contents/MacOS/libmothr-media.dylib"
    fi
    codesign --force --sign - --timestamp=none "$app"
    codesign --verify --strict --verbose=2 "$app"
fi

# No extended attributes or AppleDouble (._*) files in the tarball (macOS's bsdtar adds them).
# (No arrays: macOS's bash 3.2 can't expand an empty one under set -u.)
no_mac_metadata=""
if tar --version 2>/dev/null | grep -q bsdtar; then no_mac_metadata="--no-mac-metadata"; fi
# shellcheck disable=SC2086
COPYFILE_DISABLE=1 tar $no_mac_metadata -czf "$out/$name.tar.gz" -C "$work" "$name"
echo "wrote $out/$name.tar.gz"

if command -v hdiutil >/dev/null; then
    dmg="$work/dmg"
    mkdir -p "$dmg"
    cp -R "$app" "$dmg/Mothr.app"
    ln -s /Applications "$dmg/Applications"
    rm -f "$out/$name.dmg"
    hdiutil create -volname Mothr -srcfolder "$dmg" -fs HFS+ -format UDZO -ov "$out/$name.dmg" >/dev/null
    echo "wrote $out/$name.dmg"
fi
