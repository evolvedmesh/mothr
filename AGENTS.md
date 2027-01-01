# AGENTS.md

Guidance for coding agents (Claude Code, Codex, Copilot, OpenCode, Hermes, …) working in this
repository. Product overview and features are in [README.md](README.md); the visual language
is in [DESIGN.md](DESIGN.md); the phone app is in [apps/mobile/README.md](apps/mobile/README.md).

## What this is

Mothr is a Rust desktop app (GPUI via `gpui-kit`) that runs coding agents behind its own chat
UI. The chats live in a background hub process (`mothr-hubd`) the desktop is a client of, so they
keep running when the app closes. It talks to Claude Code over its native stream-json control protocol and to the other agents
(Codex via `codex-acp`, Copilot, OpenCode, Hermes) over the Agent Client Protocol (ACP). It
never embeds an agent's terminal UI. A remote-control server lets a browser (web
app) and the phone app drive the same chats.

Mothr is itself one of the agents' hosts: you may be running inside it. Never test against the
user's real profile; see "Running it" below.

## Finding your way around: use CodeGraph first

This repo is indexed by CodeGraph, a local code knowledge graph. The index lives in
`.codegraph/` and is **not committed** (only its `.gitignore` is). After cloning, build it once:

```sh
codegraph init -y      # build the index
codegraph sync         # refresh after pulling or large edits (the MCP server also syncs live)
```

Reach for CodeGraph **before** grep/find or opening files when you need to understand or locate
code:

- **MCP tool** (when your harness has it): `codegraph_explore` with `projectPath` set to this
  repo. One call returns the verbatim, line-numbered source of the relevant symbols plus the
  call paths between them, including trait/dynamic-dispatch hops grep can't follow.
- **Shell** (always works): `codegraph explore "<symbols or question>"`, e.g.
  `codegraph explore "Hub edit_message spawn_driver_at"` or
  `codegraph explore "how does a queued prompt get sent"`.
- `codegraph node <symbol>` for one symbol with its callers/callees;
  `codegraph status` to check the index is fresh.

Treat source shown by CodeGraph as already read. Fall back to grep/Read for non-code files
(TOML, JSON, Markdown, Android resources, `vendor/`) or when the index is stale.

## Layout

Turborepo monorepo (bun workspaces: `apps/*`, `crates`) over a Cargo workspace
(`crates/*`, `apps/desktop`, `apps/web`; `vendor/` holds two patched dependencies). `bun run build|test|lint|dev` fans out through turbo; each
workspace's `package.json` just calls cargo or gradle.

