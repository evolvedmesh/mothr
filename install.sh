#!/usr/bin/env bash
# Install Mothr on Linux (x86_64) or macOS (Apple silicon, macOS 11 or later).
#
#   curl -fsSL https://raw.githubusercontent.com/evolvedmesh/mothr/main/install.sh | bash
#
# Installs for the current user (no sudo). Run it again to update or repair. Mothr then keeps
# itself up to date (Settings → Updates).
#   Linux: the app in ~/.local/lib/mothr, the `mothr` command in ~/.local/bin and a menu entry
#          with Mothr's icon, so the desktop's app search finds it.
#   macOS: Mothr.app in ~/Applications, registered and indexed so Spotlight and Launchpad find
#          it right away, and the `mothr` command in ~/.local/bin.
#
# Options (pass after `bash -s --` when piping, e.g. `| bash -s -- --version 0.2.0`):
#   --version <x.y.z>   install this release instead of the newest
#   --dir <path>        where the app goes (default ~/.local/lib/mothr on Linux, ~/Applications
#                       on macOS, or $MOTHR_INSTALL_DIR)
#   --bin-dir <path>    where the `mothr` command goes (default ~/.local/bin, or $MOTHR_BIN_DIR)
#   --no-menu-entry     don't add Mothr to the application menu (Linux)
#   --uninstall         remove Mothr (your chats and settings stay)
#   --hub               install only Mothr's background hub, `mothr-hubd` (no app, no display or
#                       GUI libraries needed), e.g. on a server or dev box that a Mothr desktop
#                       or phone then drives. Linux x86_64 and macOS on Apple silicon.
#   --service           with --hub: also run it as a user service that starts at login and
#                       restarts on failure (a systemd user unit on Linux, a launchd agent on
#                       macOS)
#   -h, --help          show this help
#
# With --hub, --dir is where `mothr-hubd` goes (default ~/.local/lib/mothr-hubd, or
# $MOTHR_HUB_DIR) and the `mothr-hubd` command in --bin-dir is a symlink to it. --uninstall
# --hub removes the hub and its service. Nothing needs sudo, and nothing opens a port.
#
# MOTHR_RELEASES_URL points the installer at another release location (tests use it).
#
# Everything is wrapped in main(), so a download cut short runs nothing. It sticks to what
# macOS's bash 3.2 and BSD tools understand. Brace a variable that touches non-ASCII text
# ("${version}…"): in the C locale bash 3.2 reads the UTF-8 bytes as part of the name.

set -euo pipefail

