//! Design mode: agents author design systems and UI mockups as JSON that Mothr renders
//! natively. See [`model`] for the format and [`INSTRUCTIONS`] for the agent-facing guide.

pub mod export;
pub mod model;
pub mod studio;

pub use model::*;

use notify::{RecursiveMode, Watcher};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Folder (relative to the project root) that holds design files.
pub const DESIGN_DIR: &str = "mothr-design";

/// Everything loaded from a design folder.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DesignDoc {
    pub system: Option<DesignSystem>,
    pub screens: Vec<Screen>,
    /// Parse errors to surface in the canvas (file: message).
    pub errors: Vec<String>,
}

impl DesignDoc {
    pub fn is_empty(&self) -> bool {
        self.system.is_none() && self.screens.is_empty()
    }

    /// Whether the agent has produced anything yet (the starter file doesn't count).
    pub fn has_content(&self) -> bool {
        !self.screens.is_empty()
            || self.system.as_ref().is_some_and(|s| {
                let t = &s.tokens;
                !s.components.is_empty() || !t.colors.is_empty() || !t.typography.is_empty() || !t.spacing.is_empty() || !t.radii.is_empty() || !t.shadows.is_empty()
            })
    }

    /// The system's description, unless it's still the starter placeholder.
    pub fn description(&self) -> Option<&str> {
        self.system.as_ref()?.description.as_deref().map(str::trim).filter(|d| !d.is_empty() && *d != STARTER_DESCRIPTION)
    }

    pub fn tokens(&self) -> Tokens {
        self.system.as_ref().map(|s| s.tokens.clone()).unwrap_or_default()
    }

    pub fn component(&self, name: &str) -> Option<&Component> {
        let sys = self.system.as_ref()?;
        let norm = |s: &str| s.to_ascii_lowercase().replace([' ', '/', '-', '_'], "");
        let want = norm(name);
        sys.components.iter().find(|c| norm(&c.name) == want)
    }

    /// Resolve a color string (`#hex`, `rgb()`, or `$token`) to 0xRRGGBBAA.
    pub fn color(&self, value: &str) -> Option<u32> {
        let tokens = self.system.as_ref().map(|s| &s.tokens);
        resolve_color(tokens, value, 0)
    }

    pub fn length(&self, len: &Length, scale: TokenScale) -> f32 {
        match len {
            Length::Px(v) => *v,
            Length::Token(name) => {
                let Some(sys) = &self.system else { return 0.0 };
                let map = match scale {
                    TokenScale::Spacing => &sys.tokens.spacing,
                    TokenScale::Radius => &sys.tokens.radii,
                };
                map.get(name)
                    .or_else(|| sys.tokens.spacing.get(name))
                    .or_else(|| sys.tokens.radii.get(name))
                    .map(|v| v.0)
                    .unwrap_or(0.0)
            }
        }
    }

    pub fn type_style(&self, name: &str) -> Option<&TypeStyle> {
        let name = name.trim_start_matches('$');
        self.system.as_ref()?.tokens.typography.get(name)
    }

    pub fn shadow(&self, name: &str) -> Option<&Shadow> {
        let name = name.trim_start_matches('$');
        self.system.as_ref()?.tokens.shadows.get(name)
    }
}

#[derive(Debug, Clone, Copy)]
pub enum TokenScale {
    Spacing,
    Radius,
}

fn resolve_color(tokens: Option<&Tokens>, value: &str, depth: u8) -> Option<u32> {
    let v = value.trim();
    if let Some(name) = v.strip_prefix('$') {
        if depth > 4 {
            return None;
        }
        let raw = tokens?.colors.get(name)?;
        return resolve_color(tokens, raw, depth + 1);
    }
    parse_color(v)
}

/// The design folder for a project.
pub fn design_root(project: &Path) -> PathBuf {
    let root = project.join(DESIGN_DIR);
    // Projects designed before the rename keep working from their old folder.
    let legacy = project.join(LEGACY_DESIGN_DIR);
    if !root.exists() && legacy.is_dir() { legacy } else { root }
}

/// Design folder name used before Shepherd was renamed to Mothr.
pub const LEGACY_DESIGN_DIR: &str = "shepherd-design";

/// The raw files of a design folder: what a hub on another computer sends, so the desktop parses
/// them as it would its own.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DesignFiles {
    /// `system.json`, if there is one.
    pub system: Option<String>,
    /// `screens/*.json` by file name, sorted.
    pub screens: Vec<(String, String)>,
}

/// Read `system.json` and `screens/*.json` (sorted by file name) of a project.
pub fn read_files(project: &Path) -> DesignFiles {
    let root = design_root(project);
    let mut files = DesignFiles { system: std::fs::read_to_string(root.join("system.json")).ok(), screens: vec![] };
    if let Ok(read) = std::fs::read_dir(root.join("screens")) {
        let mut paths: Vec<PathBuf> = read.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|x| x == "json")).collect();
        paths.sort();
        for path in paths {
            let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            files.screens.push((name, text));
        }
    }
    files
}