```
apps/desktop        mothr-app: GPUI desktop app, binary `mothr`
  src/main.rs         startup, dev hooks (MOTHR_OPEN, MOTHR_DEV_PROMPT, …)
  src/hub_link.rs     finds or starts the background hub, quitting, the "keep running" notice
  src/terminal_link.rs a shell in the hub as the terminal view sees it (a Mirror fed by its bytes)
  src/store.rs        GPUI-side mirror of one hub: applies HubEvents, dispatches AppCommands
  src/computers.rs    the computers (this one, saved SSH/link ones): connecting, status, "needs you"
  src/alerts.rs       notifications: what is new on every connected computer, told through
                      system_notes.rs (the system's notification center) or as a toast;
                      presence.rs says whether the user is at this app
  src/repo.rs         reads repos and files by path on the hub's computer (direct when local)
  src/update.rs       in-app updates (Settings → Updates)
  src/ui/             views: workspace (shell), chat, sidebar, home, settings, changes, diff,
                      terminal, skills, palette/ (the command palette), projects/, git_graph/,
                      design/; the views the phone and browser show too come from crates/mothr-ui
apps/mobile         phone app: a thin Kotlin/Swift shell that hosts a GPUI surface; the screens are
                    crates/mothr-pocket, the native library crates/mothr-mobile (see its README)
apps/web            the web app: crates/mothr-pocket in a browser (WebAssembly, WebGL). build.ts builds it into
                    crates/mothr-remote/assets/web, which mothr-remote's build script embeds; src/device.rs
                    is the browser's side of mothr-pocket's Platform
crates/
  mothr-ui          the shared GPUI components: design tokens and theme (tokens.rs, theme.rs), kit, menus,
                    transcript, message, composer, question, options, changes, diff, pr, usage, news, artifact,
                    files (what a chat made), share (public links), slides, terminal grid, icons and fonts. A view reaches its hub through host.rs's
                    `Host` (desktop: ui/host.rs; pocket: host.rs). Used by all three apps
  mothr-pocket      the phone's and the browser's screens (chats, chat, new chat, projects, usage, settings,
                    computers, …) over mothr-client's `Store`; what only a device can do is its
                    `Platform` trait. `examples/preview.rs` runs it in a desktop window
  mothr-core        domain model: agents (AgentKind, capabilities), sessions (Entry,
                    SessionEvent, SessionCommand, SessionState::apply), AppCommand/HubEvent/
                    HubApi (hub.rs), settings (config.rs), skills, workspaces, terminals; what a chat wants from
                    the user (attention.rs), and what devices tell about it (notify.rs)
  mothr-agents      detection (detect.rs), further logins of an agent (accounts.rs), drivers (claude.rs: stream-json; acp.rs: ACP
                    JSON-RPC), past chats (history.rs), ask_mcp.rs, policy.rs, edits.rs
  mothr-hub         orchestrator implementing HubApi: sessions, persistence, queue, edit &
                    resend, subagents, usage polling, skills; alerts.rs: news that isn't a chat's
                    (workflow runs, pull requests, GitHub inbox, limits), kept in <data>/alerts.json;
                    desk.rs: whether the user is at a desktop app
  mothr-hubd        the background hub process: Hub + remote server + the desktop's own endpoint
                    (admin.rs routes, repo.rs: git/watch/file routes), single instance (lock.rs),
                    idle exit (idle.rs); no GPUI. Runs standalone on a server too: cli.rs
                    (`start`, `status`, `pair`, `--listen`, `--service`), pair.rs (link + QR)
  mothr-projects    project discovery, fuzzy search (nucleo), pins/recents, repo browsing
  mothr-usage       account limits: Claude OAuth usage, Codex logs, Copilot quotas, Hermes
  mothr-git         the git graph's git: history, lane layout (lanes.rs, checked against recordings of
                    VS Code's Git Graph in lanes_fixtures/), commit details and diffs, actions
                    (actions.rs), a repo watcher;
                    a chat's checkout changes (changes.rs: what differs from the branch's base, patches clipped
                    to limits) and its working-tree watcher; committing (ship.rs);
                    worktree.rs: a git worktree per chat (create, `.worktreeinclude`, status, remove);
                    ship.rs: commit, push, branch state and the diffs a commit message is written from
  mothr-github      the gh CLI: sign-in state, auth helpers (`gh auth login --web`), workflow runs;
                    pr.rs: pull requests (find, read checks/reviews, create, merge, failed logs, prompts for the agent)
  mothr-design      Design-mode JSON DSL, loader, watcher, exporters, the live Storybook / preview
                    servers (studio.rs), agent instructions
  mothr-skills      skill library: install from GitHub/git/links/folders, discovery (skills.sh)
  mothr-terminal    terminals beside chats: user's login shell on a pty, screens for remote
  mothr-webview     helper binary `mothr-webview` (wry + tao, `--features window`): one page in
                    a window with a persistent profile; ships next to `mothr` in every build
  mothr-remote      Web Push to browsers (push.rs, assets/sw.js), axum server (server.rs) + the embedded web app (web.rs, built by apps/web),
                    auth, tunnels (Tailscale, Dev Tunnels), QR; LocalServer = the hub's loopback
                    endpoint for the desktop; door.rs (joining without a link: /api/hello,
                    /api/join, tailnet same-owner trust) and nearby.rs (mDNS + tailnet discovery);
                    share.rs + share/: the server behind public links to files, apart from the rest
                    (page.rs: its pages, carry.rs: Tailscale Funnel, cloudflared, devtunnel)
  mothr-client      remote-API client: client.rs + model.rs (the phone and web app's `Client` and its
                    `Store`), attention.rs (what needs the user), pairing.rs;
                    local.rs, ssh.rs = the desktop's link to its hubs
  mothr-mobile      the phone app's native library (`libmothr.so`): bridge.rs (UniFFI: what the shell in
                    apps/mobile does for the app and tells it), device.rs (mothr-pocket's Platform over
                    it), background.rs (connections and notifications off screen), android.rs (surface,
                    touches, keys through vendor/gpui-mobile)
  mothr-emoji       emoji on the phone from Android's own font: draws its vector glyphs (COLRv1), which
                    GPUI's text system can't; vendor/gpui-mobile puts it around that text system
  mothr-artifacts   what agents make: slide format, Markdown → PDF / DOCX / PPTX / HTML (own PDF
                    writer, hand-written Office XML), headless-Chromium printing of web pages
  mothr-webview     one page in a window of its own (wry + tao), behind the `window` feature
  mothr-screen      screen sharing, Mothr's own: host.rs (in the hub, /api/screen/*) starts a stream
                    process per viewer, the app's `mothr --screen-serve` (serve.rs: capture.rs,
                    wlr.rs, portal.rs → yuv.rs → codec.rs H.264 → net.rs QUIC, proto.rs; flight.rs
                    decides how many frames may be on their way; inject.rs input, wlkeys.rs the
                    wlroots keyboard); view.rs is the viewer window (`mothr --screen-view`, desktop
                    `screen.rs`), drawn by render.rs (wgpu, YUV → RGB in a shader), with the
                    control panel over it (panel.rs), who has the keyboard (hold.rs: Esc five
                    times lets go) and the system's shortcuts (grab.rs); display.rs makes
                    virtual displays. codec.rs encodes and decodes on the GPU through media.rs,
                    which loads `mothr-media` at run time (native/: media.c over a small
                    LGPL FFmpeg, built by native/build.sh, shipped next to `mothr` by build.yml);
                    OpenH264 is only the fallback. Features: `capture` and `viewer` link
                    capture/window libraries and are on only in the app, never in mothr-hubd
  mothr-update      updates: newest GitHub release, SHA256SUMS-checked downloads, the Linux,
                    Windows and macOS install layouts (install.rs); used by the desktop app
                    (all of it), mothr-mobile (the APK) and mothr-client (the hub for another computer)
mothr-design/       Mothr's own design system written in its Design DSL (system.json)
install.sh          the public Linux and macOS installer (raw.githubusercontent.com/…/main/install.sh);
                    keep it to bash 3.2 and BSD tools (macOS's)
scripts/            set-version.sh (sets the version), changes.sh (next version and notes, one
                    change per PR); used by the release workflows
.agents/skills/     task skills for agents working on this repo (.claude/skills links here)
```