main() {
    local releases="${MOTHR_RELEASES_URL:-https://github.com/evolvedmesh/mothr/releases}"
    local os
    os="$(uname -s)"
    local root bin_dir="${MOTHR_BIN_DIR:-$HOME/.local/bin}"
    case "$os" in
        Linux) root="${MOTHR_INSTALL_DIR:-$HOME/.local/lib/mothr}" ;;
        Darwin) root="${MOTHR_INSTALL_DIR:-$HOME/Applications}" ;;
        *) die "this installer is for Linux and macOS. On Windows, use the setup from $releases/latest." ;;
    esac
    local apps_dir="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
    local version="" menu=1 uninstall=0 hub=0 service=0 dir_given=0

    while [ $# -gt 0 ]; do
        case "$1" in
            --version) version="${2:?--version needs a value}"; version="${version#v}"; shift 2 ;;
            --dir) root="${2:?--dir needs a value}"; dir_given=1; shift 2 ;;
            --bin-dir) bin_dir="${2:?--bin-dir needs a value}"; shift 2 ;;
            --no-menu-entry) menu=0; shift ;;
            --uninstall) uninstall=1; shift ;;
            --hub) hub=1; shift ;;
            --service) service=1; shift ;;
            -h|--help) usage; return 0 ;;
            *) die "unknown option: $1 (see --help)" ;;
        esac
    done

    [ "$service" = 0 ] || [ "$hub" = 1 ] || die "--service goes with --hub (it runs the background hub as a service)."
    local hub_dir="$root"
    if [ "$dir_given" = 0 ]; then hub_dir="${MOTHR_HUB_DIR:-$HOME/.local/lib/mothr-hubd}"; fi

    if [ "$uninstall" = 1 ]; then
        if [ "$hub" = 1 ]; then remove_hub "$os" "$hub_dir" "$bin_dir"; return 0; fi
        if [ "$os" = Darwin ]; then remove_macos "$root" "$bin_dir"; else remove_linux "$root" "$bin_dir" "$apps_dir"; fi
        return 0
    fi

    # Set by the functions below. They run in this shell, not in $(…): bash drops `set -e` there.
    PLATFORM="" PREVIOUS=""
    if [ "$hub" = 1 ]; then detect_platform "$os" hub; else detect_platform "$os"; fi
    local platform="$PLATFORM"
    for tool in curl tar mktemp; do
        command -v "$tool" >/dev/null || die "needs '$tool'; install it and run this again."
    done
    command -v sha256sum >/dev/null || command -v shasum >/dev/null || die "needs 'sha256sum' or 'shasum'; install one and run this again."

    if [ -z "$version" ]; then
        say "Finding the newest release…"
        version="$(latest_version "$releases")" || die "couldn't find a Mothr release at $releases"
    fi
    local name="mothr_${version}_${platform}" what="Mothr" hint=""
    if [ "$hub" = 1 ]; then name="mothr_hubd_${version}_${platform}"; what="the Mothr hub" hint=" that has the hub"; fi
    local tmp
    tmp="$(mktemp -d)"
    # Expanded now: main's locals are gone when the trap runs.
    # shellcheck disable=SC2064
    trap "rm -rf '$tmp'" EXIT

    say "Downloading ${what} ${version}…"
    fetch "$releases/download/v$version/$name.tar.gz" "$tmp/$name.tar.gz" \
        || die "couldn't download $what $version for $(platform_label "$platform"). Is it a released version${hint}? See $releases"
    fetch "$releases/download/v$version/SHA256SUMS" "$tmp/SHA256SUMS" \
        || die "couldn't download the checksums for $version"
    verify "$tmp" "$name.tar.gz" \
        || die "the download is damaged (checksum mismatch). Nothing was installed; try again."

    if [ "$hub" = 1 ]; then
        install_hub "$tmp" "$name" "$hub_dir" "$bin_dir"
        finish_hub "$os" "$version" "$PREVIOUS" "$hub_dir" "$bin_dir" "$service"
        return $?
    fi
    if [ "$os" = Darwin ]; then
        install_macos "$tmp" "$name" "$root" "$bin_dir"
    else
        install_linux "$tmp" "$name" "$version" "$root" "$bin_dir" "$apps_dir" "$menu"
    fi
    local previous="$PREVIOUS"

    say ""
    if [ -n "$previous" ] && [ "$previous" != "$version" ]; then
        say "Updated Mothr $previous → $version."
    else
        say "Installed Mothr $version."
    fi
    # A path to show, not to expand.
    # shellcheck disable=SC2088
    local launcher="your app menu" profile="~/.profile"
    if [ "$os" = Darwin ]; then
        launcher="Launchpad or Spotlight"
        # shellcheck disable=SC2088
        profile="~/.zprofile"
    fi
    case ":$PATH:" in
        *":$bin_dir:"*) say "Start it from $launcher, or run: mothr" ;;
        *)
            say "Start it from $launcher, or run: $bin_dir/mothr"
            say "To run plain \`mothr\`, add $bin_dir to your PATH (e.g. in $profile):"
            say "  export PATH=\"$bin_dir:\$PATH\""
            ;;
    esac
    say "Mothr updates itself from now on; see Settings → Updates."
}