/// Parse a design's files; what doesn't parse lands in [`DesignDoc::errors`].
pub fn parse_files(files: &DesignFiles) -> DesignDoc {
    let mut doc = DesignDoc::default();
    if let Some(text) = &files.system {
        match serde_json::from_str::<DesignSystem>(text) {
            Ok(s) => doc.system = Some(s),
            Err(e) => doc.errors.push(format!("system.json: {e}")),
        }
    }
    for (fname, text) in &files.screens {
        match serde_json::from_str::<Screen>(text) {
            Ok(mut s) => {
                if s.name.is_empty() {
                    s.name = fname.trim_end_matches(".json").replace(['-', '_'], " ");
                }
                s.file = fname.clone();
                doc.screens.push(s);
            }
            Err(e) => doc.errors.push(format!("screens/{fname}: {e}")),
        }
    }
    doc
}

/// Load `system.json` and `screens/*.json` (sorted by file name).
pub fn load(project: &Path) -> DesignDoc {
    parse_files(&read_files(project))
}

/// A design found on disk.
#[derive(Debug, Clone)]
pub struct FoundDesign {
    pub project: PathBuf,
    pub doc: DesignDoc,
    /// When its files last changed.
    pub modified: Option<SystemTime>,
}

fn last_modified(root: &Path) -> Option<SystemTime> {
    let mtime = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    let screens = std::fs::read_dir(root.join("screens")).into_iter().flatten().flatten().filter_map(|e| mtime(&e.path()));
    mtime(&root.join("system.json")).into_iter().chain(screens).max()
}

/// The folders directly inside `dir` (where designs without a project live).
pub fn workspaces_in(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect()
}

/// A design found on disk, as files (see [`DesignFiles`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FoundFiles {
    pub project: PathBuf,
    pub files: DesignFiles,
    /// When its files last changed, in ms since the epoch.
    pub modified_ms: Option<u64>,
}

impl FoundFiles {
    pub fn into_found(self) -> FoundDesign {
        let doc = parse_files(&self.files);
        let modified = self.modified_ms.map(|ms| SystemTime::UNIX_EPOCH + Duration::from_millis(ms));
        FoundDesign { project: self.project, doc, modified }
    }
}

/// The designs among the candidate projects, newest first, as files. Each project appears once.
pub fn discover_files(candidates: impl IntoIterator<Item = PathBuf>) -> Vec<FoundFiles> {
    let mut seen = HashSet::new();
    let mut found: Vec<FoundFiles> = candidates
        .into_iter()
        .filter(|p| seen.insert(p.canonicalize().unwrap_or_else(|_| p.clone())))
        .filter_map(|project| {
            let files = read_files(&project);
            let doc = parse_files(&files);
            if doc.is_empty() && doc.errors.is_empty() {
                return None;
            }
            let modified_ms = last_modified(&design_root(&project)).and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64);
            Some(FoundFiles { project, files, modified_ms })
        })
        .collect();
    found.sort_by_key(|d| std::cmp::Reverse(d.modified_ms));
    found
}

/// Load every candidate project that has a design, newest first. Each project appears once.
pub fn discover(candidates: impl IntoIterator<Item = PathBuf>) -> Vec<FoundDesign> {
    discover_files(candidates).into_iter().map(FoundFiles::into_found).collect()
}

/// Placeholder description in a new design's `system.json`.
pub const STARTER_DESCRIPTION: &str = "Describe the product and the feel of this design system.";

/// Create the design folder with a starter `system.json` if it doesn't exist yet.
pub fn ensure_scaffold(project: &Path, name: &str) -> anyhow::Result<PathBuf> {
    let root = design_root(project);
    std::fs::create_dir_all(root.join("screens"))?;
    let sys = root.join("system.json");
    if !sys.exists() {
        let starter = serde_json::json!({
            "name": name,
            "description": STARTER_DESCRIPTION,
            "tokens": { "colors": {}, "typography": {}, "spacing": {}, "radii": {}, "shadows": {} },
            "components": []
        });
        std::fs::write(&sys, serde_json::to_string_pretty(&starter)?)?;
    }
    let readme = root.join("README.md");
    if !readme.exists() {
        std::fs::write(&readme, INSTRUCTIONS)?;
    }
    Ok(root)
}