## Invariants

- **One reducer.** Every view (hub, desktop, web app, phone via mothr-client) applies the
  same `SessionEvent`s through `SessionState::apply` (`crates/mothr-core/src/session.rs`).
  Never apply an event any other way.
  Compact chats fold tool calls the same way everywhere too: `fold_steps`
  (`mothr-core/src/steps.rs`).
- **One component library.** What two apps show is one view in `mothr-ui`, used by the desktop,
  the phone and the browser; don't write a second one in `apps/desktop` or `mothr-pocket`. A
  shared view asks its `Host` for data and actions and never knows which app it is in; what
  differs by input is `mothr_ui::theme`'s touch mode (`tappable()`, `menus::item`), not a fork.
  `mothr-ui` and `mothr-pocket` also compile for `wasm32-unknown-unknown`, Android and iOS: no
  threads, `std::fs`, processes, `Instant::now` from std or tokio runtime in them.
- **Remote transcripts are fetched per chat.** The phone and the web app connect with
  `?transcripts=on_demand`: the snapshot holds `SessionState::outline`s, opening a chat fetches
  the newest page of its transcript, and scrolling up fetches the pages before it (`server.rs`;
  `Store` in `mothr-client/src/model.rs`). The bookkeeping
  (what was asked for, what is held, what's above it, surviving a reconnect) is
  `mothr-client/src/pages.rs`, shared by the phone's `Store` and the desktop's: the desktop asks
  for outlines when its hub isn't on this computer (`HubClient::request_transcript`, chats on
  screen get their pages through `Store::show_chats`). Never put whole transcripts in one
  message again. Events reach a partly loaded chat through
  `SessionState::apply_partial`. If `apply`, a chat list or notifications
  start to depend on more entries, `outline`, `Unloaded` and `apply_partial` must cover them.