usage() {
    cat <<'USAGE'
Install Mothr on Linux (x86_64) or macOS (Apple silicon), for the current user.

  curl -fsSL https://raw.githubusercontent.com/evolvedmesh/mothr/main/install.sh | bash
  curl -fsSL https://raw.githubusercontent.com/evolvedmesh/mothr/main/install.sh | bash -s -- [options]

Options:
  --version <x.y.z>   install this release instead of the newest
  --dir <path>        where the app goes (default ~/.local/lib/mothr on Linux, ~/Applications
                      on macOS, or $MOTHR_INSTALL_DIR)
  --bin-dir <path>    where the `mothr` command goes (default ~/.local/bin, or $MOTHR_BIN_DIR)
  --no-menu-entry     don't add Mothr to the application menu (Linux)
  --uninstall         remove Mothr (your chats and settings stay)
  --hub               install only the background hub, `mothr-hubd` (no app, no display or GUI
                      libraries needed), for a server or dev box that a Mothr desktop or phone
                      drives. Linux x86_64 and macOS on Apple silicon. With --dir, the folder
                      for `mothr-hubd` (default ~/.local/lib/mothr-hubd, or $MOTHR_HUB_DIR)
  --service           with --hub: run it as a user service that starts at login and restarts
                      on failure (systemd user unit on Linux, launchd agent on macOS)
  -h, --help          show this help

With --hub, --uninstall removes the hub and its service.
USAGE
}

say() { printf '%s\n' "$*"; }
die() { printf 'mothr install: %s\n' "$*" >&2; exit 1; }

# Sets PLATFORM to the release build for this machine, as asset names spell it: linux_x64 or
# macos_arm64. Intel Macs aren't released for (the last build for them was 0.4.0).
detect_platform() {
    local arch none=""
    [ "${2:-}" = hub ] && none=" There is no hub build for it yet."
    arch="$(uname -m)"
    if [ "$1" = Darwin ]; then
        local major
        major="$(sw_vers -productVersion 2>/dev/null | cut -d. -f1)"
        if [ -n "$major" ] && [ "$major" -lt 11 ] 2>/dev/null; then
            die "Mothr needs macOS 11 or later (this Mac has $(sw_vers -productVersion)).${none}"
        fi
        # A shell under Rosetta reports x86_64 on Apple silicon; install the native build.
        if [ "$arch" = x86_64 ] && [ "$(sysctl -n hw.optional.arm64 2>/dev/null)" = 1 ]; then
            arch=arm64
        fi
        case "$arch" in
            arm64|aarch64) PLATFORM=macos_arm64 ;;
            x86_64) die "Mothr is released for Apple silicon Macs only; this Mac has an Intel processor.${none}" ;;
            *) die "Mothr isn't released for this Mac ($arch).${none}" ;;
        esac
    else
        case "$arch" in
            x86_64|amd64) PLATFORM=linux_x64 ;;
            *) die "Mothr is released for x86_64 Linux only so far (this machine is $arch).${none}" ;;
        esac
    fi
}

platform_label() {
    case "$1" in
        linux_x64) echo "Linux x86_64" ;;
        macos_arm64) echo "macOS on Apple silicon" ;;
        *) echo "$1" ;;
    esac
}

fetch() {
    curl -fL --proto '=https,http' --retry 3 --connect-timeout 15 -sS -o "$2" "$1"
}

# Whether <dir>/<file> matches its line in <dir>/SHA256SUMS. macOS has shasum, not sha256sum.
verify() {
    local want got
    want="$(awk -v n="$2" '{ f = $2; sub(/^\*/, "", f); if (f == n) { print $1; exit } }' "$1/SHA256SUMS")"
    [ -n "$want" ] || return 1
    if command -v sha256sum >/dev/null; then
        got="$(sha256sum "$1/$2" | awk '{print $1}')"
    else
        got="$(shasum -a 256 "$1/$2" | awk '{print $1}')"
    fi
    [ "$got" = "$(printf '%s' "$want" | tr 'A-F' 'a-f')" ]
}

# The newest release, from where GitHub's /releases/latest redirects (no API, no JSON).
latest_version() {
    local url
    url="$(curl -fsSL -o /dev/null -w '%{url_effective}' "$1/latest")" || return 1
    case "$url" in
        */tag/v*) printf '%s\n' "${url##*/tag/v}" ;;
        *) return 1 ;;
    esac
}

