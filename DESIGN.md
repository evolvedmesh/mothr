# Mothr design system

Mothr's design system lives in three places that stay in step:

| Where | What it's for |
| --- | --- |
| `crates/mothr-ui/src/tokens.rs` | The source of truth in code: palettes, type scale, radii, spacing, elevation, motion. |
| `crates/mothr-ui/src/theme.rs` | Maps the tokens onto every gpui-kit component color and registers the fonts. |
| `mothr-design/` | The same system written in Mothr's own design format. Pin or open this repo in Mothr and it appears on the **Design** page. |

## Principles

1. **Quiet chrome, loud content.**
   - Surfaces differ by only a few percent in brightness. Borders are hairlines.
   - The conversation, code and agent output carry the visual weight; the frame around them
     doesn't.
2. **One accent, used sparingly.**
   - Violet (`brand`) marks live state and selected options: working status, orchestration.
     Where you are is shown by shape, not color: the open page's tab in the sidebar.
   - Primary controls (Send, the logo) are monochrome: `text` on `bg`.
   - No gradients, glows or sparkles in the chrome.
3. **Agents keep their identity.**
   - Each agent has a brand tint, used only on its logo or avatar tile and on selected agent cards:
     Claude `#D97757`, Codex `#10A37F`, Copilot `#8B5CF6`, OpenCode `#3B82F6`,
     Hermes `#F59E0B`.
4. **State is always visible.**
   - Working pulses violet, Needs you pulses amber, Error is red, Ready is green, Ended is grey.
   - A chat that's waiting on you is shown in the "Needs you" sidebar group, with a pulsing
     status dot, and as an amber card in the transcript.
5. **Calm motion.**
   - Durations are 120 ms (feedback), 200 ms (navigation) and 320 ms (hero), ease-out.
   - Content fades and rises a few pixels. Nothing bounces.
   - What moves goes there: the sidebar's tab glides to the chosen row, its front edge ahead of
     the one behind, and a chat that changes group glides to its new place.
6. **Dark first, light equal.**
   - Dark is the primary experience. Every token has a light counterpart, and "System" follows
     the OS live.

## Color

