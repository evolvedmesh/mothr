# Mothr

A native, GPU-rendered desktop app for coding-agent chats. Mothr runs **Claude Code, GitHub
Copilot, Codex, OpenCode and Hermes** behind one interface of its own. It talks to each agent
over its machine protocol and never shows the agent's terminal UI. A companion Android app and a
web app let you follow and answer your chats from your phone.

Built in Rust with [GPUI](https://gpui.rs) via [`gpui-kit`](https://gpui-kit.com). Mothr is
released for Linux (x86_64, X11 and Wayland), macOS (11 Big Sur and later, Apple silicon),
Windows (x64, 10 version 1903 and later) and Android. Dark and light themes follow your system live, and
the interface size can be set from 100% to 145% for high-resolution screens. The visual
language is documented in [DESIGN.md](DESIGN.md); type is set in Geist, which is bundled with
the app.

## Install

| Platform | How | Updates |
| --- | --- | --- |
| **Linux** (x86_64) | the install script below | automatic, in the app |
| **macOS** (Apple silicon) | the same install script, or the disk image from the [latest release](https://github.com/evolvedmesh/mothr/releases/latest) | automatic, in the app |
| **Windows** (x64) | installer from the [latest release](https://github.com/evolvedmesh/mothr/releases/latest) | automatic, in the app |
| **Android** phone app | APK from the [latest release](https://github.com/evolvedmesh/mothr/releases/latest) | in the app |
| iOS | not released yet | — |

Mothr runs the agents you already use. Install and sign in to at least one of
[Claude Code](https://docs.anthropic.com/en/docs/claude-code), GitHub Copilot CLI, Codex
(`codex-acp`), OpenCode or Hermes; Mothr finds them on its own.

### Linux and macOS

```sh
curl -fsSL https://raw.githubusercontent.com/evolvedmesh/mothr/main/install.sh | bash
```

The script finds out which system it's on and installs the newest release for your user,
without `sudo`:

- **Linux:** the app in `~/.local/lib/mothr`, one folder per version, and a Mothr entry with its
  icon in your application menu: search for "Mothr" in your desktop's launcher
- **macOS:** `Mothr.app` in `~/Applications` (Apple silicon; Intel Macs aren't released for,
  0.4.0 was the last build for them): search for "Mothr" in Spotlight or find it in Launchpad, right after installing
- on both, the `mothr` command in `~/.local/bin`

The download is checked against the release's `SHA256SUMS` before anything is installed. To
read the script first:

```sh
curl -fsSLO https://raw.githubusercontent.com/evolvedmesh/mothr/main/install.sh
less install.sh
bash install.sh
```

**Requirements.** Linux: a glibc 2.39+ distribution (Ubuntu 24.04+, Debian 13+, Fedora 40+,
Arch and other rolling releases), a Wayland or X11 desktop, and a working Vulkan driver (Mesa
or NVIDIA); the installer tells you which packages to add if a library is missing. macOS: 11
Big Sur or later. For the Design studio's own window (`mothr-webview`, shipped next to `mothr`
in every download), Linux also wants WebKitGTK 4.1 (Debian/Ubuntu `libwebkit2gtk-4.1-0`, Fedora
`webkit2gtk4.1`, Arch `webkit2gtk-4.1`) and Windows the WebView2 runtime (part of Windows 11 and
kept current on Windows 10 through Edge). It's optional: without it, pages open in your browser.

**Options.** Pass them after `bash -s --`, e.g.
`curl -fsSL …/install.sh | bash -s -- --version 0.2.0`:

| Option | Does |
| --- | --- |
| `--version <x.y.z>` | install that release instead of the newest |
| `--dir <path>` | put the app somewhere else (default `~/.local/lib/mothr` on Linux, `~/Applications` on macOS, or `MOTHR_INSTALL_DIR`) |
| `--bin-dir <path>` | put the `mothr` command somewhere else (default `~/.local/bin`, or `MOTHR_BIN_DIR`) |
| `--no-menu-entry` | don't add Mothr to the application menu (Linux) |
| `--uninstall` | remove Mothr; your chats and settings stay |

**Updates.** Mothr checks for a new release shortly after it starts and every 6 hours. When
there is one, **Update to Mothr x.y.z** appears at the bottom of the sidebar. Click it and
Mothr downloads the new version, checks it against the release's `SHA256SUMS`, puts it in
place without touching the running one and restarts into it. If chats are still working, it waits and shows
**Restart to update** instead, so nothing is cut off. Settings → Updates has the same controls,
plus **Install updates automatically** (off by default): with it on, new versions download and
install in the background and the next start uses them. Running the install script again also
updates (or repairs) an install. Update checks only contact GitHub, and only send Mothr's
version (as the user agent).

**Uninstall.**

```sh
curl -fsSL https://raw.githubusercontent.com/evolvedmesh/mothr/main/install.sh | bash -s -- --uninstall
```

Chats and settings stay in `~/.config/mothr` and `~/.local/share/mothr` on Linux, and in
`~/Library/Application Support/mothr` on macOS; delete those folders to remove them too.

**Manual install.** Download `mothr_<version>_linux_x64.tar.gz` and `SHA256SUMS` from the
[latest release](https://github.com/evolvedmesh/mothr/releases/latest), check it with
`sha256sum -c --ignore-missing SHA256SUMS`, unpack it anywhere and run `./mothr`. A copy
installed this way doesn't update itself; Settings → Updates tells you when there's a new
version.

**Disk image (macOS).** Download `mothr_<version>_macos_arm64.dmg` from the
[latest release](https://github.com/evolvedmesh/mothr/releases/latest), open it and drag Mothr
to Applications. Mothr isn't notarized by Apple yet, so the first time you open a copy
downloaded in a browser, macOS says it can't check it: open System Settings → Privacy &
Security and click **Open Anyway** (on macOS 14 and earlier, Control-click Mothr → Open). The
install script doesn't hit this, because `curl` doesn't mark its downloads. Any Mothr in a
folder you can write to (Applications or `~/Applications`) updates itself like one from the
script; uninstall it by moving it to the Bin.

### A server (hub only)

To run agents on a Linux or macOS server, install only the hub (no GUI libraries needed):

```sh
curl -fsSL https://raw.githubusercontent.com/evolvedmesh/mothr/main/install.sh | bash -s -- --hub
```

`--service` also installs a user systemd unit (Linux) or launchd agent (macOS) that keeps it
running; `--hub --uninstall` removes both. The hub listens on `127.0.0.1` only. Reach it from a
Mothr desktop with Add computer → Over SSH, or run `mothr-hubd pair` for a pairing link and QR
code (`--tailscale`, `--devtunnel`, or `--listen HOST:PORT`, which opens the server to that
network: anyone who reaches it and has the token can run agents there; the port is used as
given, and a port that stays busy is an error, not a different port). The phone app pairs with
that link too, with no desktop app involved. `mothr-hubd --help` lists the commands (`start`,
`status`, `pair`).

### Windows

Download `mothr_<version>_windows_x64_setup.exe` from the
[latest release](https://github.com/evolvedmesh/mothr/releases/latest) and run it. It installs
for your account only (no administrator rights) into `%LOCALAPPDATA%\Programs\Mothr` and adds
Mothr to the Start menu. The installer isn't code-signed yet, so SmartScreen may ask you to
confirm it (**More info → Run anyway**). To check the download first, compare
`Get-FileHash mothr_<version>_windows_x64_setup.exe` in PowerShell with its line in
`SHA256SUMS`. Windows 10 version 1903 or later, or Windows 11, is needed.

**Updates** work as on Linux and macOS: Mothr checks shortly after it starts and every 6 hours, and
**Update to Mothr x.y.z** in the sidebar downloads the new version, checks it against
`SHA256SUMS`, puts it in place and restarts (Settings → Updates has the same controls and
**Install updates automatically**). Running a newer installer also updates.

**Uninstall** from Settings → Apps → Installed apps → Mothr. Chats and settings stay in
`%APPDATA%\mothr`; delete that folder to remove them too.

**Portable.** `mothr_<version>_windows_x64.zip` holds the same app: unzip it anywhere and run
`mothr.exe`. A copy used this way doesn't update itself; Settings → Updates says when there's a
new version and links its installer.

### Android

1. On the phone, open the [latest release](https://github.com/evolvedmesh/mothr/releases/latest)
   and download `mothr_<version>_android_arm64-v8a.apk`.
2. Open it and allow your browser to install apps when Android asks.
3. On the desktop, turn on Settings → Remote, then scan its QR code from the app. See
   [apps/mobile/README.md](apps/mobile/README.md#pairing) for Tailscale and other options.

**Updates.** The app checks for a new release when it starts and twice a day. When there is
one, **Update** appears above your chats: tap it and the app downloads the new version, checks
it against the release's `SHA256SUMS` and hands it to Android's installer. The first update
asks you to allow installs from Mothr and to confirm; on Android 12 and later, updates after
that usually install without asking again. Settings has **Check** beside the version, and
**Download updates** (off by default) to download new versions in the background so they're
ready to install.

## Features

- **Agent detection.** Finds installed agents on `PATH` and in the usual install locations, and
  shows their versions. Copilot runs through its native binary directly, so a broken Node install
  doesn't break it.
- **One chat UI for every agent**:
  - streaming Markdown, collapsible thinking
  - tool cards with diffs and output; in compact chats (the default) each run of finished tool
    calls folds into one line, "Ran 3 commands · Edited 2 files", that opens to show them
    (Settings → Chats → Chat detail on the desktop, Appearance on the phone, a chat's menu on the web)
  - plan checklists, turn timing and cost
  - file and image attachments (picker or drag and drop)
  - model, reasoning-effort and context-window (200k, 1M) pickers, remembered for new chats
  - generated chat titles (a small Claude model names each chat when Claude Code is installed)
  - a Settings switch to hide the agent's reasoning text
- **Interactive agents.** Permission requests appear as inline Allow / Always allow / Deny cards.
  Agent questions (`AskUserQuestion`, ACP elicitation) appear as option chips with a free-text
  "Other" field. Plan approval (`ExitPlanMode`) can switch the chat to accept-edits.
- **What the agent makes opens beside the chat.** Every agent, Claude Code included, gets a
  `present_artifact` tool from Mothr's own MCP server. Ask for a document, a README, a
  presentation, a web page or a diagram and the agent writes it to a file and calls the tool; a
  card appears in the chat and a panel opens on the right (once per artifact; closing it keeps
  it closed, the card reopens it):
  - **Documents** are Markdown, read at a comfortable width.
  - **Slides** are Markdown with a line holding only `---` between slides (optional front
    matter `title:`; `<!-- notes -->` are speaker notes). They show as paged 16:9 slides with
    previous and next buttons, a thumbnail strip and the arrow keys.
  - **Web pages** show as a picture when Chromium, Chrome or Edge is installed, and "Open page"
    shows the live page in a window of its own (`mothr-webview`, or the system browser).
  - **Pictures** (PNG, JPEG, SVG…) show as they are.
  - The panel follows the file while the agent changes it, and keeps a copy each time the agent
    shows it again with other content: pick an earlier **version** in the header.
  - **Export** (the panel's menu and the card's): documents as PDF, Word, HTML or Markdown (or
    copy it); slides as PDF, PowerPoint, an HTML slideshow or Markdown; web pages as the file
    or, with a Chromium-family browser installed, PDF. No tool is needed for the rest: the
    files are written by Mothr (`mothr-artifacts`). Pictures aren't carried into PDF, Word and
    PowerPoint files yet, only their alt text.
  - The phone app and the web app open them full screen (web pages run in a sandboxed frame)
    and share or save an export.
- **Every file a chat made, in one list.** The Files button in a chat's header (a chip on the
  phone and the web; "Show Files" in the command palette) lists what the agent showed and the
  documents, pages, pictures and office files it only wrote, its subagents' too, with claude.ai
  artifacts among them. It works for older chats as well: the list comes from the transcript.
  - Open a file, export it, copy its path, show it in its folder, or **Ask for a change**, which
    names it in your next message. **Download all** saves them as one zip.
  - **Share with a link** gives a file a public address. Anyone with the link sees that file and
    nothing else: the address holds a 192-bit secret, and a separate small server that knows only
    the shared copies answers it. You choose when it ends (7 days unless you change it), whether
    it asks for a password and whether the file can be downloaded, see how often it was opened,
    and stop it at any time. People see a copy from when you shared; when the file changes you
    decide whether to update the link. Web pages an agent made run in a sandboxed frame.
  - Links need [Tailscale](https://tailscale.com/download) (with Funnel), `cloudflared` or
    `devtunnel` on the chat's computer, and work while it is on and running Mothr. The tunnel runs
    only while something is shared. With Tailscale the address stays the same; the other two get a
    new one each time they start, so links sent before stop working. Settings → Remote → Shared
    files picks which one, how long new links work, and lists every link.
- **Each agent's own permission modes**, under its own names, and nothing else: Claude Code
  has Manual, Accept edits, Plan, Auto and Bypass Permissions; Copilot has Agent, Plan, Assisted,
  Allow All and Autopilot; Codex has Read Only, Default and Full Access; OpenCode has Build and
  Plan; Hermes has Default, Accept Edits and Don't Ask. The agent enforces its own mode; where an
  ACP agent doesn't report one, Mothr's policy stands in. Modes that approve everything are shown
  in red. A chat from before this (or a remote client) that names a mode its agent lacks gets the
  nearest one it has.
- **Orchestrator chats and subagents.** When an agent spawns subagents (Claude Code's
  Agent/Task tool), the chat is marked as an orchestrator:
  - the sidebar shows a running/total pill; the subagents themselves are not listed there
  - the chat header shows one chip with how many subagents run, finished and wait for you;
    clicking it replaces the transcript with a map: the orchestrator on the left, its
    subagents as cards in columns on a canvas. Drag the canvas or scroll to move around;
    Ctrl+scroll (Cmd on macOS) or a pinch zooms around the pointer, and the buttons in the
    corner (or `+`, `-`, `0`) zoom, reset to 100% and fit the whole map to the view. Waiting
    agents come first, then running ones, then finished ones, folded to a title until you
    unfold them. A card
    shows the agent's type, its task, its latest message, what it is waiting for, its tools
    and tokens, and has Stop and Open chat
  - every subagent opens as a normal chat with its own transcript; there you can approve its
    tool requests, answer its questions, or stop it
- **Working with messages**:
  - **Copy:** any message, from the hover actions (its Markdown source), and every fenced code
    block or command output, from the button in its corner. The web app and the phone app
    have the same buttons.
  - **Context menus:** right-click a message on the desktop to copy it, the selection or a link
    (or open the link), select all of it, quote it in your reply, or edit and resend it.
    Pictures copy as images or paths; tool calls copy their command, output or diff; the
    terminal, the Changes file list and the repo list have their own menus. On the phone,
    holding a message opens its menu (copy, select text, share, quote, its links), holding a
    picture shares or saves it, and holding a tool call, a queued message or a chat in the list
    offers what fits it.
  - **Edit & resend** (Claude Code): edit a message you sent. Mothr reverts the agent's file
    changes back to that point (Claude's file checkpoints), rewinds the conversation with a
    truncating resume, and sends the new text.
  - **Queue:** messages sent while the agent is busy wait in a visible queue and send
    themselves when the turn ends. Each queued item has "Send now" and remove. The web app and
    the phone app show the same queue, with Steer and Send now beside Send while the agent works.
  - **Keys:** Enter steers a running turn, Alt+Enter stops the
    turn and sends now, Ctrl+Shift+Enter queues, Shift+Enter inserts a newline.
  - **Drafts:** text typed in a new-chat box shows up under *Drafts* in the sidebar, so you can
    start another chat without losing it. Drafts are saved as you type (in `drafts/` in the
    data folder) and survive quitting and restarts until you send or delete them; a deleted
    draft can be brought back from its toast for five seconds. The phone app lists and edits
    the same drafts.
  - **Prompt editor:** once you start typing a new chat, *Editor* (Ctrl+Shift+E) opens the
    prompt full screen as Markdown, with a live preview beside it (Split) or instead of it.
    Ctrl+Enter sends, Esc goes back to the box. The composer of any chat has it too, with the
    same text and attachments: while the agent works, Ctrl+Enter steers (or queues, where the
    agent can't steer), Ctrl+Shift+Enter queues and Alt+Enter sends now. The phone app and
    the web app have the same full-screen editor.
  - **Steer:** Claude Code takes the message into the running turn and reads it at its next
    step. ACP agents (Copilot, Codex, OpenCode, Hermes) have no mid-turn input, so Mothr waits
    until no tool call is running, pauses the turn and sends the message in the same breath: the
    chat shows no stop, and the agent is told to carry on with what it was doing.
  - **Send now:** stops the current turn and sends immediately.
- **Slash commands.** Type `/` to list the agent's own commands, with descriptions and argument
  hints: Claude Code's commands and skills, and ACP agents' `available_commands`, plus every
  skill in Mothr's library (tagged *skill*). The menu of a new chat has the agent's own commands
  too: Mothr remembers them (`<data>/commands.json`), learning them from the chats you run and
  from a brief start of each agent at launch (like its model list).
- **Skills for every agent.** Mothr keeps one skill library (folders with a `SKILL.md`, in
  `<data>/skills`) and gives it to every agent, including ones without skill support of their
  own:
  - `/name` in any chat runs a skill: Mothr sends its instructions with what you typed after
    the name (`$ARGUMENTS` is filled in). An agent's own command of the same name wins.
  - With *Let agents pick a skill on their own* on (the default), new chats list the enabled
    skills in their instructions, so the agent reads one when a request fits it.
  - The **Skills** page lists what's installed (turn skills off, update them from their source,
    remove them) and adds more from a GitHub repo (`owner/repo`, `owner/repo@skill`, or a
    link to a folder), any git URL, a link to a `SKILL.md`, or a folder.
  - **Discover** searches the open skills index ([skills.sh](https://skills.sh)), browses
    popular collections (Anthropic, Vercel, Superpowers, OpenAI, Hugging Face, Microsoft,
    Awesome Copilot, Awesome Claude Skills), and lists skills your other agents keep on this
    computer (`~/.claude/skills`, `~/.agents/skills`, `~/.codex/skills`, `~/.copilot/skills`,
    OpenCode's) so you can share them with the rest. GitHub's API is used anonymously unless
    `GITHUB_TOKEN`/`GH_TOKEN` is set or the GitHub CLI is signed in.
- **Chats across several repos.** A chat runs in one primary repo and can work in more:
  add them under the new-chat box (any of them can be made primary there) or later from the
  `+N repos` button in the chat's header. Claude Code gets them as `--add-dir` folders (a
  running chat restarts on the same conversation to pick up a change); other agents are told
  about them with the next message.
- **A git worktree per chat.** Two agents on one repo edit the same files. In a git repo, the
  chip beside the permission mode in the new-chat box picks *This checkout* or *New worktree*
  (and which branch it starts from, the repo's current one by default). A worktree chat gets a
  new branch `mothr/<words of the first message>` (a number is added when that's taken) and its
  own folder under Mothr's data folder (`<data>/worktrees/<repo>-<hash>/<name>`), so the repo
  stays clean. It is made in the background ("Creating worktree…"), then every agent starts in
  it: the chat's terminal, Changes panel and git graph work there too. Ignored files the repo
  needs (`.env` …) are copied over when listed in a `.worktreeinclude` file at the repo root, one
  gitignore-style pattern per line (ignored folders that aren't listed aren't searched). The
  branch shows quietly in the sidebar row and the chat header; the chat's menu can open or copy
  the worktree's path and remove it. Deleting a chat asks whether its worktree goes too, warns
  about uncommitted files and commits that exist nowhere else, and keeps the branch unless you
  tick *Also delete the branch*; nothing is removed without that yes. Worktrees whose folder
  vanished are pruned at startup. Settings → Repos → *Worktree for each chat* makes it the default for
  the desktop's new-chat box (the box remembers your last pick); the web app and the phone
  remember the choice per repo. Branches keep the name they were made with when a chat is
  retitled.
- **From a chat to a merged pull request.** A chat in a git repo has a pull request button in
  its header (and a chip, `#12 open` with a dot for its checks, once it has one). Its panel walks
  the steps: *Commit…* (lists the files changed in the chat's checkout with a checkbox each, all
  ticked, and commits only the ticked ones; *Write message* has a small Claude model draft it
  from the diff, so it needs Claude Code installed), *Start a branch…*
  when the chat is on the repo's main branch, *Push* (`git push -u origin <branch>`) and *Create
  pull request…* (title and description drafted from the commits and diff, or from
  `.github/pull_request_template.md`; the base branch defaults to where a worktree chat started
  or the repo's main branch; a draft switch). The chat keeps its pull request. While a chat with an
  open one is running or on screen, Mothr reads its checks, review decision and review comments
  through `gh` every 20 to 60 seconds. *Fix failing checks* sends the agent the failing checks and the
  end of their logs, and *Send to the agent* sends the ticked review comments (file, line, text),
  each as a normal message from you (queued while the agent works); nothing is ever sent on its
  own. *Merge…* offers squash, merge commit or rebase, only what the repo allows, and asks first;
  after a merge the panel offers to remove the worktree, or to switch the checkout back to the
  base branch. Everything needs `gh` signed in (the panel shows the sign-in help otherwise);
  the web app and the phone have the same panel (the phone lists the files with checkboxes
  too; the web app's commit form commits everything).
- **Resume any agent's chats.** "Resume a chat" under the new-chat box (`Ctrl+Shift+R`)
  lists the conversations every installed agent keeps on its own, newest first, with search
  and an agent filter. They include ones started in the agent's CLI, another app, or a Mothr
  chat since deleted. Pick one and it opens as a Mothr chat with its history, and the agent
  picks the conversation up:
  - Claude Code's are read from `~/.claude/projects`, history included.
  - ACP agents (Copilot, Hermes, OpenCode, codex-acp) are asked with `session/list` and replay
    their history on `session/load`.
  - Codex rollouts in `~/.codex/sessions` are read directly when the adapter can't list them.

  A conversation that's already a Mothr chat just opens that chat.
- **A terminal beside every chat.** `` Ctrl+` `` (or `Ctrl+~`), or the terminal button in a chat's
  header or under the new-chat box, opens your own shell in the chat's primary repo. It starts
  your account's login shell, so your profile, rc files and prompt load. It works for a chat
  you haven't started yet too, and carries over to the chat once you send:
  - dock it top, right, bottom or left (the menu in its header, or Settings), and drag the
    divider to size it; a side dock moves below the chat while the window is too narrow
  - keys go to the shell (`Ctrl+P`, `Ctrl+R` and friends included); copy and paste with
    `Ctrl+Shift+C` / `Ctrl+Shift+V`, select with the mouse, scroll back with the wheel or
    `Shift+PageUp`
  - hiding it keeps the shell running; the hub owns it, so the web app and the phone show
    and type into the same shell
- **General chats.** These aren't tied to any repo. They're for questions and quick tasks
  anywhere on the system, such as editing a config file. They run from your home directory.
  Start one with the globe button, the "General" chip, the first row of the repo finder, or
  `Ctrl+Shift+G`.
- **Branch check before a chat.** Starting a chat in a repo that is on a branch other than one
  of your *base branches* asks first: switch to a base branch (or another one) and pull, start
  there, or start where it is. Set the base branches in Settings → Repos → Base branches (comma
  separated, in order of preference; `main, master, dev, develop` until you change them; leave
  it empty to never ask). A repo with none of them is left alone. If git won't switch (changes
  in the way) the reason is shown and nothing is touched. Settings → Repos → "Check the branch before a
  chat" turns it off. It looks at the primary repo of chats started from the desktop.
- **Git graph.** A repo's history as lanes and commits, laid out like VS Code's Git Graph: the
  same lanes and colors, the same menus in the same order, the same double-clicks. A chat's
  header has a git graph button (repos only) that opens it beside the chat, with a button to
  take the whole area; the Repos page has one too. Drag its edge to resize it: Mothr keeps the
  width for every panel beside a chat (changes and artifacts too), and a double-click resets it.
  - *Labels.* A local branch and its copies on the remotes at the same commit are one label
    (`main | origin`); each part has its own menu. A branch that isn't level with its remote
    shows how many commits it is behind and ahead. Tags and stashes have labels too, and the
    checked-out commit a ring, with the uncommitted changes on top.
  - *Details.* Click a commit to open its message, people and changed files right below its row
    (drag the lower edge to resize), and a file for its diff. Ctrl- or Shift-click another
    commit, or the uncommitted changes, to compare the two. Rest the pointer on a dot to see
    which branches, tags and stashes have that commit.
  - *Checking out.* Double-click a branch. One that is behind its remote branch (as of the last
    fetch) asks whether to check out and pull, or only check out; a remote branch asks for the
    local name, or what to do with the local branch there is.
  - *Menus.* Right-click a commit, branch, remote branch, tag, stash, the uncommitted changes or
    the column headers. Whatever changes something asks first where Git Graph does, with the same
    options (no fast-forward, squash, force with lease, interactive rebase in the chat's
    terminal, …). When git refuses, its own words are shown, with the way on where there is one:
    stash, do it and put the changes back; pull, then push; delete anyway. A merge, rebase,
    cherry pick or revert that stopped on conflicts shows a bar with Continue and Abort.
  - *Finding and filtering.* `Ctrl+F` finds by subject, author, hash, date or label (case and
    regular expressions as options); the Branches dropdown shows some branches or just one; the
    ⋯ menu has tags, stashes, commits only in the reflog, first parents only, the remotes and
    **Clean up**, which offers to delete merged branches and those whose remote branch is gone,
    the ones with commits of their own left unticked.
  - *Keys.* With a commit open, `Up`/`Down` step through the rows and `Ctrl+Up`/`Ctrl+Down`
    follow the branch; `Ctrl+H` goes to what is checked out, `Ctrl+S` to the next stash,
    `Ctrl+R` reloads, `Esc` closes.

  **Drag a commit into a chat's message box** (or the new-chat box) to reference it: it shows as
  a commit card (hash, subject, repo, date) you can remove, and is sent as a short "Commits
  referenced" list with full hashes the agent can `git show`; the sent message shows the cards
  again. **Fetch** runs `git fetch --all --prune`; the graph fetches when it opens, and fetches
  are held to one per 30 s per repo. It reloads by itself when the repo changes (commits,
  checkouts, fetches, edits). Desktop only.
- **Chats side by side.** Drag a chat from the sidebar onto the main area (or right-click →
  Open beside, or `Ctrl+\` and pick one) to open it in a pane next to the one you're in, as
  many as you like (the area scrolls sideways when they get narrow). Drag the edge between two
  panes to resize them; double-click it to make them all the same width. Each pane is a full chat
  with its own composer; its X closes it, the chat stays in the sidebar. A chat's menu (or
  `Ctrl+Alt+O`) moves it to a window of its own that shows only the chat. Panes aren't
  remembered across restarts, and the web app and phone don't have them.
- **GitHub Actions.** Through the `gh` CLI (nothing else to install or configure), a repo's
  header (in a chat and on the Repos page) gets a workflow button: the newest runs, which
  are running, and a link to each. When a run passes or fails, the chats running in that
  repo get a note and a toast says so. If `gh` isn't installed, signed in or allowed to
  read runs, the button walks you through it: Mothr shows the one-time code of
  `gh auth login --web` / `gh auth refresh` and opens GitHub. Settings → Repos → GitHub Actions
  turns it off.
- **Make it yours.** Pick an accent (eight presets or any hex color) and a surface tone
  (Graphite, Slate, Warm, or pure Black), and put the sidebar on either side. The phone app has
  its own theme, accent and tone.
- **No title bar.** The sidebar is the window's frame: its header finds repos and goes
  back/forward, a live row counts chats working or waiting on you, a new Mothr version shows up
  above the footer, and the footer holds your limits, Mothr Remote, light/dark and Settings. Collapsed (Ctrl+B) it's a rail of the same
  controls.
- **Saved preferences**:
  - the permission mode new chats start in, per agent (Settings → New chats); optionally,
    remember the last mode you chose for each agent and start there (modes that approve
    everything aren't remembered). The web app and phone start in the same mode.
  - optionally, remember the last agent and model you used and start new chats with them
    (Settings → New chats)
- **Workspaces.** Groups of chats you switch between, like a browser's spaces. Each keeps its
  own chat list and remembers the chat it had open. Up to ten, shown as dots at the foot of the
  sidebar (the open one is a pill, one waiting on you turns amber):
  - switch with `Ctrl+Alt+←/→` (`⌘⌥←/→` on macOS), jump with `Ctrl+1` … `Ctrl+0`, or click a dot
  - the **Workspaces** page (`Ctrl+Shift+W`) shows every workspace and its chats; make, rename,
    give an icon, reorder and delete them there (a deleted workspace's chats move to the first)
  - right-click a chat to move it to another workspace; new chats start in the open one
- **Several Claude accounts.** Use a work and a personal subscription side by side. Add the second
  in Settings → Agents → Claude Code:
  - each account has its own login, limits, models and claude.ai connectors. Everything else
    (`CLAUDE.md`, settings, skills, plugins, MCP servers, past chats, memory) is the one set you
    have in `~/.claude`
  - pick the account per workspace (its card on the Workspaces page), or for one chat in the
    new-chat box; the web app and phone can pick it too
  - a running chat goes on with the other account when you switch it in its menu (Account), for
    example when one hits its limit. Mothr never switches by itself
  - to sign in where your browser holds the other account, copy the link into a private window
    or another profile and enter the code it shows
- **Smart grouping.** Chats are grouped as Pinned → Needs you → Working → your own groups → by
  recency. You can also group by repo, agent or date. Unread dots, and toasts when a
  background chat needs you.
- **Fast fuzzy repo finder** (`Ctrl+P`). Uses `nucleo` over a parallel scan of your repo
  roots plus Claude/Codex history, with highlighted matches, git branch and stack tags. Repos
  can be pinned and recents are tracked.
- **Limits and usage**:
  - Claude 5-hour, weekly and per-model weekly windows (OAuth usage API, asked at most every
    five minutes and less often while it refuses, plus live `rate_limit_event`s)
  - Codex 5h and weekly (from rollout logs)
  - Copilot AI credits (AIC), also per chat
  - Hermes, via `hermes usage --json`
  - context-window usage and cost per chat
  - each Claude account's limits apart, when you have several
  - warnings at a threshold you configure
  - all of it lives behind one button at the foot of the sidebar: a progress ring per agent
    account (with the agent's logo, turning amber/red near a limit). Hover it for a card with
    every account's windows and reset times; click to pin the card open.
- **Claude Remote Control.** A per-chat toggle that hands the session to claude.ai / the Claude
  app.
- **Chats keep running when you close Mothr.** The chats, their agents, the terminals and the
  Remote server live in a small background process (`mothr-hubd`) that the app starts and
  connects to. Quit or close the window and the chats carry on (a notification says how many);
  open Mothr again and it picks them up live, with the whole transcript. A **paired phone keeps
  working while the desktop is closed**. The hub exits by itself a few minutes after the last
  chat is done, when no app is connected and Remote is off. Settings → Background hub has
  "Keep chats running after Mothr closes" (turn it off and quitting stops everything, as closing
  an app does), the hub's start time and work, **Stop background chats** and **Restart hub**. Its
  log is `hub.log` in the data folder. One hub runs per `MOTHR_HOME`. On Linux with a systemd user
  manager the hub runs as its own user unit (`mothr-hubd-<id>`), so closing the app, or stopping
  the scope your launcher put it in, leaves it alone.
- **Run chats on another computer.** The window stays here; the agents run on a dev box, a
  server or a VM. Open the computer switcher in the sidebar's footer, choose **Add computer…**
  and pick one of two ways:
  - **Over SSH.** A host from `~/.ssh/config` or `user@host`. Mothr runs your system `ssh` (your
    keys and agent, never a password prompt), puts `mothr-hubd` there if it isn't (this desktop's
    own copy for the same kind of system, otherwise the release's hub-only download, checked
    against `SHA256SUMS`), starts it, forwards its loopback port and reconnects when the link
    drops. Linux (x86-64) and macOS (Apple silicon) computers.
  - **A pairing link,** the one `mothr-hubd pair` prints on the other computer (or Settings →
    Remote of another Mothr app), for Tailscale, your network or a Dev Tunnel.

  Each computer has its own sidebar, new-chat box, repos, skills, usage, terminals and settings;
  the switcher shows who is online, what went wrong, and how many chats need you on the others,
  and toasts from every computer arrive wherever you are. Chats of another computer come as
  outlines and their transcripts page in as you open and scroll them, so a big hub doesn't ship
  everything at connect. The git graph, the Changes panel, pictures and attachments work on the
  other computer's repos and files through the hub. "Open folder" and the like are disabled for
  another computer, whose folders aren't on this disk. Saved computers live in the desktop's
  settings (no secret there); a pairing link's token is kept in `computer-tokens.json` in the
  data folder (mode 0600, the app has no keyring).
- **See and control your other computers' screens.** The **Remote** page in the sidebar lists
  this computer, your other computers and the ones nearby. Turn on **Share this screen** on a
  computer, and **View screen** on another opens its screen in a window, with its mouse and
  keyboard. Mothr streams it itself, with nothing else to install, on Windows, Linux and macOS,
  and every computer can both share and view:
  - **Low latency.** The screen goes out as H.264 tuned for screen content (no B-frames, a full
    frame only when the stream starts or one was lost) over QUIC. Nothing queues: when the link
    or the encoder can't keep up, pictures are dropped before encoding, never delayed. How many
    may be on their way follows the link's own round trip, so a faraway computer still gets the
    full frame rate. 60 fps by default (30 to 120 in Settings → Screen sharing).
  - **The keyboard goes where you're looking.** While you control the other computer, its window
    takes every key, shortcuts like Super+T and Alt+Tab included. **Esc five times in a row**
    gives the keyboard back to this computer, and a click on the picture takes it again. A panel
    at the top of the picture (rest the pointer at the top edge) says who has the keyboard and
    has buttons for that, full screen and closing. The system's own shortcuts can be taken on
    Windows, X11 and the Wayland compositors that allow it (Hyprland, sway, KDE; GNOME asks first); on macOS
    they stay with this computer.
  - **On the GPU.** Both ends encode and decode on the graphics card: NVENC and NVDEC on NVIDIA
    (Linux and Windows), VA-API on AMD and Intel (Linux), AMF on AMD and Media Foundation on
    Intel (Windows), VideoToolbox on macOS. The viewer draws with the GPU too (Vulkan, Direct3D 12
    or Metal through wgpu), converting the picture's colors in a shader. Software encoding
    (OpenH264) and decoding is only the fallback, for a computer without a usable GPU encoder or
    a release without `mothr-media` (below). An AMD Radeon 780M encodes a 4K frame in about
    10 ms at 1 to 1.3 Mbit/s while typing (software: 22 ms), 1080p in 4 to 5 ms.
  - **Sharp and light.** Text keeps a quality floor. The bitrate follows the link (down when
    pictures pile up, back up when they flow, at most what Settings → Screen sharing allows), and
    a screen that goes still is sharpened for a moment and then sends nothing. A computer too slow to encode its full screen at
    the frame rate streams it a little smaller until it can.
  - **Captured the way each system allows:** desktop duplication on Windows, ScreenCaptureKit
    on macOS (it asks once for Screen Recording and Accessibility), the X server on X11,
    `wlr-screencopy` on Hyprland, sway and other wlroots compositors, and the desktop portal over
    PipeWire on GNOME and KDE (it asks once, then remembers).
  - **Trusted through Mothr.** The viewer asks the other computer's hub for a stream over
    Mothr's own authenticated link and gets a one-time token and the stream's certificate
    fingerprint back. Nobody pairs or types a PIN.
  - **A virtual display for each stream,** at the viewer's size and frame rate, where the
    compositor can make one: a headless output on Hyprland and sway, made and removed around
    each stream. Elsewhere, or with it off, the real screen is streamed.
  - The stream runs in the Mothr app's binary (`mothr --screen-serve`, started by the hub), so a
    hub installed on its own (`install.sh --hub`) needs no display libraries and doesn't share.
  - The GPU video comes from `mothr-media` (`libmothr-media.so`, `mothr-media.dll`,
    `libmothr-media.dylib`), which every release ships next to `mothr`: a small FFmpeg (LGPL, only
    H.264 and the GPUs' own encoders and decoders) behind a C interface of its own, loaded when a
    stream starts. `crates/mothr-screen/native/build.sh <linux-x64|windows-x64|macos-arm64> <dir>`
    builds it (FFmpeg 9.1 and the NVIDIA and AMD headers, downloaded and checked; it needs a C
    compiler, nasm, and libva's headers on Linux or mingw-w64 for Windows). On Linux it needs
    libva at run time, which nearly every desktop has; NVENC needs NVIDIA's driver 520 or newer.
  - **Finding computers without a link.** Hubs with Remote on announce themselves on the network
    (mDNS) and answer on the tailnet. Under **Nearby**, **Connect** joins one: a computer on your
    tailnet signed in to the same Tailscale account is let in at once (Settings → Remote → Let my
    devices on Tailscale in); any other asks, and the computer being joined shows who and from
    where, to Allow or Deny. Joining gives the same access a pairing link does.
- **Mothr Remote.** Controls the whole app from a phone or another computer. It's a
  token-protected web app (installable as a PWA) with live streaming, approvals, answers,
  new chats and each chat's terminal (your shell on the computer, in the chat's repo). It can
  be reached on the LAN, directly over your **Tailscale** tailnet (no extra setup beyond being
  signed in), or through **Dev Tunnels**. The app shows a QR code for pairing.
- **Mothr mobile** (`apps/mobile`). A native remote built on the same Rust session model,
  released for Android (the iOS app builds from source on a Mac). It stays connected in the
  background, so your phone hears right away when an agent needs you.
- **Notifications** on the desktop, the phone and in the browser. Each device has its own choice
  (Settings → Notifications):
  - On from the start: a chat asks a question or needs permission. Allow, Deny and short answers
    are buttons on the notification, and it goes away once the request is answered anywhere.
  - **Quiet while you are at the desktop app:** phones and browsers say nothing while you use
    Mothr on your computer. Once you lock it, stay in another app or touch nothing for 2 minutes
    (your choice), they tell you what still waits.
  - **In the sidebar,** a chat with something new has a bell with a count; click it for its failed
    runs and pull request news, each with a button to its page on GitHub. The bell at the top
    lists everything. Read on one device is read on all.
  - Off until you turn them on: a chat finished or stopped with an error, a workflow run failed or
    passed, a chat's pull request was reviewed, commented on, merged or closed, your own GitHub
    notifications, and a limit that is nearly used up or started over.
  - **Ring like a call** (Android), through the phone's own call system: a request lights up the
    lock screen and rings until you answer, decline, or 45 seconds pass. On for questions and permissions; each kind of
    notification can be set to Off, Notify or Ring, and ringing can wait a while first or sound
    even when the phone is on silent.
  - The browser gets its notifications through its maker's push service, end-to-end encrypted,
    with the page closed too. Browsers allow that only over https (such as Dev Tunnels)
    or on `localhost`. On an iPhone or iPad, add Mothr to the home screen first.
  - The desktop app notifies while it is running and you are in another app.
- **Review agent changes.** Every file edit shows as a real line diff with syntax highlighting.
  The **Changes** panel (the diff button in a chat's header) lists the chat's changes in unified
  or split view:
  - A chat in its own **worktree** shows every file git says differs from where its branch
    started: edits made by scripts, formatters, code generators and shell commands, not only
    the agent's edit tool; committed work on the branch; staged and unstaged edits; and new
    files (ignored files stay out). Renames, deletions and mode changes are shown; binary files
    say "binary" and aren't dumped; very large files are cut or left out. Each file says
    whether the agent's edit tool touched it ("Agent edit") or something else did ("Other").
    It re-reads the checkout when a turn or a tool call ends and when files in the worktree
    change.
  - A chat on the **main checkout** shows the agent's edits, with a switch to **All changes**
    (the checkout against its last commit, untracked files included), which may hold your own
    work too.
  - Edits still waiting for your decision stay at the top with Accept and Reject; they aren't
    on disk yet. The web app and the phone have a read-only Changes view (file, `+N −M`,
    tap for the patch) fed by the same git data, fetched on demand.
  - When the permission mode asks before editing (Claude Code's **Manual**), the edit appears as a review card:
    nothing is written until you **Accept** it, and **Reject** tells the agent no.
    **Accept all edits** switches Claude Code to Accept edits for the rest of the chat.
  - In modes that write without asking (such as Claude Code's **Accept edits**, **Auto** and
    **Bypass Permissions**), changes are shown as already applied.
- **Design.** A page of its own in the sidebar, holding every design your agents have made. A
  design is made in one of two ways:
  - **Claude Design** (Claude Code's default, from its `/design` command): Claude publishes the
    design as an artifact on claude.ai. Mothr captures the claude.ai links from the chat, lists
    them in the design's pane and shows them in its web window beside the chat, so you ask for
    changes while you look. Sign in to Claude once in that window; it keeps you signed in. A Claude
    Code without `/design` falls back to Mothr design files, with a notice. Claude pages that
    show up in any Claude chat are cards that open the same way.
  - **Mothr design files** (every other agent, and Claude if you choose it in Settings → New chats →
    Design with Claude, or with the chip in the Design prompt box): the agent writes a design
    system and mockup screens as JSON in `mothr-design/`, and Mothr renders them natively and
    live. **Live** (next to Canvas) runs a Storybook generated from those files, which updates as
    the agent saves, in the web window, plus a one-page live preview that needs no Node. The first
    run installs Storybook once (about a minute, needs npm or Bun and a network). A repo that
    already has a `.storybook/` also offers **Project Storybook**. The JSON stays the source of
    truth so tokens, components and screens can't drift apart; the Storybook, HTML export and
    canvas are all rendered from it.

  Open a Mothr-files design to browse it like a storybook:
  - an overview, then color, type, spacing, radius and shadow tokens
  - each component with its variants, preview backgrounds and JSON source
  - device screens that fit the window, with zoom
  - the agent's chat alongside, with hot reload on every edit
  - **Export** (top right):
    - **HTML:** one self-contained file with every screen, the design system page and
      navigation between them. Fonts and icons are embedded, so it opens offline and can be sent
      as is.
    - **Storybook:** a Storybook 10 project with a story per component variant, per screen and
      for the tokens. If Bun or Node is installed, Mothr also builds it to `storybook-static/`, a
      static site you can host anywhere.

    Both use the same renderer, ported from the canvas, so exports match what you see in the app.
- **Command palette** (Ctrl+Shift+P or F1). Everything Mothr can do, by name, with the
  shortcuts and matching of VS Code's: run any command, change any setting (themes and colors
  preview as you move through them), go to a page, or act on the chat, git graph, repo or design
  on screen. What you used last comes first. What you type first says what is searched:

  | Type | To |
  | ---- | -- |
  | `>`  | run a command |
  | nothing | go to a chat, on any connected computer (Ctrl+Enter opens it beside this one) |
  | `@`  | find a setting and change it |
  | `#`  | open a repo (Ctrl+Enter starts a chat in it) |
  | `?`  | see this list |
- **Repos.** A page in the sidebar (Ctrl+Shift+O) listing every indexed repo, pinned and
  recent first, with fuzzy search over names and paths. Open one to read it without leaving
  Mothr:
  - folders with their README rendered underneath; `.gitignore`d files and `.git` stay hidden
  - Markdown rendered for reading, with Preview / Source, links that open other files of the
    repo, and relative images
  - code with highlighting and line numbers, images shown as pictures
  - **Full screen** (F11): the app sidebar steps aside for a tree of the whole repo, a fuzzy
    **Go to file** (Ctrl+P), and an "On this page" outline for Markdown
  - pin the repo or start a chat in it from its header

  The phone app has the same page: the folder button on the chat list. Only folders Mothr knows
  as repos can be browsed remotely, and paths can't leave the repo.

## Shortcuts

| Shortcut (Cmd on macOS) | Action                  |
| ----------------------- | ----------------------- |
| `Ctrl+Shift+P` / `F1`   | Command palette         |
| `Ctrl+N`                | New chat                |
| `Ctrl+Shift+N`          | New design              |
| `Ctrl+Shift+G`          | New general chat        |
| `Ctrl+Shift+R`          | Resume an agent's chat  |
| `` Ctrl+` `` / `Ctrl+~` | Show/hide the terminal  |
| `Ctrl+P` / `Ctrl+K`     | Find repo               |
| `Ctrl+Shift+O`          | Repos                   |
| `Ctrl+B`                | Toggle sidebar          |
| `Ctrl+L`                | Focus composer          |
| `Ctrl+Shift+E`          | Full-screen prompt editor (new chat or chat composer) |
| `Ctrl+,`                | Settings                |
| `Ctrl+\`                | Open a chat beside this one (chat switcher) |
| `Ctrl+]` / `Ctrl+[`     | Next / previous pane (`⌘⌥]` / `⌘⌥[` on macOS) |
| `Ctrl+Alt+W`            | Close the focused pane  |
| `Ctrl+Alt+O`            | Move the focused chat to its own window |
| `Enter` / `Shift+Enter` | Send / newline          |

## Repository layout

A monorepo managed with [Turborepo](https://turborepo.com) (bun workspaces) on top of a Cargo
workspace:

```
apps/
  desktop          mothr-app: the GPUI desktop app (binary: `mothr`)
  mobile           the phone app's shell (Android, iOS); its screens are crates/mothr-pocket
  web              the same screens in a browser (WebAssembly), embedded in the hub
crates/
  mothr-core       domain model: agents, sessions, transcript entries, events + reducer,
                   usage model, settings, the HubApi trait
  mothr-agents     detection + drivers: Claude stream-json control protocol, ACP JSON-RPC
  mothr-hub        orchestrator: sessions, persistence, usage polling, discovery; implements HubApi
  mothr-projects   project discovery, fuzzy search, pins/recents
  mothr-usage      account limits for Claude / Codex / Copilot / Hermes
  mothr-git        the git graph: history and its lanes, commit details, git actions, a repo watcher
  mothr-github     GitHub through the gh CLI: sign-in state, auth helpers, workflow runs
  mothr-design     Design-mode document model, loader, file watcher, exporters, agent instructions
  mothr-skills     skill library: installs from GitHub, git, links and folders; skills.sh search
  mothr-terminal   terminals beside chats: the user's shell on a pty (alacritty_terminal), shared
                   by the desktop view and remote clients
  mothr-ui         the GPUI components the desktop, phone and web apps share
  mothr-pocket     the phone's and the browser's screens, on mothr-ui and mothr-client
  mothr-remote     axum server + the embedded web app, tunnels, QR; the hub's own endpoint for
                   the desktop app; the separate server behind public links to files
  mothr-hubd       the background hub: `mothr-hubd` runs the hub and the remote server in a
                   process of its own (no GPU or display libraries needed)
  mothr-client     remote-API client of the phone and web apps; `local` is the
                   desktop app's link to the background hub
  mothr-update     updates: newest GitHub release, checksum-verified downloads, install layouts
  mothr-artifacts  what agents make: slide format, Markdown to PDF / Word / PowerPoint / HTML
  mothr-screen     screen sharing: capture, H.264 over QUIC, input, the viewer window, virtual displays
  mothr-webview    `mothr-webview`: one page in a window of its own (wry; `--features window`)
mothr-design/      Mothr's own design system, written in its Design format
install.sh         the Linux and macOS installer (see Install)
scripts/           release helpers (set-version.sh)
```

- **One state model everywhere.** Every view of a session (hub, desktop, phone through
  and browser through `mothr-client`) applies the same `SessionEvent`s through the same reducer
  (`SessionState::apply`). What the apps show in common is one set of GPUI
  views (`mothr-ui`).
- **Transports**:
  - Claude Code uses `claude -p --input-format stream-json --permission-prompt-tool stdio`. That
    gives permission prompts, rate-limit events, permission-mode and model switching, and Remote
    Control.
  - Copilot (`copilot --acp`), OpenCode (`opencode acp`), Hermes (`hermes acp`) and Codex (the
    `codex-acp` adapter) use the Agent Client Protocol.
- **Data locations.** Transcripts go to `~/.local/share/mothr/sessions/*.json` (or the
  platform equivalent) and settings to `~/.config/mothr/settings.toml`. Set `MOTHR_HOME`
  to relocate both. Mothr was called Shepherd before; on first launch it moves the old
  `shepherd` config and data folders over, and Design mode still reads a repo's old
  `shepherd-design/` folder.

## Building from source

```sh
bun install                    # once: installs Turborepo
bun run dev                    # launches the desktop app (cargo run -p mothr-app)
bun run build                  # builds every app (turbo run build)
bun run test                   # all tests: Rust workspace + mobile
bun run lint                   # clippy -D warnings + mobile lint
```

Plain Cargo works too: `cargo run --release` builds and launches `mothr`, and
`cargo test --workspace` runs the Rust tests. The app starts the background hub from the program
next to it, `mothr-hubd`: a debug `cargo run` builds that too before it connects (set
`MOTHR_HUB_NO_BUILD=1` to skip, or `MOTHR_HUBD=<path>` to use another), and a release build
needs `cargo build --release -p mothr-app -p mothr-hubd`. The mobile app's own build steps are in
[apps/mobile/README.md](apps/mobile/README.md).

The web app a hub serves is built apart and embedded in `mothr-hubd`; without it the page only
says so:

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --locked --version 0.2.130   # the version in Cargo.lock
bun apps/web/build.ts                                       # wasm-opt (binaryen) makes it smaller
cargo build -p mothr-hubd
```

Linux needs Rust (stable) and GPUI's system libraries. On Ubuntu/Debian:

```sh
sudo apt install clang pkg-config libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev \
  libx11-xcb-dev libxcb1-dev libfontconfig-dev libfreetype-dev libvulkan-dev \
  libgtk-3-dev libwebkit2gtk-4.1-dev libpipewire-0.3-dev libgbm-dev libdrm-dev
```

`libgtk-3-dev` and `libwebkit2gtk-4.1-dev` are for `mothr-webview`, the helper that shows a page in a window of its own
(WebKitGTK on Linux, WebView2 on Windows, WKWebView on macOS). It is built apart from the app:
`cargo build --release -p mothr-webview --features window`, and Mothr looks for it next to its
own executable (or at `MOTHR_WEBVIEW`). Every release ships it that way; without it Mothr opens
pages in the system browser, so skip it if you don't need the window.

Screen sharing encodes and decodes on the GPU through `mothr-media`, also built apart:
`crates/mothr-screen/native/build.sh linux-x64 target/mothr-media/out` (needs `nasm` and
`libva-dev`; about 20 s). A dev build finds it there; without it streams use the CPU.

Windows builds natively with the stable MSVC toolchain (Visual Studio Build Tools with the
Windows SDK, whose `fxc.exe` compiles GPUI's shaders in release builds):
`cargo build --release -p mothr-app`. `.cargo/config.toml` links the C runtime statically.
The helper needs the WebView2 runtime when it runs. From Linux, `cargo xwin build --target x86_64-pc-windows-msvc -p mothr-app`
([cargo-xwin](https://github.com/rust-cross/cargo-xwin)) cross-compiles a debug build, which is
enough to type-check and to try under Wine; release builds need a Windows host for the shaders.
The installer is built from `apps/desktop/windows/mothr.iss` with Inno Setup:
`apps/desktop/windows/build-installer.ps1 -Version <x.y.z> -Source <release folder>`.
The `release` agent skill has the Wine recipe and its gaps.

macOS builds with Xcode (its `metal` tool compiles GPUI's shaders) and stable Rust:
`cargo build --release -p mothr-app`. Releases are built for Apple silicon only; an Intel build
(`--target x86_64-apple-darwin`) still compiles from source. `apps/desktop/macos/bundle.sh <x.y.z> <arm64|x64> <binary>` wraps the binary
into `Mothr.app`, the release tarball and the disk image; set `WEBVIEW_BINARY=<mothr-webview binary>` to put the helper in the bundle too.

### Releases

Mothr uses git flow: `dev` holds unstable work, `main` only what was released. The
**Prepare release** workflow (`.github/workflows/prepare-release.yml`, run by hand) cuts
`release/<x.y.z>` from `dev`: `scripts/changes.sh` works out the version from the titles of the
pull requests merged since the last release ([Conventional
Commits](https://www.conventionalcommits.org/); squash or merge, each PR counts once),
`scripts/set-version.sh` sets it (the Cargo workspace, and through it the Android app), and it
opens a pull request into `main` whose description holds the release notes. Merging it runs
`.github/workflows/release.yml`, which tags it and publishes a GitHub release. Hotfixes take the
same route from `main` (`hotfix/<x.y.z>`). Every night, `.github/workflows/nightly.yml` builds
`dev` as a prerelease (`<next>-dev.<n>`) with the same files, for trying unreleased changes.
Releases attach the Linux x64 desktop
build (`mothr_<version>_linux_x64.tar.gz`), the Windows x64 build
(`mothr_<version>_windows_x64_setup.exe`, and the same app as a portable `.zip`), the macOS
build for Apple silicon (`mothr_<version>_macos_arm64.tar.gz` and `.dmg`) and the
R8-optimized Android APK
(`mothr_<version>_android_arm64-v8a.apk`) plus `SHA256SUMS`, which `install.sh` and both in-app
updaters (`crates/mothr-update`) check every download against, and `main` is merged back into
`dev` afterwards. Pull requests into `dev` must pass a lint-only CI (clippy, PR title, and the
template's ticked "both apps compile" checklist); release pull requests into `main` also build
every platform (`.github/workflows/build.yml`).
The workflows' headers list the secrets they need; the `release` skill has the details.

### Developer hooks

- `MOTHR_HOME=<dir>`: isolated config and data, and its own background hub. The hub outlives the
  app: stop it with Settings → Background hub → Restart hub, `kill $(sed -n 's/.*"pid": *\([0-9]*\).*/\1/p' <dir>/data/hub.json)`,
  or leave it to exit when idle. `MOTHR_HUB_IDLE_SECS=<n>` changes how long that takes,
  `MOTHR_HUB_LOG=stderr` runs `mothr-hubd` logging to the terminal.
- `MOTHR_DEV_AWAY=1`: notify as if you were always in another app.
- `MOTHR_DEV_COMPUTER=<name>`: put that saved computer on screen once it connects.
  `MOTHR_OPEN=computers|add-computer|chat|chatgraph` opens the switcher, the Add computer form,
  the newest chat, or the newest chat with its git graph.
- `MOTHR_OPEN=palette[:<text>]` opens the command palette with this in its box (`palette:@theme`).
- `MOTHR_OPEN=screens` opens the Remote page. `MOTHR_APP=<path>` makes the hub start screen
  streams with that `mothr` instead of the one next to it; `MOTHR_SCREEN_BIND=<addr:port>` is the
  address a stream listens on (default every address, any port). `MOTHR_MEDIA=<file>` loads that
  `mothr-media` (a dev build also finds `target/mothr-media/out/`, where
  `native/build.sh linux-x64 target/mothr-media/out` puts it); `MOTHR_SCREEN_SOFTWARE=1`
  encodes and decodes in software.
- Screen-sharing examples: `cargo run -p mothr-screen --example probe -- <host> <port>
  <fingerprint> <token> out.png "text to type"` is a viewer without a window (it saves the last
  picture and reports frames and Mbit/s); `cargo run --release -p mothr-screen --example
  encode_bench [picture.png]` times the GPU and software encoders at 1080p, 1440p and 4K, with
  their bitrate and PSNR (`CONVERSION=1`: the RGB-to-YUV conversion alone).
- `MOTHR_DEV_QUIT_MS=<n>`: quit the app after `n` ms, as Ctrl+Q does (to try what quitting leaves running).
- `MOTHR_DEV_NEWS=open`: start with the list of notifications open.
- `MOTHR_DEV_ACTIONS=open`: start the GitHub Actions popovers open (for screenshots).
- `MOTHR_DEV_GRAPH=select|cleanup|switch:<branch>`: the git graph selects a commit and its first
  file, shows what Clean up would offer, or switches branch as a double-click does, when it opens (`MOTHR_OPEN=graph`, or `project:<path>:@graph`).
- `MOTHR_OPEN=settings|remote|picker|resume|terminal|usage|latest|changes|designs|design|subagent|projects|workspaces|skills|agents[:<count>]|split|switcher|detach|graph|branchgate`:
  open a view at startup (`MOTHR_OPEN_DELAY_MS` delays it). `settings:<section>` opens one section (`appearance`, `updates`,
  `hub`, `agents`, `new-chats`, `chats`, `repos`, `remote`, `screen`). `resume:<agent id>:<session id>`
  resumes that past chat. `changes` opens the newest chat's Changes
  panel; `design` opens the newest design. `project:<path>[:<file>[:full]]` opens a repo, a
  file in it, and full screen. `image:<path>` opens the image viewer. `skills:discover[:<owner/repo>]`
  opens Discover on the Skills page, browsing a popular repo; `skills:search:<query>` searches.
- `MOTHR_DESIGN_PAGE=overview|color|type|space|elevation|component:<n>|screen:<n>`: the page a
  design opens on. `MOTHR_DESIGN_EXPORT=menu|html|storybook` opens the export menu or exports.
- `MOTHR_OPEN=files|files:share|files:shared`: the newest chat with its Files panel open, and the
  share dialog of its first file that isn't shared, or is.
- `MOTHR_OPEN=artifact:<document|slides|html|image>:<path>`: a chat whose agent made that file,
  with the Artifact panel open on it. `MOTHR_DEV_SLIDE=<n>` starts a deck on slide n.
  `MOTHR_WEBVIEW=<path>` names the `mothr-webview` helper (otherwise the one next to `mothr`).
- `cargo run -p mothr-artifacts --example export -- <document|slides|html> <file> <source|html|pdf|docx|pptx> <out>`:
  export a file without the app.
- `MOTHR_DEV_REVIEW=accept|reject`: answer the first waiting edits from the Changes panel.
  `MOTHR_DIFF_MODE=split` starts the panel in split view, `MOTHR_DEV_CHANGES=all` on "All
  changes" for a chat on the main checkout.
- `MOTHR_TRACE=<file>`: append every agent's raw protocol lines (Claude Code and ACP) to a file.
- `MOTHR_PREFILL=<text>`: type text into the open chat's composer at startup.
  `MOTHR_OPEN=editor` then opens it in the prompt editor (of the open chat, or the new chat) (`MOTHR_EDITOR_LAYOUT=split|preview`),
  and `MOTHR_OPEN=discard` deletes it, to show the undo toast.
- `MOTHR_DEV_PROMPT="<agent_id>|<mode>|<model>|<chat|design|worktree>|<prompt>"`: start a real chat in
  the current directory (`worktree`: in a worktree of it). `MOTHR_OPEN=newchat` opens the new-chat box on it.
- `MOTHR_EXPORT_DIR=<dir>`: Design exports skip the save dialogs and write into this folder.
- `cargo run -p mothr-app --example export_design -- <project> <out.html> [storybook-dir] [--build]`:
  export a repo's design without opening the app.
- `cargo run -p mothr-agents --example drive -- <agent_id> <cwd> "<prompt>" [model]`: headless
  driver smoke test. `DRIVE_RESUME=<agent session id>` resumes that conversation, showing its
  history; `DRIVE_ACCOUNT=<folder>` runs Claude Code on the account in that folder.
- `cargo run -p mothr-agents --example past -- <agent_id> [session id]`: list an agent's past
  chats as the resume picker sees them (with a Claude Code session id, print its history).
- `cargo run -p mothr-remote --example demo`: a fake hub for the web and phone apps.
- `cargo run -p mothr-pocket --example preview`: the phone app's screens in a desktop window
  (`MOTHR_PREVIEW_LINK=<pairing link>`, `MOTHR_PREVIEW_SIZE=412x892`, `MOTHR_PREVIEW_THEME=light`).
- `MOTHR_WEB_DIR=<dir>`: a hub serves the web app from there (`bun apps/web/build.ts --dev --out <dir>`).
- `cargo run -p mothr-skills --example skills -- search|browse|add|local [arg]`: the skill library
  from the shell (use a throwaway `MOTHR_HOME`).

## Known gaps

- Verification so far:
  - **Claude Code and Copilot** were verified end to end: streaming, tools, permissions,
    questions, usage.
  - **Hermes** connects, creates sessions, and lists its models and modes. A full turn wasn't
    verified because its configured model endpoint wasn't responding on the development machine.
  - **Codex and OpenCode** weren't installed there, so they're untested against real binaries.
- Windows: the app, its updater and the installer's install layout were tried under Wine on
  Linux, not on real Windows, and no agent has been run on Windows yet. The installer and the
  app aren't code-signed.
- Edit & resend needs Claude Code. The ACP agents can't rewind, and take steering messages
  only between tool calls (they pause the turn and answer it, rather than reading it mid-turn).
- Subagent tracking needs Claude Code. The ACP agents don't expose subagents in a form Mothr
  reads yet.
- The ACP driver doesn't offer client-side terminals (`terminal: false`). Agents run commands
  themselves.
- Design mode's Mothr-files engine renders a JSON DSL rather than HTML/React. Exports and the live
  Storybook are static mocks; export to framework code (React, SwiftUI…) is not implemented yet.
- The web window is a window of its own beside Mothr, not inside it (see `apps/desktop/src/webview.rs`
  for why). Mothr places it next to its own window on X11, Windows and macOS; on Wayland the
  compositor decides. Signing in to Claude with Google may be refused by the platform's web view;
  use the email link.
- Screen sharing has run end to end on X11 only (a nested X server: 60 fps, typing, the viewer
  window, encoded and decoded on an AMD GPU through VA-API). Windows, macOS, wlroots and the
  desktop portal compile but haven't streamed yet, nor has a stream between two machines; the
  NVIDIA, AMF, Media Foundation and VideoToolbox paths are built but untested. The captured
  picture is copied to the CPU and converted there (about 3.4 ms at 4K) before the GPU encodes
  it; colors are 4:2:0, so thin colored text is a little soft. No sound yet. The phone and the
  web app don't view screens.
- The web app needs a browser with WebGL 2. It brings its own fonts for Latin, Greek and Cyrillic
  and draws emoji, Chinese, Japanese and Korean with the browser's; Arabic, Hebrew, Thai and
  Indic scripts show as boxes there.
- The phone and web app open claude.ai pages in the browser (they need their own sign-in) and show
  a Mothr-files design as the desktop's one-page HTML export, not the live Storybook.

## License

Mothr is released under the [MIT License](LICENSE). Bundled third-party assets keep their own
licenses: the Geist and JetBrains Mono fonts (SIL OFL), the Nerd Fonts symbols (MIT), Lucide icons (ISC) and the agent logos from Lobe Icons
(MIT; the marks are their owners' trademarks); see the notices next to each. PDF exports embed
Geist (SIL OFL, `crates/mothr-ui/assets/fonts/OFL.txt`). The Rust crates the exports use
(`pulldown-cmark`, `zip`, `flate2`, `ttf-parser`) and the web view (`wry`, `tao`) are MIT or
Apache-2.0. `mothr-media` contains FFmpeg (LGPL 2.1 or later) and NVIDIA's and AMD's codec
headers (MIT); releases carry their licenses and notice (`licenses/NOTICE-media.md`), and the
library can be replaced with one built from a modified FFmpeg.