/// Watch the design folder; sends `()` (debounced ~150ms) whenever a file changes.
/// Keep the returned watcher alive for as long as you want notifications.
pub fn watch(project: &Path) -> anyhow::Result<(notify::RecommendedWatcher, async_channel::Receiver<()>)> {
    let root = design_root(project);
    std::fs::create_dir_all(&root)?;
    let (raw_tx, raw_rx) = std::sync::mpsc::channel::<()>();
    let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        if let Ok(ev) = res
            && !matches!(ev.kind, notify::EventKind::Access(_)) {
                let _ = raw_tx.send(());
            }
    })?;
    watcher.watch(&root, RecursiveMode::Recursive)?;
    let (tx, rx) = async_channel::bounded(4);
    std::thread::Builder::new()
        .name("design-watch".into())
        .spawn(move || {
            while raw_rx.recv().is_ok() {
                // Debounce bursts of writes from the agent.
                while raw_rx.recv_timeout(Duration::from_millis(150)).is_ok() {}
                if tx.send_blocking(()).is_err() {
                    break;
                }
            }
        })?;
    Ok((watcher, rx))
}

/// Guide given to the agent at the start of every Design session.
pub const INSTRUCTIONS: &str = r##"# Mothr Design mode

You are working inside Mothr's Design mode. The user sees a live, native canvas that renders
the JSON files in `mothr-design/` (relative to the working directory) every time you save.
Do NOT write HTML/CSS/React for the mockups — write these JSON files. Edit them incrementally
with your file tools; the canvas hot-reloads.

## Files
- `mothr-design/system.json` — the design system: tokens + reusable components.
- `mothr-design/screens/<nn>-<slug>.json` — one mockup screen per file (prefix with a number
  to control order, e.g. `01-onboarding.json`).

## system.json
```json
{
  "name": "Acme",
  "description": "Calm, precise fintech UI",
  "tokens": {
    "colors": { "bg": "#0B0B0F", "surface": "#15151C", "text": "#F4F4F5", "muted": "#A1A1AA",
                "primary": "#6366F1", "on-primary": "#FFFFFF", "border": "#27272A" },
    "typography": { "display": {"size": 40, "weight": 700, "line_height": 1.1},
                    "title": {"size": 22, "weight": 600}, "body": {"size": 15, "weight": 400},
                    "caption": {"size": 12, "weight": 500} },
    "spacing": { "xs": 4, "sm": 8, "md": 16, "lg": 24, "xl": 40 },
    "radii": { "sm": 6, "md": 10, "lg": 16, "full": 999 },
    "shadows": { "md": {"x": 0, "y": 8, "blur": 24, "color": "#00000055"} }
  },
  "components": [
    { "name": "Button / Primary", "description": "Main call to action",
      "variants": [
        { "name": "Default", "node": { "type": "button", "text": "Continue",
          "style": {"bg": "$primary", "fg": "$on-primary", "radius": "$md", "padding": [12, 20], "font": "$body", "weight": 600} } }
      ] }
  ]
}
```
Color values may reference other tokens with `$name`.

## Screens
```json
{ "name": "Home", "device": "mobile", "background": "$bg",
  "root": { "type": "column", "style": {"padding": "$lg", "gap": "$md", "width": "fill", "height": "fill"},
    "children": [
      { "type": "text", "text": "Good morning", "style": {"font": "$display", "fg": "$text"} },
      { "type": "ref", "ref": "Button / Primary", "overrides": {"text": "Get started"} }
    ] } }
```
`device`: desktop (1280×800), tablet, mobile (390×844), watch — or give `width`/`height`.

## Nodes
`type`: box (flex container, `style.direction` row|column), row, column, stack (overlapping
children positioned with `style.x`/`style.y`), text, icon (`icon`: a Lucide icon name such as
"search", "bell", "settings", "user", "home", "plus", "chevron-right", "heart", "star"), image
(placeholder block, `placeholder` = alt text), spacer, divider, input (`placeholder`, `text`),
button (`text`, `icon`), switch / checkbox (`checked`), progress (`value` 0..1), ref (component
instance: `ref`, optional `variant`, `overrides`).

Overrides customise copy inside an instance: give nodes inside the component a `name`
(e.g. `"name": "title"`, `"name": "price"`) and pass `"overrides": {"title": "Honey Oat Latte",
"price": "$5.20"}`. The special key `"text"` replaces the text of the first text-bearing node.

## Style keys
width/height (px | "fill" | "hug" | "50%"), min_width, max_width, min_height, padding/margin
(n | [v, h] | [t, r, b, l] | "$token"), gap, direction, align (start|center|end|stretch),
justify (start|center|end|between|around), wrap, grow, bg, gradient (["#a", "#b"]), fg,
radius, border {"width", "color"}, shadow ("$md"), font ("$body"), size, weight, italic,
text_align, opacity, overflow ("hidden").

## Workflow
1. Ask the user clarifying questions when the brief is vague (product, audience, mood, platforms).
2. Establish tokens and core components in system.json first, then build screens from components.
3. Keep JSON valid. After each change, briefly tell the user what changed and what to look at.