# Linux: versions/<version>/ next to each other and a `current` symlink (mothr-update's
# Layout::Versions). Sets PREVIOUS to the version it replaced.
install_linux() {
    local tmp="$1" name="$2" version="$3" root="$4" bin_dir="$5" apps_dir="$6" menu="$7"
    say "Installing to ${root}…"
    mkdir -p "$root/versions" "$bin_dir"
    local staging="$root/versions/.staging-$version"
    rm -rf "$staging"
    mkdir -p "$staging"
    tar -xzf "$tmp/$name.tar.gz" -C "$staging"
    [ -x "$staging/$name/mothr" ] || die "the release archive doesn't contain the mothr binary"
    local previous=""
    if [ -L "$root/current" ]; then previous="$(basename "$(readlink "$root/current")")"; fi
    rm -rf "$root/versions/$version"
    mv "$staging/$name" "$root/versions/$version"
    rm -rf "$staging"
    # Marks a copy that updates itself (Mothr checks for this file).
    printf '{"installer":"install.sh","version":"%s"}\n' "$version" > "$root/install.json"
    # Switch in one rename, so a running Mothr keeps working and the next start is the new one.
    ln -sfn "versions/$version" "$root/.current.new"
    mv -Tf "$root/.current.new" "$root/current"
    # Keep the new version and the one it replaces; drop older ones.
    local d
    for d in "$root"/versions/*/; do
        d="$(basename "$d")"
        [ "$d" = "$version" ] || [ "$d" = "$previous" ] || rm -rf "${root:?}/versions/$d"
    done

    ln -sfn "$root/current/mothr" "$bin_dir/mothr"

    if [ "$menu" = 1 ]; then
        mkdir -p "$apps_dir"
        # The icon by its path through `current`, so it follows updates. Older releases ship
        # none; drop the line then.
        local icon="$root/current/dev.mothr.Mothr.svg" icon_line
        icon_line="s|^Icon=.*|Icon=$icon|"
        [ -f "$icon" ] || icon_line='/^Icon=/d'
        sed -e "s|^Exec=.*|Exec=$root/current/mothr|" -e "$icon_line" \
            "$root/current/dev.mothr.Mothr.desktop" > "$apps_dir/dev.mothr.Mothr.desktop"
        command -v update-desktop-database >/dev/null && update-desktop-database -q "$apps_dir" 2>/dev/null || true
    fi

    check_libraries "$root/current/mothr"
    check_webview "$root/current/mothr-webview"
    PREVIOUS="$previous"
}

# macOS: <root>/Mothr.app, replaced as a whole (mothr-update's Layout::Bundle: any Mothr.app the
# user can write updates itself, so there's no marker file). Sets PREVIOUS to the version it
# replaced.
install_macos() {
    local tmp="$1" name="$2" root="$3" bin_dir="$4"
    local dest="$root/Mothr.app"
    say "Installing to ${dest}…"
    mkdir -p "$tmp/unpacked"
    tar -xzf "$tmp/$name.tar.gz" -C "$tmp/unpacked"
    local new="$tmp/unpacked/$name/Mothr.app"
    [ -x "$new/Contents/MacOS/mothr" ] || die "the release archive doesn't contain Mothr.app"

    mkdir -p "$root" "$bin_dir"
    local previous=""
    if [ -e "$dest" ]; then
        is_mothr_app "$dest" || die "$dest exists and isn't Mothr; move it away and run this again."
        previous="$(plist_version "$dest/Contents/Info.plist")"
    fi
    # Next to the destination first (the download may be on another volume), then swap by
    # renaming. A running Mothr keeps running from the bundle that moved away.
    local work="$root/.mothr-update/install-$$"
    rm -rf "$work"
    mkdir -p "$work"
    mv "$new" "$work/Mothr.app"
    if [ -e "$dest" ]; then mv "$dest" "$work/replaced"; fi
    mv "$work/Mothr.app" "$dest"
    rm -rf "$work"
    rmdir "$root/.mothr-update" 2>/dev/null || true

    # curl doesn't quarantine what it downloads, but a copy that came through a browser may be.
    command -v xattr >/dev/null && xattr -dr com.apple.quarantine "$dest" 2>/dev/null || true
    # Register it with Launchpad and have Spotlight index it now, so searching "Mothr" finds it
    # straight away (Spotlight usually notices on its own within seconds, but not on a busy Mac).
    lsregister -f "$dest"
    command -v mdimport >/dev/null && mdimport "$dest" >/dev/null 2>&1 || true

    write_macos_command "$dest/Contents/MacOS/mothr" "$bin_dir/mothr"

    if [ "$dest" != /Applications/Mothr.app ] && [ -d /Applications/Mothr.app ] && is_mothr_app /Applications/Mothr.app; then
        say "There's another Mothr in /Applications. Delete it so Spotlight and Launchpad open this one."
    fi
    PREVIOUS="$previous"
}

is_mothr_app() {
    grep -q '<string>dev.mothr.Mothr</string>' "$1/Contents/Info.plist" 2>/dev/null
}

# LaunchServices' tool (Launchpad, Spotlight's app results, "Open With"); quiet, and fine without.
lsregister() {
    local tool=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister
    [ -x "$tool" ] || return 0
    "$tool" "$@" >/dev/null 2>&1 || true
}

# The macOS `mothr` command at <path> for the bundle's binary <binary>: a script that runs the
# binary by its own path. Not a symlink: started through one, the process isn't Mothr.app to
# macOS (no bundle id), so the Dock and the menu bar call it "mothr" and its settings go astray.
write_macos_command() {
    local binary="$1" path="$2"
    {
        printf '#!/bin/sh\n'
        printf '# Starts Mothr.app (written by install.sh; run it again to repair this).\n'
        # shellcheck disable=SC2016
        printf 'exec %s "$@"\n' "$(sh_quote "$binary")"
    } > "$path.new"
    chmod 755 "$path.new"
    # Renamed into place, so an old symlink into the bundle is replaced, not written through.
    mv -f "$path.new" "$path"
}

# Whether <command> is the `mothr` command for <binary>: that script, or the symlink older
# versions of this installer made.
is_macos_command() {
    if [ -L "$1" ]; then
        [ "$(readlink "$1")" = "$2" ]
    else
        [ -f "$1" ] && grep -qxF "exec $(sh_quote "$2") \"\$@\"" "$1" 2>/dev/null
    fi
}

# <text> in single quotes for sh.
sh_quote() {
    printf "'%s'" "$(printf '%s' "$1" | sed "s/'/'\\\\''/g")"
}

# CFBundleShortVersionString from an XML Info.plist.
plist_version() {
    awk '/<key>CFBundleShortVersionString<\/key>/ { getline; gsub(/.*<string>|<\/string>.*/, ""); print; exit }' "$1" 2>/dev/null || true
}

