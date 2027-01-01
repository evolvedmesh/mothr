# Mothr mobile

A native phone app for controlling the Mothr desktop app from anywhere. Agents still run on your
computer. The phone talks to the desktop's remote-control server (the same one the web client
uses), on the local network or through Tailscale / Dev Tunnels.

## How it's built

Every screen is Rust and GPUI, drawn into one surface. What's here is the shell around it: it
hosts the surface and does what only the device can do.

| Part | Where |
| --- | --- |
| Screens | `crates/mothr-pocket` |
| Protocol, reducer, view models | `crates/mothr-client` on `crates/mothr-core`, the same `SessionState::apply` the desktop runs |
| The native library, `libmothr.so` | `crates/mothr-mobile`: the bridge to the shell, connections and notifications off screen |
| GPUI on phones | `vendor/gpui-mobile` |
| Device services: storage, sharing, scanner, notifications, updates | `shared/` (`androidMain`, `iosMain`) |
| Android app | `androidApp/`: the activity, the manifest, icons, signing, R8 rules |
| iOS app | `iosApp/`: a Swift app delegate and the XcodeGen spec |

[Gobley](https://gobley.dev) builds the library in the Gradle build and generates the Kotlin side
of `crates/mothr-mobile/src/bridge.rs` (UniFFI) into `dev.mothr.bridge`. The shell implements
`Device`, `Notifier` and, on Android, `Updater`, and hands them over with `install` before
anything else runs. In the other direction it calls plain functions: `setInsets`, `back`,
`openLink`, `openChat`, `resumed`, `paused`, `answer`. Surfaces, touches and keys go straight to
Rust (`Gpui.kt` → `src/android.rs`).

On Android, GPUI runs on a thread that lives as long as the process, not the activity. The
connection service keeps the process alive after the app is swiped away, and a new activity
attaches to the window that is already there.

The on-screen keyboard edits a hidden `EditText` that mirrors the focused GPUI field, which is what
gives it autocorrection, suggestions and the caret (`vendor/gpui-mobile/README.md`).
`MainActivity.KeyboardMotion` passes on where the keyboard is in every frame of its animation, so
the screen moves with it.

`androidApp/src/main/java/dev/gpui/mobile` holds the few Java classes gpui-mobile finds by name
(Apache-2.0, changed; see the README there).

## Background and notifications

When an agent stops to ask for a permission or to ask a question, the phone tells you, even when
the app is closed. Rust (`crates/mothr-mobile/src/background.rs`) decides what to tell from
`Store::news()` and the phone's own choices (Settings → Notifications, kept in `saved.rs`), and
hands it to the shell. Each thing is told once, and only while the app is off screen. A request's
notification goes away as soon as it is answered anywhere.

While you use Mothr's desktop app on a computer, its hub says so (`Store::desk`) and nothing is told
here. What still waits when you leave is told then, and a ring stops when you come back.

Every kind can be Off, Notify or Ring. Questions and permissions ring from the start; finished
chats, GitHub and limits are off.

- **Android:** while paired, a foreground service (`ConnectionService`, type `remoteMessaging`)
  keeps the connection open. It shows a quiet ongoing notification ("Connected to …" / "2 chats
  need you") with a **Disconnect** action, which stops it until you open the app again. Requests
  appear on the high-priority "Needs you" channel, with Allow / Deny for permissions and the
  answers of a single-choice question with up to three options as buttons. Tapping one opens the
  chat. If Android kills the process, the service restarts and reconnects on its own, and it starts
  again after the phone restarts.
- **Ringing (Android):** a call of Android's own Telecom system (`Calls.kt`, a self-managed
  `ConnectionService`), so headsets and the volume and power buttons work as for any call, and
  nothing rings into a phone call. `Ringing.kt` decides when; the notification is a `CallStyle`
  one, and `RingActivity` shows the request over the lock screen with its quick replies. **Answer**
  opens the chat. **Decline**, or 45 seconds, leaves a silent notification. One request rings at a
  time. "Ring when the phone is on silent" uses the alarm volume
  instead. Android 14 and newer may ask for the "full screen notifications" permission, and some
  phones stop the connection unless Mothr is exempt from battery optimization; the Notifications
  page shows a row for each one that is missing.
- **iOS:** iOS doesn't let apps keep a socket open in the background. Mothr stays connected for
  iOS's grace period (about 30 s), then checks in through background app refresh, which iOS
  schedules at its own discretion. Instant delivery would need pushes through APNs, which need an
  Apple developer key and a relay server. That isn't built. There is no ringing either: what would
  ring is a time-sensitive notification.

Turning off background connections in the app's settings turns all of this off.

To try it with the demo hub, start a chat from the desktop side with "permission" or
"question" in the prompt. Add "later" to delay the request by 8 seconds, so you have time to
leave the app:

```sh
curl -H 'Authorization: Bearer devtoken-devtoken-devtoken' -H 'content-type: application/json' \
  http://127.0.0.1:7979/api/command \
  -d '{"type":"new_session","agent":"codex","kind":"chat","project":"/tmp/x","mode":"ask","prompt":"Pick a db, question later"}'
```

## Requirements

- Rust with the mobile targets. Gobley runs `rustup target add` for you. Gobley 0.3.7 can't read
  the build-dir layout of Cargo 1.100+, and GPUI needs more than Rust 1.93, so build with
  `RUSTUP_TOOLCHAIN=1.99.1 ./gradlew …` (CI pins the same).
- JDK 17.
- **Android:** the Android SDK and NDK r28 (`ndkVersion` in `shared/build.gradle.kts` and
  `androidApp/build.gradle.kts`). Point Gradle at the SDK with `ANDROID_HOME` or
  `local.properties` (`sdk.dir=…`). If `ANDROID_SDK_ROOT` names another one, unset it.
- **iOS:** a Mac with Xcode 15+ and [XcodeGen](https://github.com/yonaskolb/XcodeGen).

## Android

```sh
cd apps/mobile
export RUSTUP_TOOLCHAIN=1.99.1
./gradlew :androidApp:assembleDebug        # APK in androidApp/build/outputs/apk/debug/
./gradlew :androidApp:installDebug         # install on a running emulator/device
./gradlew :androidApp:assembleRelease      # R8-minified; signed with the debug key without MOTHR_KEYSTORE
```

`-Pmothr.abis=x86_64` builds only for the emulator (`arm64-v8a`: only for phones). The default is
both. From the repo root with Turborepo: `bun --bun x turbo run build --filter=@mothr/mobile`.

A change to the Rust side alone checks faster without Gradle:
`cargo check -p mothr-mobile --target x86_64-linux-android`, with the NDK's clang in
`CC_x86_64_linux_android` and `CARGO_TARGET_X86_64_LINUX_ANDROID_LINKER`.

## iOS

```sh
cd apps/mobile/iosApp
xcodegen generate
open Mothr.xcodeproj
```

The Xcode build runs Gradle (`:shared:embedAndSignAppleFrameworkForXcode`), which builds the Rust
library and links it into the static framework `MothrShared`. Targets: `iosArm64` and
`iosSimulatorArm64`, with iOS 16 as the minimum.

**Not built yet.** The iOS app was written on Linux. Its Kotlin and Rust type-check for
`iosArm64`, but the Swift and the Xcode project have never been compiled, and nothing has run on a
device.

## Pairing

1. On the desktop: Settings → Remote → turn Remote on.
   With Tailscale, keep it on on the phone too, signed in to the same account. Nothing else is
   needed: Mothr listens directly on the computer's Tailscale address.
2. Scan the code on the desktop with the phone app. On Android it uses Google's code scanner, so
   it needs Google Play services but no camera permission.
3. Or copy the pairing link (`http(s)://…/?token=…`) and paste it into the app.

`mothr://pair?link=<the pairing link, URL-encoded>` opens the app with a link.

The link carries a secret token, so treat it like a password.

A server with no desktop app works too: install the hub there (`install.sh --hub`) and run
`mothr-hubd pair` (add `--tailscale`, `--devtunnel` or `--listen HOST:PORT` to open its server).
It prints the same kind of link and a QR code in the terminal. The hub starts, stops and shows
its chats like a desktop's; a Mothr desktop can add the same computer too (Add computer).

## Several computers

A phone can pair with any number of computers, such as a home and a work PC. Tap the computer's
name under "Chats" to switch, rename, unpair or add one. Every paired computer stays connected,
so any of them can notify you, and a notification's answer goes to the computer that asked.
Pairing again with the same computer updates its entry instead of adding a second one. Two computers
with the same hostname show their addresses beside the name.

To try the app without a desktop session, run the fake hub:

```sh
MOTHR_DEMO_TOKEN=devtoken-devtoken-devtoken MOTHR_DEMO_PORT=7979 cargo run -p mothr-remote --example demo
```

Then pair the Android emulator with `http://10.0.2.2:7979/?token=devtoken-devtoken-devtoken`.

Pairings made in the Compose app (Mothr 0.6 and earlier) carry over on the first start.

## Fonts

Geist and Geist Mono come with `mothr-ui`. Emoji are the phone's own: bitmaps until Android 12,
vector drawings (COLRv1) since then, which GPUI can't draw and `crates/mothr-emoji` does.

## Size

People update by downloading the whole APK, so keep an eye on it (15 MB for arm64). What keeps it
small: the `phone` profile in the root `Cargo.toml` (built for size, except for what draws and lays
out text), the library compressed in the APK (`useLegacyPackaging`), only the icons the app draws
(`crates/mothr-ui/src/web_icons.rs`), and no emoji font of its own. To see what is in one:
`unzip -v androidApp/build/outputs/apk/release/androidApp-release.apk | sort -k3 -nr | head`.