## A consistent system
Mothr turns these files into a live Storybook (a tokens page, a story for every component
variant, a story for every screen) and shows it in a window beside this chat, updating as you
save. The user fine-tunes by prompting, so the files are the only source of truth:
- Define every color, type style, spacing step, radius and shadow as a token. Screens and
  components use `$token` references, never raw hex or pixel values the system already names.
- Build each screen from components with `ref`. When a pattern appears twice, make it a
  component with a variant per state (Default, Hover, Disabled, ...).
- Name things the way a developer would (`Button / Primary`, `Card / Product`), so the Storybook
  reads like a component library.
- Make small edits: a changed token or variant updates the whole design and the Storybook at once.
- Don't edit anything Mothr generates (the Storybook project and exports live outside the repo).
"##;

/// Guide given to Claude Code at the start of a design made in Claude Design.
pub const CLAUDE_DESIGN_INSTRUCTIONS: &str = r##"# Mothr Design mode, with Claude Design

You are working inside Mothr's Design mode, and this design is made in Claude Design: the
user's first message starts with `/design`, which publishes the design as an artifact on
claude.ai. Mothr shows that page in its own window beside this chat, so the user can watch it
and ask for changes while they look.

- Follow `/design` to make the design. Don't write `mothr-design/` JSON, and don't add files to
  the project unless the user asks for them.
- For every later request ("make the header taller", "try a darker theme"), change the same
  artifact by its link instead of making a new one. Make a new artifact only when asked.
- Finish each reply with the claude.ai link of the page you changed, as `[title](link)`, and one
  or two plain sentences on what changed. Mothr turns links into cards.
- Ask one short question when the brief is too vague to start (product, audience, mood).
"##;

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_project(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mothr-design-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_design_sent_as_files_reads_the_same_as_one_loaded_from_disk() {
        let p = temp_project("files");
        ensure_scaffold(&p, "Acme").unwrap();
        std::fs::write(design_root(&p).join("screens/01-home.json"), "{ not json").unwrap();
        let sent = serde_json::to_string(&discover_files([p.clone()])).unwrap();
        let found: Vec<FoundFiles> = serde_json::from_str(&sent).unwrap();
        let (remote, local) = (found[0].clone().into_found(), load(&p));
        assert_eq!(remote.doc, local);
        assert_eq!(remote.doc.errors.len(), 1, "a broken screen is reported, not dropped");
        assert_eq!(parse_files(&read_files(&p)), local);
    }

    #[test]
    fn a_new_scaffold_is_found_but_has_no_content() {
        let p = temp_project("scaffold");
        ensure_scaffold(&p, "Acme").unwrap();
        let found = discover([p.clone(), p.clone()]);
        assert_eq!(found.len(), 1, "duplicates collapse");
        assert!(!found[0].doc.has_content());
        assert_eq!(found[0].doc.description(), None);
        assert!(found[0].modified.is_some());
    }

    #[test]
    fn folders_without_a_design_are_skipped() {
        let p = temp_project("plain");
        assert!(discover([p]).is_empty());
    }

    #[test]
    fn broken_designs_still_appear_so_errors_can_be_seen() {
        let p = temp_project("broken");
        std::fs::create_dir_all(p.join(DESIGN_DIR)).unwrap();
        std::fs::write(p.join(DESIGN_DIR).join("system.json"), "{ nope").unwrap();
        let found = discover([p]);
        assert_eq!(found[0].doc.errors.len(), 1);
    }

    #[test]
    fn newest_design_comes_first() {
        let (old, new) = (temp_project("old"), temp_project("new"));
        ensure_scaffold(&old, "Old").unwrap();
        ensure_scaffold(&new, "New").unwrap();
        let earlier = SystemTime::now() - Duration::from_secs(3600);
        let file = std::fs::File::options().write(true).open(old.join(DESIGN_DIR).join("system.json")).unwrap();
        file.set_modified(earlier).unwrap();
        let found = discover([old, new.clone()]);
        assert_eq!(found[0].project, new);
    }

    #[test]
    fn instructions_examples_parse() {
        // The examples embedded in INSTRUCTIONS must parse with the real model.
        let blocks: Vec<&str> = INSTRUCTIONS.split("```json").skip(1).map(|b| b.split("```").next().unwrap()).collect();
        let sys: DesignSystem = serde_json::from_str(blocks[0]).unwrap();
        assert_eq!(sys.components.len(), 1);
        let screen: Screen = serde_json::from_str(blocks[1]).unwrap();
        assert_eq!(screen.root.children.len(), 2);
        let doc = DesignDoc { system: Some(sys), screens: vec![screen], errors: vec![] };
        assert_eq!(doc.color("$primary"), Some(0x6366F1FF));
        assert!(doc.component("button/primary").is_some());
        assert_eq!(doc.length(&Length::Token("md".into()), TokenScale::Radius), 10.0);
    }
}