- **Each device decides what it notifies about.** What can be told is one list everywhere:
  `HubApi::news` / `Store::news` (requests and ends of chats from `SessionState::attention`, plus
  the hub's `Alert`s). A device filters it by its own `NotifyPrefs` and tells what `Fresh` says is
  new (`mothr-core/src/notify.rs`): the desktop in `alerts.rs`, the phone in `background.rs`, a
  browser through its subscription in the hub (`push.rs`). Only what waits for the user is on by
  default (`NotifyKind::usual`); anything else new starts off. The hub reads the user's GitHub
  notifications only while a device wants them (`WatchGithubInbox`).
  While the user is at a desktop app (`AppCommand::Desk`, a lease it renews; `HubApi::desk`),
  phones and browsers tell nothing: `Fresh::look` takes the `Desk`. An alert is read once for
  every device (`SeeAlerts`), and shows on its chat's row and in the list (`mothr-ui` news.rs).
- **Drivers only translate.** Agent-protocol specifics stay in `mothr-agents`; the hub and UI
  speak only `SessionCommand` / `SessionEvent` / `AppCommand` / `HubEvent`.
- **The hub is reached only through `HubApi`.** The remote server goes through it; the server
  turns `POST /api/command` bodies into `AppCommand`s verbatim, so a new `AppCommand` is
  remote-callable as soon as the hub handles it.
- **The desktop is a client of hub processes, one per computer.** It never holds a `Hub`: it
  uses a `HubClient` (`mothr-client/src/local.rs`) per computer: this one's over the hub's own
  loopback endpoint (`hub.json` in the data folder says where and with which token), another's
  by pairing link (an address and a token) or over SSH (`mothr-client/src/ssh.rs`: the system's
  `ssh` installs and starts `mothr-hubd` there and forwards its port). Routes: the remote API
  plus `mothr-hubd/src/admin.rs`, which the phone server of a hub serves too, so a pairing link
  works for desktops. Settings are cached in the client and written through
  (`HubEvent::Settings` goes to desktops only: they hold the remote token). A new thing the
  desktop needs from the hub is a route there, not a shortcut to a crate. Raise `PROTOCOL`
  (`mothr-core/src/daemon.rs`) when a change would break an older hub or desktop. Chats must not
  depend on the desktop being open: keep hub-side state in the hub.
  Each computer is a `Workspace` over its own `Store` (`ui/shell.rs` shows the one on screen,
  `computers.rs` keeps the list, connects the saved ones and counts "needs you"); desktop-wide
  settings (theme, size, updates, the saved computers) always live in this computer's hub
  (`Store::desktop`). Anything the desktop reads from the hub's computer **by path** goes
  through `apps/desktop/src/repo.rs`: git (`mothr_git::rpc::Call` over `POST /api/git`), watches
  (`/api/watch`: the git graph, the Changes panel), files (`/api/fs/file`, `/api/fs/upload`:
  chat pictures, attachments), `is_repo`; each keeps the direct fast path when
  `HubClient::is_local()`. Never call `mothr_git`, `std::fs` or a file dialog on a path that
  belongs to the hub from a view. Design files come as raw files (`/api/design/*`,
  `mothr_design::DesignFiles`, watch kind `design`) and are parsed here; the artifact panel
  fetches the file it shows (`/api/fs/file`, `/api/fs/stat`) into a local copy. What still
  assumes the hub is on this computer: the design studio's servers (Storybook and the live
  preview run beside the desktop, from the design as loaded; the repo's own Storybook only
  starts for a repo on this disk, and so does the web window of `mothr-webview`), the actions
  that open or reveal a folder in the file manager and "Download archive" (disabled or refused
  for another computer).