# Mothr draws with Vulkan and talks to Wayland or X11; say what to install if a library is missing.
check_libraries() {
    command -v ldd >/dev/null || return 0
    local missing
    missing="$(ldd "$1" 2>/dev/null | awk '/not found/ {print $1}' | tr '\n' ' ')" || true
    if [ -n "$missing" ]; then
        say ""
        say "Mothr needs libraries this system doesn't have: $missing"
        hint_packages
    fi
    if ! { ldconfig -p 2>/dev/null | grep 'libvulkan\.so\.1' >/dev/null; } && ! ls /usr/lib*/libvulkan.so.1 /usr/lib/*/libvulkan.so.1 >/dev/null 2>&1; then
        say ""
        say "Mothr draws with Vulkan, but no Vulkan loader (libvulkan.so.1) was found."
        hint_packages
    fi
}

hint_packages() {
    if command -v apt-get >/dev/null; then
        say "  sudo apt install libvulkan1 mesa-vulkan-drivers libxkbcommon-x11-0 libwayland-client0 libfontconfig1 libpipewire-0.3-0 libgbm1"
    elif command -v dnf >/dev/null; then
        say "  sudo dnf install vulkan-loader mesa-vulkan-drivers libxkbcommon-x11 libwayland-client fontconfig pipewire-libs mesa-libgbm"
    elif command -v pacman >/dev/null; then
        say "  sudo pacman -S vulkan-icd-loader libxkbcommon-x11 wayland fontconfig libpipewire mesa  (plus vulkan-radeon / vulkan-intel / nvidia-utils)"
    else
        say "  Install your distribution's Vulkan loader and driver, xkbcommon-x11, wayland-client, fontconfig, PipeWire's library and libgbm."
    fi
}

# The Design studio and other web pages open in mothr-webview (next to mothr), a window on
# WebKitGTK. Mothr works without it and opens the browser instead, so a missing library is a note.
check_webview() {
    [ -e "$1" ] || return 0
    command -v ldd >/dev/null || return 0
    local missing
    missing="$(ldd "$1" 2>/dev/null | awk '/not found/ {print $1}' | tr '\n' ' ')" || true
    [ -n "$missing" ] || return 0
    say ""
    say "The Design studio window needs libraries this system doesn't have: $missing"
    say "Mothr works without it and opens pages in your browser. To get the window, install WebKitGTK 4.1:"
    if command -v apt-get >/dev/null; then
        say "  sudo apt install libwebkit2gtk-4.1-0"
    elif command -v dnf >/dev/null; then
        say "  sudo dnf install webkit2gtk4.1"
    elif command -v pacman >/dev/null; then
        say "  sudo pacman -S webkit2gtk-4.1"
    else
        say "  Install your distribution's WebKitGTK 4.1 runtime (libwebkit2gtk-4.1)."
    fi
}

# The hub-only build (--hub): <hub_dir>/mothr-hubd, and the `mothr-hubd` command in <bin_dir> as a
# symlink to it. The new binary is written next to the old one and renamed over it, so a hub
# that is running keeps its own copy until it restarts. Sets PREVIOUS to the version it replaced.
install_hub() {
    local tmp="$1" name="$2" hub_dir="$3" bin_dir="$4"
    local binary="$hub_dir/mothr-hubd" link="$bin_dir/mothr-hubd"
    if [ -e "$link" ] || [ -L "$link" ]; then
        { [ -L "$link" ] && [ "$(readlink "$link")" = "$binary" ]; } \
            || die "$link exists and isn't from this installer; move it away and run this again."
    fi
    say "Installing to ${hub_dir}…"
    mkdir -p "$tmp/unpacked"
    tar -xzf "$tmp/$name.tar.gz" -C "$tmp/unpacked"
    [ -f "$tmp/unpacked/$name/mothr-hubd" ] || die "the release archive doesn't contain mothr-hubd"

    mkdir -p "$hub_dir" "$bin_dir"
    local previous=""
    if [ -x "$binary" ]; then previous="$("$binary" --version 2>/dev/null | awk '{print $2; exit}')" || previous=""; fi
    # Next to the destination (the download may be on another volume), checked, then renamed over it.
    local staged="$hub_dir/.mothr-hubd.new"
    rm -f "$staged"
    cp "$tmp/unpacked/$name/mothr-hubd" "$staged"
    chmod 755 "$staged"
    local out
    if ! out="$("$staged" --version 2>&1)"; then
        rm -f "$staged"
        die "the downloaded mothr-hubd doesn't run on this machine: $out"
    fi
    mv -f "$staged" "$binary"
    # curl doesn't quarantine what it downloads, but a copy that came through a browser may be.
    if [ "$(uname -s)" = Darwin ] && command -v xattr >/dev/null; then xattr -d com.apple.quarantine "$binary" 2>/dev/null || true; fi
    ln -sfn "$binary" "$link"
    PREVIOUS="$previous"
}

# What to say after install_hub, and the service when asked for. Returns non-zero when the
# service couldn't be set up (the hub is installed anyway).
finish_hub() {
    local os="$1" version="$2" previous="$3" hub_dir="$4" bin_dir="$5" service="$6"
    local binary="$hub_dir/mothr-hubd" status=0
    say ""
    if [ -n "$previous" ] && [ "$previous" != "$version" ]; then
        say "Updated the Mothr hub $previous → $version."
    else
        say "Installed the Mothr hub $version."
    fi
    local cmd="mothr-hubd"
    case ":$PATH:" in
        *":$bin_dir:"*) ;;
        *)
            cmd="$bin_dir/mothr-hubd"
            say "To run plain \`mothr-hubd\`, add $bin_dir to your PATH:"
            say "  export PATH=\"$bin_dir:\$PATH\""
            ;;
    esac
    if [ "$service" = 1 ]; then
        if [ "$os" = Darwin ]; then install_service_macos "$binary" || status=1; else install_service_linux "$binary" || status=1; fi
    else
        say "Start it with: $cmd"
        say "To keep it running in the background, run this installer again with --hub --service."
    fi
    say "To pair a Mothr desktop or phone with it: $cmd pair"
    if [ -n "$previous" ] && [ "$previous" != "$version" ]; then
        say "A hub that is already running keeps the old version until it restarts."
    fi
    return "$status"
}

# <text> escaped for a systemd unit's command line (specifiers) and for XML text.
unit_escape() { printf '%s' "$1" | sed 's/%/%%/g'; }
xml_escape() { printf '%s' "$1" | sed -e 's/&/\&amp;/g' -e 's/</\&lt;/g' -e 's/>/\&gt;/g'; }

# A systemd user unit that starts the hub with the user's session and restarts it when it fails.
install_service_linux() {
    local binary="$1"
    local unit_dir="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
    local unit="$unit_dir/mothr-hubd.service"
    mkdir -p "$unit_dir"
    {
        printf '[Unit]\n'
        printf 'Description=Mothr background hub\n'
        printf '\n[Service]\n'
        printf 'ExecStart="%s" --service\n' "$(unit_escape "$binary")"
        printf 'Restart=on-failure\n'
        printf 'RestartSec=5\n'
        printf 'Environment=MOTHR_HUB_LOG=stderr\n'
        printf '\n[Install]\n'
        printf 'WantedBy=default.target\n'
    } > "$unit.new"
    mv -f "$unit.new" "$unit"
    say "Wrote $unit"
    if ! command -v systemctl >/dev/null; then
        say "systemd isn't available here, so the service isn't started. Run mothr-hubd under your own supervisor."
        return 1
    fi
    if systemctl --user daemon-reload 2>/dev/null && systemctl --user enable --now mothr-hubd.service 2>/dev/null; then
        say "The hub now starts when you log in and restarts if it fails."
        say "Check it with: systemctl --user status mothr-hubd"
    else
        say "Couldn't start it with systemd (it needs a systemd user session for you)."
        say "Log in again, then run: systemctl --user enable --now mothr-hubd"
        return 1
    fi
    local linger
    linger="$(loginctl show-user "$(id -un)" -p Linger 2>/dev/null)" || linger=""
    if [ "$linger" != "Linger=yes" ]; then
        say "It stops when your last session ends. To keep it running after you log out:"
        say "  loginctl enable-linger $(id -un)"
    fi
}

# A launchd agent that starts the hub at login and restarts it when it fails.
install_service_macos() {
    local binary="$1"
    local label="dev.mothr.hubd"
    local plist="$HOME/Library/LaunchAgents/$label.plist" log="$HOME/Library/Logs/mothr-hubd.log"
    local uid
    uid="$(id -u)"
    mkdir -p "$HOME/Library/LaunchAgents" "$HOME/Library/Logs"
    {
        printf '<?xml version="1.0" encoding="UTF-8"?>\n'
        printf '<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">\n'
        printf '<plist version="1.0">\n<dict>\n'
        printf '  <key>Label</key>\n  <string>%s</string>\n' "$label"
        printf '  <key>ProgramArguments</key>\n  <array>\n    <string>%s</string>\n    <string>--service</string>\n  </array>\n' "$(xml_escape "$binary")"
        printf '  <key>EnvironmentVariables</key>\n  <dict>\n    <key>MOTHR_HUB_LOG</key>\n    <string>stderr</string>\n  </dict>\n'
        printf '  <key>RunAtLoad</key>\n  <true/>\n'
        # Restart after a failure, not after a clean exit (a hub that finds another one running).
        printf '  <key>KeepAlive</key>\n  <dict>\n    <key>SuccessfulExit</key>\n    <false/>\n  </dict>\n'
        printf '  <key>StandardErrorPath</key>\n  <string>%s</string>\n' "$(xml_escape "$log")"
        printf '  <key>StandardOutPath</key>\n  <string>%s</string>\n' "$(xml_escape "$log")"
        printf '</dict>\n</plist>\n'
    } > "$plist.new"
    mv -f "$plist.new" "$plist"
    say "Wrote $plist"
    # An older copy of the agent out of the way first (this stops a hub that launchd runs).
    launchctl bootout "gui/$uid/$label" >/dev/null 2>&1 || true
    if launchctl bootstrap "gui/$uid" "$plist" 2>/dev/null; then
        say "The hub now starts when you log in and restarts if it fails."
        say "Its log is $log"
    else
        say "Couldn't load it into launchd (it needs a logged-in session on this Mac). It will start at your next login."
        return 1
    fi
}

remove_hub() {
    local os="$1" hub_dir="$2" bin_dir="$3"
    local binary="$hub_dir/mothr-hubd"
    if [ "$os" = Darwin ]; then
        local plist="$HOME/Library/LaunchAgents/dev.mothr.hubd.plist"
        if [ -e "$plist" ]; then
            launchctl bootout "gui/$(id -u)/dev.mothr.hubd" >/dev/null 2>&1 || true
            rm -f "$plist"
        fi
    else
        local unit="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user/mothr-hubd.service"
        if [ -e "$unit" ]; then
            if command -v systemctl >/dev/null; then
                systemctl --user disable --now mothr-hubd.service >/dev/null 2>&1 || true
            fi
            rm -f "$unit"
            if command -v systemctl >/dev/null; then systemctl --user daemon-reload >/dev/null 2>&1 || true; fi
        fi
    fi
    if [ -L "$bin_dir/mothr-hubd" ] && [ "$(readlink "$bin_dir/mothr-hubd")" = "$binary" ]; then
        rm -f "$bin_dir/mothr-hubd"
    fi
    rm -f "$binary" "$hub_dir/.mothr-hubd.new"
    rmdir "$hub_dir" 2>/dev/null || true
    say "Removed the Mothr hub and its service."
    if [ "$os" = Darwin ]; then
        say "Its chats and settings are still in ~/Library/Application Support/mothr; delete that folder to remove them too."
    else
        say "Its chats and settings are still in ${XDG_CONFIG_HOME:-$HOME/.config}/mothr and ${XDG_DATA_HOME:-$HOME/.local/share}/mothr; delete those folders to remove them too."
    fi
}

remove_linux() {
    local root="$1" bin_dir="$2" apps_dir="$3"
    if [ -L "$bin_dir/mothr" ] && [ "$(readlink "$bin_dir/mothr")" = "$root/current/mothr" ]; then
        rm -f "$bin_dir/mothr"
    fi
    rm -f "$apps_dir/dev.mothr.Mothr.desktop"
    if [ -f "$root/install.json" ]; then
        rm -rf "${root:?}"
    elif [ -e "$root" ]; then
        die "$root doesn't look like a Mothr install (no install.json); not removing it."
    fi
    say "Removed Mothr."
    say "Your chats and settings are still in ${XDG_CONFIG_HOME:-$HOME/.config}/mothr and ${XDG_DATA_HOME:-$HOME/.local/share}/mothr; delete those folders to remove them too."
}

remove_macos() {
    local root="$1" bin_dir="$2"
    local app="$root/Mothr.app"
    if is_macos_command "$bin_dir/mothr" "$app/Contents/MacOS/mothr"; then
        rm -f "$bin_dir/mothr"
    fi
    if [ -e "$app" ]; then
        is_mothr_app "$app" || die "$app isn't Mothr; not removing it."
        # Out of Launchpad and Spotlight's app results first; once it's gone, it can't be.
        lsregister -u "$app"
        rm -rf "${app:?}"
    fi
    rm -rf "${root:?}/.mothr-update"
    say "Removed Mothr."
    say "Your chats and settings are still in ~/Library/Application Support/mothr; delete that folder to remove them too."
}

main "$@"