| Token | Dark | Light | Use |
| --- | --- | --- | --- |
| `bg` | `#0B0C0F` | `#FCFCFD` | Main content area |
| `chrome` | `#0F1014` | `#F5F5F8` | Sidebar (the window's frame) |
| `surface` | `#14151A` | `#FFFFFF` | Cards, composer, tool cards |
| `surface_hover` | `#1A1B21` | `#F1F1F5` | Hover, quiet fills, user bubbles |
| `raised` | `#17181E` | `#FFFFFF` | Menus, popovers, dialogs |
| `border` | `#1F2027` | `#E7E7EC` | Hairlines |
| `border_strong` | `#2B2C35` | `#D6D6DE` | Inputs, outlined buttons |
| `text` | `#ECECF1` | `#15161A` | Primary text |
| `text_muted` | `#9B9DAA` | `#5F6170` | Secondary text |
| `text_faint` | `#60626E` | `#9698A4` | Meta, timestamps, hints |
| `brand` | `#8B7CF6` | `#6D5BEF` | Primary actions, focus, selection |
| `brand_2` | `#4CB3FF` | `#2F9BEF` | Second stop of the logo gradient only |
| `success` | `#3DD68C` | `#14A363` | Ready, allowed, completed, "+" diff lines |
| `warning` | `#F5B544` | `#C7860A` | Needs you, permission cards, limits ≥ 75% |
| `danger` | `#F2555A` | `#DC3B40` | Errors, deny, limits ≥ 90%, Allow-all mode |
| `lanes` | 12 colors, `#4C9DFF` first | 12 colors, `#2275DB` first | Git graph only: a line, its dots and the labels on it |

The thresholds for limit meters are: green below 75%, amber from 75%, red from 90%, and
exhausted at 100%.

### Making it yours

The user can recolor and rearrange Mothr (Settings → Appearance; on the phone, Chats →
⋯ → Appearance). The principles hold whatever they pick: there is still exactly one accent.

- **Accent**: Violet (default), Blue, Teal, Green, Orange, Rose, Pink, Mono, or any `#RRGGBB`.
  It replaces `brand` everywhere; `brand_hover`, `brand_soft` and `on_brand` (dark or white text,
  by the accent's luminance) follow from it.
- **Tone**: Graphite (default), Slate (cool), Warm, or Black (pure black in dark mode). A tone
  swaps the surface ramp (`bg` … `border_strong`, `code_bg`); text and semantic colors stay.
- **Layout**: the sidebar (and with it the window's controls) on the left or right.

The presets live in `mothr_core::{Accent, Tone}` and the phone and web apps use them too.

The phone and the browser draw with the same components (`crates/mothr-ui`). On a touch screen
what you tap is at least 40 px high, menus and segments grow with it, and there is no hover: an
action shown on hover on the desktop is in a menu, on a long press, or under a message once it is
tapped. There it also:

- starts from a scale of 1.18, so chat text and the text being typed are about 17 pt, both
  `READ`. Reading text has a leading of 1.5, for the shorter lines, and what is `XS` on the
  desktop is `SM` (`tokens::note`, `fine`, `plain` and `leading` pick by device);
- rounds the message box (24) and makes its button a circle; chips are fills without an outline;
- moves screens like the phone does (`mothr-pocket/src/motion.rs`): a page slides over the one
  before it in 320 ms and off it in 240, a sheet rises and can be pulled down, tabs ease in. All
  of it is off when the system asks for less motion.

## Typography

Fonts are **Geist** and **Geist Mono**, bundled under the SIL OFL (`assets/fonts`), so the app
looks the same on every platform.

| Role | Size | Weight | Leading |
| --- | --- | --- | --- |
| Display (hero greeting) | 34 | 600 | 1.15 |
| Title | 19 | 600 | 1.3 |
| Heading | 16 | 600 | 1.4 |
| Reading (chat messages) | 14.5 | 400 | 1.65 |
| Body (UI) | 13.5 | 400 | 1.5 |
| Label | 13.5 | 500 | 1.4 |
| Caption (meta, groups) | 11.5 | 500 | 1.4 |
| Mono (commands, paths, code) | 12.5 | 400 | 1.55 |

## Scale

Every size goes through `tokens::sz()`, which multiplies by the interface scale (Settings →
Appearance: 100 / 115 / 130 / 145%, default 115%). gpui-kit components follow through the
window's rem size, so text, buttons, menus and spacing grow together.

## Space, shape, elevation

- **Spacing** follows a 4 px grid: 4 · 8 · 12 · 16 · 20 · 24 · 32 · 40.
- **Radii**:
  - xs 4: tags
  - sm 6: chips
  - md 8: buttons and rows
  - lg 12: cards
  - xl 16: composer and user bubbles
  - full: pills
- **Elevation**:
  - `sm` for the selected segment
  - `md` for the composer and cards
  - `lg` for modals and the repo finder
  - `glow` is reserved for design previews; the app's chrome doesn't use it
- **Layout**:
  - the sidebar is 272 px
  - the reading column is capped at 780 px
  - the Changes panel takes 52% of a chat's width until its edge is dragged; one width for every
    panel beside a chat
  - the hairline between two chats, or a chat and its panel, drags: it turns into a 2 px accent
    line under the pointer
  - the Design viewer has a 228 px page list and a 420 px chat (its edge drags); a narrow window drops the list
    while the chat is open

## Components

| Component | Notes |
| --- | --- |
| Button / Primary | Violet with a glow. Use one per view; it's the next step. |
| Button / Quiet | Outline or ghost, for secondary actions. Never filled. |
| Pill / Status | A rounded pill. Live and attention states are tinted: Working and Starting show three violet dots lighting in turn, Needs you a pulsing amber dot (click it to jump to the request), Error red; Working and Needs you carry the turn's running time. Ready and Ended stay quiet: a dot and a label. The orchestrator variant shows running/total subagents. |
| Chat header | Agent tile; title over the agent, folder and extra repos; the status pill; then one hairline island of equal quiet buttons: file changes (+/- lines), terminal, Remote Control where the agent has it, and the chat menu. Model and usage controls are not here: they belong to the composer. |
| Sidebar tab | The row of the page on screen, chat or page alike, is a piece of that page reaching into the sidebar: filled with `bg`, outlined with `border_strong`, 12 px round at its end and flaring 10 px into the line between sidebar and page, which it opens. No accent bar, no tint. There is one for the whole sidebar: it glides to the next row, stretching on the way, comes out of the page when a row is chosen and goes back in when none is. Under the pointer a quiet `surface_hover` fill follows from row to row. |
| Session row | The agent's bare logo wearing the chat's state as a ring: a violet arc going round while it works, a breathing amber circle when it needs you, red after an error, dashed for a draft, none when it is ready; an ended chat's logo is dimmed. Beside it the title with its time at the right (a violet dot when unread), under it what it is doing, then the repo and a worktree's branch. An orchestrator carries a small running/total pill; its subagents are not listed in the sidebar. |
| Notifications | A bell beside New chat with a count on its corner, and a tinted pill (bell and count) at the end of a chat's row: violet, red when a run failed or something else went wrong. Each opens its list: requests first, then news, the newest first; unread has a violet dot, read fades. A line opens its page; where there is a chat too, two small buttons say which. |
| Tool card | Collapsed: icon, action, target, outcome, and the +/- line count. Expanded: output or a highlighted diff. Subagent cards link to the subagent's chat. |
| Folded steps | Compact chats only. A run of two or more finished tool calls (with the reasoning between them) as one quiet line: list icon, "Ran 3 commands · Edited 2 files", the +/- line count, a chevron. Opens to the cards under a hairline rule. Running, failed and subagent calls never fold. |
| Permission card | Amber frame, the exact command or path, and the Allow / Always allow / Deny choices. When resolved it shrinks to a single line. |
| Edit review card | A permission card for a file edit: amber frame, the diff, and Reject / Accept. Replaces the tool card while it waits. |
| Files panel | Everything a chat made for the user, newest first: what it showed, then what it only wrote. A violet globe marks a file with a public link, amber once the file changed since. |
| Share dialog | Says who can see the file before there is a link, and what the link depends on once there is one. The link shows only when it can be opened. |
| Changes panel | Every edit in a chat, waiting ones first, with a state per file. Rejected and failed edits start collapsed. The footer says what the permission mode means for edits. |
| Design card | A design introduced by its own tokens: its surface, type, a real component, palette and first screen. |
| Design viewer | Storybook layout: page list, a page per foundation, component and screen, Export at the top right, chat on demand. |
| Question card | Violet frame, option chips (single or multi select), plus a free-text "Other" field. |
| Composer | Raised surface. On focus its border turns violet and it glows. Left: attach and the permission mode (a new chat's repo picker sits under the box). Right: in a chat the context ring (with Copilot's credits), then the model with its reasoning level (a new chat picks the agent here too), opening upwards. Enter sends. While a turn runs and nothing is typed, the send button stops it. |
| Subagent strip | Below an orchestrator's header: one chip with how many subagents run, finished and wait for you; it opens the map. |
| Subagent map | Replaces the transcript. The leader card on the left, one card per subagent in columns of at most three full cards, joined by hairline rails (amber for waiting, violet for running). Drag to pan, scroll to pan, Ctrl/Cmd+scroll or pinch to zoom around the pointer (20-160%), a hairline island at the corner with zoom out, level, zoom in and fit. It opens fitted. Every text row has a fixed height and ends in an ellipsis, so cards never grow into each other. |
| Usage meter | 5 px track, colored by usage level, with a reset countdown. |
| Sidebar frame | There is no separate title bar; the sidebar is the window's frame. Header (drag to move, double-click to maximize, window buttons when Mothr draws them): the Mothr mark (the app icon, a dark tile with the violet-dotted "M", the same in dark and light), then find a repo, back/forward and collapse. Above the footer, while any chat works or waits on you, a live activity row (pulsing; violet working, amber needs you) that opens the first, and a new Mothr version when there is one. Footer: one hairline, then two quiet rows with no boxes. The workspace row has the open workspace's name (opens the overview) and one dot per workspace; the utility row has the limits rings, Mothr Remote while it's on, and light/dark and Settings as 30 px icon buttons, muted until hovered (Settings is tinted while its page is open). Collapsed, it becomes a 52 px rail of the same controls. |
| Limits button | At the foot of the sidebar: one 20 px progress ring per agent account with its logo inside. Rings use the agent's tint until 75%, then amber/red. Hover shows the limits card, opening upwards; click pins it beside the sidebar. |
| Home | A time-of-day greeting over a typed headline that cycles short phrases ("Fix a bug", "Ship it"), its caret in the accent and blinking while a phrase rests; the agent and repo under it; the composer docked at the bottom with the repo picker below. |
| Settings | A list of sections in three groups beside the page (rows above it in a narrow window); the open one is filled. A page is a title, one line on what it's about, and titled cards of rows with a hairline between them: the setting's name and what it does on the left, its control on the right. Pickers of two to five options are segments. |
| Command palette | One box at the top middle of the window with its list under it, on `raised` with a strong hairline and the medium shadow: no backdrop, the page stays in sight. A row is "Category: Name" with the matched letters in the accent, a quiet word about it, its shortcut on the right. The box's first letter picks what is searched; a command that needs more asks in the same box. Themes and colors preview while they are selected. |
| Agent avatar | The agent's real logo on a soft tile of its brand tint (logos in `crates/mothr-ui/assets/logos`). |

## Voice

- **Short and plain.** "Needs you", "Waiting for you", "Remote on".
- **Name the actual thing.** Use the agent's real name, the real command, the real path.
- **Never overstate state.** Something is "Ended" only after the process exits. A subagent is
  "running" only while its task is live.