- **Terminals stream raw bytes.** The hub keeps each shell's bytes (`mothr-terminal` stream.rs)
  and a viewer feeds them to its own `Mirror`; phones and browsers get screen snapshots.
- **Updates must not trip over a running hub.** The hub outlives the app, so every install
  layout ships `mothr-hubd` next to `mothr` and `mothr-update` swaps it like the app (Windows
  renames both aside). The app replaces an idle hub of another version when it starts.
- **An agent's main account is `None`.** With several accounts (`mothr-core/src/account.rs`,
  only for `AgentKind::supports_accounts`), chats, drafts, workspaces and usage name the account
  they are on, and nothing at all for the login the CLI has anyway, so old files and single-account
  users see no difference. An added account is a `CLAUDE_CONFIG_DIR` in `<data>/accounts/` whose
  entries link to `~/.claude`, except the login and the CLI's own state
  (`mothr-agents/src/accounts.rs`); never copy a login between folders, refreshing one would
  break the other. Limits are keyed by provider **and** account, and views show accounts only
  when `account_choices` has any. Moving a chat to another account is always the user's doing.
- **Capabilities are explicit.** Per-agent features are gated by `AgentKind::supports_*`
  (`supports_edit`, `supports_steering`, `supports_remote_control`, `supports_accounts`) and `AgentKind::modes`: each
  agent offers exactly its own permission modes under its own names (`ModeSpec` labels), never
  another agent's. The hub refuses a mode the chat's agent lacks, and `PermissionMode::for_agent`
  maps stored ones to the nearest. Don't hard-code mode names in a view.
  Don't branch on the agent kind in the UI for something a capability should say.
- **Windows is a release target.** Start child processes through
  `mothr_core::process::no_window` (tokio: `no_window(cmd.as_std_mut())`), or every agent,
  `git` or probe flashes a console window from the GUI app. Get the home directory from
  `mothr_core::config::home_dir()`, never `$HOME` (Windows doesn't set it), and gate
  Unix-only code with `cfg(unix)`.
- **The hub starts through `mothr_core::process::spawn_background`.** Never `Command::spawn` it
  yourself: a plain child, even after `setsid`, stays in the control group of the app's launcher
  (on Linux usually an `app-*.scope`), and a session manager or reaper that stops the scope takes
  the hub and the chats with it. With a systemd user manager it becomes a transient user unit
  (`mothr-hubd-<hash of the data folder>`, `systemd-run --user --collect`, the app's environment
  passed on, output appended to `hub.log`); without one, or on macOS and Windows, it is the
  detached child it always was. Stop it with `systemctl --user stop mothr-hubd-*` (or Settings →
  Background hub) when testing; `ui-shot.sh stop` does it for its profile.
- **Settings are never dropped silently.** `Settings::load_checked` (the hub's read) keeps what
  it can read, copies a file with anything unusable to `settings.toml.bak-<time>` and has the hub
  tell the first client that connects (`Hub::notify_on_connect`). Maps keyed by agent skip an
  entry they don't know instead of failing the file (`lenient_map`); give a new map of that kind
  the same attribute.
- **macOS is a release target too.** The app ships as `Mothr.app` (`apps/desktop/macos/`), so
  it starts from Launchpad with launchd's minimal `PATH`; agent detection adds the usual bin
  folders (`detect.rs`). Keyboard shortcuts use `cmd` there (`k!` in `main.rs`). From Linux,
  macOS-only code can't be compiled; CI's `macos` job lints it (see the `release` skill).
- **Persisted data stays readable.** Transcripts (`<data>/sessions/<id>.json`) and
  `settings.toml` are serde of the core types. New fields get `#[serde(default)]` (or
  `skip_serializing_if`) so files from older versions still load; see
  `crates/mothr-hub/tests/workspaces.rs`, which loads a chat saved before workspaces existed.

- **Public links reach nothing but copies.** A shared file (`mothr-core/src/share.rs`) is copied
  into `<data>/shares/` by the hub (`mothr-hub/src/shares.rs`), and `mothr_remote::ShareServer`, a
  server of its own on a loopback port, answers `/s/<secret>` through `ShareSource`, which gives it
  only those copies. Never add a route to it that reads a path, a session or the hub, never put a
  tunnel in front of the phone server for this, and never say more than "not found" about a link
  that ended or a file behind a password. It and its tunnel run only while something is shared
  (`mothr-hubd/src/sharing.rs`). A chat's list of files is worked out from its transcript
  (`mothr-core/src/chat_files.rs`); ids a client sends are looked up in it, never used as paths.

## Where a change has to land

Most features cross layers. Before you call something done, walk its row:

| Change | Touch |
| --- | --- |
| New/changed `SessionEvent` | `session.rs` enum + `SessionState::apply` (+ unit test there); `mothr-client/src/model.rs` if the phone reacts to it; rendering in the desktop's `ui/chat.rs` and `mothr-pocket`; driver(s) that emit it |
| New/changed `SessionCommand` | `session.rs`; both drivers (`claude.rs`, `acp.rs`), or a capability gate; the shared view in `mothr-ui` that offers it, or the desktop's and `mothr-pocket`'s; a `Client` method in `mothr-client/src/client.rs` when it isn't just a command |
| New `AppCommand` | `hub.rs` enum; `Hub::dispatch` in `mothr-hub/src/lib.rs`; desktop caller via `Store::dispatch`; `mothr-pocket` through `Client::command` if the phone and browser need it |
| New `HubEvent` | `hub.rs`; hub broadcast; `apps/desktop/src/store.rs::on_event`; `mothr-client/src/model.rs` |
| New or renamed permission mode of an agent | `agent.rs` (`AgentKind::modes`, and a `PermissionMode` variant only for a policy no existing one covers, with `closest_in`); `policy.rs::wire` for ACP agents (`claude.rs::claude_mode` for Claude Code); `mode_icon` in `mothr-ui/src/options.rs`; a test in `agent.rs` |
| New artifact kind or export format | `ArtifactKind` / `ArtifactFormat` in `mothr-core/src/artifact.rs`; `mothr-artifacts` (`export`, tests that open the output); the shared `mothr-ui/src/artifact.rs` card, the desktop's panel (`ui/artifact.rs`) and `mothr-pocket/src/artifact.rs` |
| New thing the desktop reads or does by path on the hub's computer (a repo, a folder, a file) | a route in `mothr-hubd/src/repo.rs` (or a `Call` in `mothr-git/src/rpc.rs`), a method on `apps/desktop/src/repo.rs` that keeps the direct path for a local hub, and the view calls that; disable "Open in file manager" style actions when `!hub.is_local()` |
| New kind of notification | `NotifyKind` in `mothr-core/src/notify.rs` (label, detail, group, `usual`: off unless the user is waited for); who says it: `SessionState::attention` for a chat's, `mothr-hub/src/alerts.rs` for the rest; the settings pages, the palette and every device list the kinds by themselves |
| New setting | `config.rs` `Settings` with a serde default; the section it belongs to in `ui/settings/` (a new section: `Section` in `ui/settings.rs`); a `config.rs` test if it has logic |
| New agent or agent capability | `agent.rs` (`AgentKind`, `ALL`, names, `modes`, `supports_*`); `detect.rs` (binary candidates, `Transport`); logo in `crates/mothr-ui/assets/logos` + `assets.rs` + `NOTICE.md`; `crates/mothr-remote/examples/demo.rs` |
| Design token / color | `mothr-ui/src/tokens.rs` (+ `theme.rs::tune` for component colors); `DESIGN.md`; `mothr-design/system.json`. The phone uses the same tokens (`mothr-ui`) and so does the web app; only its loading page (`mothr-remote/assets/app.html`) repeats a few of them |

## Building and checking

```sh
bun install                                   # once: Turborepo
bun run dev                                   # run the desktop app
bun run test                                  # every workspace's tests must pass
bun run lint                                  # clippy -D warnings (+ mobile lint)
cargo test --workspace                        # Rust only, without turbo
cargo test -p mothr-core                      # one crate (fast loop for reducer changes)
cargo clippy --workspace --all-targets        # keep it warning-free
```

- CI only lints feature PRs. Required checks on `dev` and `main`: `rust` (clippy `-D warnings`,
  `.github/workflows/ci.yml`), `pr-title` (a lowercase Conventional Commit title) and
  `pr-checklist` (`pr-title.yml`). The apps are built only by release PRs, releases and the
  nightly dev build, so before opening a PR build both locally and tick them in the template, or
  `pr-checklist` fails:
  `cargo build -p mothr-app`, `RUSTUP_TOOLCHAIN=1.99.1 ./gradlew :androidApp:assembleDebug`
  (in `apps/mobile`), `cargo test --workspace`, and clippy.
- The web app is WebAssembly, built apart: `bun apps/web/build.ts` (needs the
  `wasm32-unknown-unknown` target, the `wasm-bindgen` CLI of the version in Cargo.lock, and
  `wasm-opt`), then build `mothr-hubd` again to embed it. Without it everything still builds and
  the page says the web app is missing; releases set `MOTHR_REQUIRE_WEB` so theirs can't.
  While working on it: `bun apps/web/build.ts --dev --out <dir>` and a server started with
  `MOTHR_WEB_DIR=<dir>`. Lint it with
  `cargo clippy -p mothr-web --target wasm32-unknown-unknown -- -D warnings` (CI does).
- Debug builds use `opt-level = 1` (dependencies at 3) and keep only line numbers of our crates as
  debug info (`CARGO_PROFILE_DEV_DEBUG=full` for a debugger); release uses thin LTO and one codegen
  unit, so `cargo build --release` takes several minutes. Don't use it as an edit loop.
- Windows code paths compile only for a Windows target. From Linux, check them with
  `XWIN_ACCEPT_LICENSE=1 cargo xwin clippy --target x86_64-pc-windows-msvc --workspace --all-targets`
  (CI's `windows` job runs the same, but only on pull requests into `main`); the `release` skill
  has the Wine recipe.
- Linux needs the GPUI system libraries: Vulkan, xkbcommon (+x11), wayland, x11-xcb,
  fontconfig, freetype, PipeWire and libgbm (screen capture; the release workflow's apt list is
  the reference; nasm and libva-dev to build `mothr-media`), and GTK 3 with
  WebKitGTK 4.1 (`libgtk-3-dev`, `libwebkit2gtk-4.1-dev`) for the `mothr-webview` helper, which
  is built apart: `cargo build -p mothr-webview --features window`. CI lints it too.
- **Mobile** needs JDK 17, the Android SDK and NDK r28. Gotchas:
  - Gobley 0.3.7 can't read Cargo 1.100+'s build-dir layout, and GPUI needs more than 1.93;
    build with `RUSTUP_TOOLCHAIN=1.99.1 ./gradlew …` (CI pins the same).
  - If both `ANDROID_HOME` and `ANDROID_SDK_ROOT` are set to different SDKs, AGP refuses to
    configure; unset one (`env -u ANDROID_SDK_ROOT ./gradlew …`).
  - Release builds are R8-minified. JNA, the UniFFI bindings (`dev.mothr.bridge`) and the
    classes gpui-mobile finds by name (`dev.gpui.mobile`) are kept by
    `androidApp/proguard-rules.pro`; keep it in step if bindings move packages.

## Tests

- Unit tests sit next to the code (`#[cfg(test)]`); the reducer (`session.rs`), diffing
  (`diff.rs`), edit tracking (`agents/edits.rs`), skills and config have the most.
- Integration tests: `crates/mothr-hub/tests` (a real `Hub` on a throwaway `MOTHR_HOME`, one
  test per file because it sets the env var), `crates/mothr-remote/tests/server.rs` (HTTP/WS
  API), `crates/mothr-client/tests/client.rs` (client against a server).
- No test runs real agents. For a driver change, run the headless `drive` example against the
  real binary (see the `agent-drivers` skill) and say in your report which agents you tried.

## Running it

Always on an isolated profile: `MOTHR_HOME=$(mktemp -d) cargo run`. The agents keep using
their own logins (`~/.claude`, `~/.codex`, …). Developer hooks (`MOTHR_OPEN`,
`MOTHR_DEV_PROMPT`, `MOTHR_PREFILL`, `MOTHR_TRACE`, …) and examples (`drive`, `past`, `demo`,
`skills`, `export_design`) are listed in the README. The `run-mothr` skill has the full recipes
for the desktop app, the web app and the phone app on an emulator. For UI work, verify with
screenshots: `.agents/skills/desktop-ui/scripts/ui-shot.sh shot out.png MOTHR_OPEN=settings`
runs Mothr in a headless gamescope (nothing opens on screen) and writes a PNG to look at.

## UI rules

- **Everything you can do is in the command palette** (`ui/palette.rs`). Each view says what can
  be done in it in a `commands.rs` beside it (`ui/chat/commands.rs`, `ui/settings/commands.rs`),
  and for a view from `mothr-ui` in `ui/commands/` (the palette is the desktop's): a new
  button, menu item, shortcut or setting is a new command there too, calling the same method.
  The git graph's right-click menus reach it by themselves (`git_graph/menus.rs`).
- Every size goes through `tokens::sz()` (UI scale), never raw `px()` for UI dimensions.
- Colors come from the palette (`tokens::p(cx)`); never hard-code hex in views. New component
  colors are mapped in `mothr-ui/src/theme.rs::tune`.
- Follow DESIGN.md: quiet chrome, one accent (violet) for live state and selection, monochrome
  primary controls, no gradients/glows/sparkles in the chrome, calm 120–320 ms motion.
- Agents keep their identity through their brand tint and logo, never through chrome.
- Keep copy short and plain ("Needs you", "Remote on"); name the real agent, command or path;
  never overstate state (DESIGN.md → Voice).

## Git workflow

- Git flow. Branches: `main` (stable: only what was released) ← `release/*` and `hotfix/*` ←
  `dev` (unstable, untested integration) ← feature branches. The initial MVP lives on `mvp`,
  branched from `dev`. Feature branches and PRs target `dev`. `dev` and `main` change only
  through pull requests; `main` only through the release and hotfix pull requests that the
  Prepare release workflow opens. After each release the release workflow merges `main` back
  into `dev`.
- Commit messages follow [Conventional Commits](https://www.conventionalcommits.org/):
  `feat(hub): …`, `fix(desktop): …`, `docs: …`, `refactor(agents): …`, `test(core): …`,
  `ci: …`, `chore: …`. The scope is the crate without the `mothr-` prefix (`desktop` and
  `mobile` for the apps); list several, comma-separated, when a change spans them. An
  organization ruleset rejects any other commit message on `main`, `dev`, `mvp` and `patch/**`,
  including the commits inside a pull request (reword "wip" commits before merging) and
  GitHub's "Merge branch …" commits from the Update branch / Resolve conflicts buttons.
- The version comes from those commit types, one per pull request (squash or merge, the PR
  title counts, a `patch/*` PR counts as each of its commits; `scripts/changes.sh`): `feat` → minor,
  `fix`/`perf` → patch, `!`/`BREAKING CHANGE` → major. Don't bump versions by hand: the Prepare
  release workflow commits `version` in Cargo.toml (the Android app reads it from there) on the
  release branch, and nightly dev builds stamp theirs at build time. Never write the bracketed
  skip-ci marker in a commit message or PR title, even quoted. See the `release` skill.
- Don't commit `target/`, `.codegraph/` contents, `apps/mobile/**/build`, or anything from a
  real `MOTHR_HOME` (transcripts, settings, tokens). Pairing links carry a secret token.

## Skills for this repo

Task recipes live in `.agents/skills/` (Claude Code sees them through `.claude/skills`):

- `run-mothr`: launch the desktop app, web app or phone app on an isolated profile and check
  a change works.
- `protocol-change`: add or change a `SessionEvent`, `SessionCommand`, `AppCommand` or
  `HubEvent` across every layer.
- `agent-drivers`: debug or extend the Claude Code and ACP drivers, or add an agent.
- `desktop-ui`: build or restyle GPUI views with the design tokens, and check them through a
  headless gamescope screenshot loop (`scripts/ui-shot.sh`): look, fix, look again.
- `release`: how releases are cut, how users get updates (installer, desktop, phone), how to
  test updates locally, and how to fix a failed release run.
