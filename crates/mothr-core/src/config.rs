//! Settings and on-disk locations.

use crate::agent::{AgentKind, PermissionMode};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// `MOTHR_HOME` relocates all config and data (useful for testing and portable installs).
fn home_override() -> Option<PathBuf> {
    std::env::var_os("MOTHR_HOME").filter(|v| !v.is_empty()).map(PathBuf::from)
}

pub fn config_dir() -> PathBuf {
    if let Some(h) = home_override() {
        return h.join("config");
    }
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("mothr")
}

pub fn data_dir() -> PathBuf {
    if let Some(h) = home_override() {
        return h.join("data");
    }
    dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("mothr")
}

/// The app was called Shepherd before it was Mothr. Move its config and data folders over once,
/// so chats and settings survive the rename. Call before anything reads settings.
pub fn migrate_legacy_dirs() {
    if home_override().is_some() {
        return;
    }
    for (base, new) in [(dirs::config_dir(), config_dir()), (dirs::data_dir(), data_dir())] {
        let Some(old) = base.map(|b| b.join(LEGACY_NAME)) else { continue };
        if old.is_dir() && !new.exists() {
            match std::fs::rename(&old, &new) {
                Ok(()) => tracing::info!("moved {} to {}", old.display(), new.display()),
                Err(e) => tracing::warn!("couldn't move {} to {}: {e}", old.display(), new.display()),
            }
        }
    }
}

/// The app's previous name, used only to find data from before the rename.
pub const LEGACY_NAME: &str = "shepherd";

pub fn sessions_dir() -> PathBuf {
    data_dir().join("sessions")
}

/// Where images (agent output, pasted screenshots) are stored.
pub fn images_dir() -> PathBuf {
    data_dir().join("images")
}

/// File extension for an image MIME type.
pub fn image_ext(mime: &str) -> Option<&'static str> {
    Some(match mime {
        "image/png" => "png",
        "image/jpeg" | "image/jpg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/svg+xml" => "svg",
        _ => return None,
    })
}

/// Write image bytes into [`images_dir`] under a content-derived name (same bytes, same file).
pub fn save_image(bytes: &[u8], mime: &str) -> anyhow::Result<PathBuf> {
    use std::hash::{Hash, Hasher};
    let ext = image_ext(mime).ok_or_else(|| anyhow::anyhow!("unsupported image type {mime}"))?;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut h);
    let path = images_dir().join(format!("{:016x}-{}.{ext}", h.finish(), bytes.len()));
    if !path.exists() {
        std::fs::create_dir_all(images_dir())?;
        std::fs::write(&path, bytes)?;
    }
    Ok(path)
}

/// Decode base64 image data from an agent and store it. Returns the saved path.
pub fn save_image_base64(data: &str, mime: &str) -> anyhow::Result<PathBuf> {
    use base64::Engine;
    let bytes = base64::engine::general_purpose::STANDARD.decode(data.trim())?;
    save_image(&bytes, mime)
}

/// Where design sessions without a project keep their files.
pub fn designs_dir() -> PathBuf {
    data_dir().join("designs")
}

/// Mothr's skill library: one folder per skill, each holding a `SKILL.md`.
pub fn skills_dir() -> PathBuf {
    data_dir().join("skills")
}

pub fn settings_path() -> PathBuf {
    config_dir().join("settings.toml")
}

pub fn home_dir() -> PathBuf {
    dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"))
}

/// Expand a leading `~` to the home directory.
pub fn expand_tilde(path: &str) -> PathBuf {
    match path.strip_prefix('~') {
        Some("") => home_dir(),
        Some(rest) if rest.starts_with(['/', '\\']) => home_dir().join(&rest[1..]),
        _ => PathBuf::from(path),
    }
}

/// Replace the home prefix with `~` for display.
pub fn tildify(path: &Path) -> String {
    let home = home_dir();
    match path.strip_prefix(&home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ThemePreference {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TunnelKind {
    /// Only reachable on the local network / bind address.
    #[default]
    None,
    /// Direct connection over the tailnet, on this machine's Tailscale address.
    /// `tailscale_funnel` was a separate option once; those settings land here.
    #[serde(alias = "tailscale_funnel")]
    Tailscale,
    /// Microsoft Dev Tunnels (`devtunnel host`).
    DevTunnel,
}

impl TunnelKind {
    pub fn label(self) -> &'static str {
        match self {
            TunnelKind::None => "Local network",
            TunnelKind::Tailscale => "Tailscale (tailnet only)",
            TunnelKind::DevTunnel => "Dev Tunnels",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct AgentOverride {
    #[serde(default)]
    pub disabled: bool,
    /// Explicit program path (CLI or ACP adapter).
    pub program: Option<PathBuf>,
    /// Explicit argument list; when set the agent is launched over ACP with these args.
    pub args: Option<Vec<String>>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    pub default_model: Option<String>,
    /// The permission mode new chats with this agent start in (one the agent has).
    #[serde(default)]
    pub default_mode: Option<PermissionMode>,
    /// What a new design with this agent is made in, where the agent has both (see
    /// [`AgentKind::supports_claude_design`]). Unset: Claude Design.
    #[serde(default)]
    pub design_engine: Option<crate::DesignEngine>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RemoteSettings {
    pub enabled: bool,
    pub bind: String,
    pub port: u16,
    /// Bearer token required by the remote client. Generated on first run.
    pub token: String,
    pub tunnel: TunnelKind,
    /// Let a computer on the tailnet that is signed in to the same Tailscale account join
    /// without asking. Off, it asks like any other.
    #[serde(default = "yes")]
    pub trust_tailnet: bool,
    /// Announce this computer on the network (mDNS) while the server is open to it, so your
    /// other computers list it under Nearby.
    #[serde(default = "yes")]
    pub discoverable: bool,
}

fn yes() -> bool {
    true
}

impl Default for RemoteSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            bind: "127.0.0.1".into(),
            port: 7878,
            token: String::new(),
            tunnel: TunnelKind::None,
            trust_tailnet: true,
            discoverable: true,
        }
    }
}

/// The accent color: violet by default, a preset, or your own (`Appearance::custom_accent`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Accent {
    #[default]
    Violet,
    Blue,
    Teal,
    Green,
    Orange,
    Rose,
    Pink,
    /// Monochrome: text color as the accent.
    Mono,
    Custom,
}

impl Accent {
    pub const PRESETS: [Accent; 8] = [Accent::Violet, Accent::Blue, Accent::Teal, Accent::Green, Accent::Orange, Accent::Rose, Accent::Pink, Accent::Mono];

    pub fn label(self) -> &'static str {
        match self {
            Accent::Violet => "Violet",
            Accent::Blue => "Blue",
            Accent::Teal => "Teal",
            Accent::Green => "Green",
            Accent::Orange => "Orange",
            Accent::Rose => "Rose",
            Accent::Pink => "Pink",
            Accent::Mono => "Mono",
            Accent::Custom => "Custom",
        }
    }

    /// The preset's color as 0xRRGGBB on a dark and a light background (None for `Custom`).
    pub fn hex(self, dark: bool) -> Option<u32> {
        Some(match (self, dark) {
            (Accent::Violet, true) => 0x8B7CF6,
            (Accent::Violet, false) => 0x6D5BEF,
            (Accent::Blue, true) => 0x5B9DFF,
            (Accent::Blue, false) => 0x2F6FE0,
            (Accent::Teal, true) => 0x2DD4BF,
            (Accent::Teal, false) => 0x0E9384,
            (Accent::Green, true) => 0x4ADE80,
            (Accent::Green, false) => 0x16A34A,
            (Accent::Orange, true) => 0xFB923C,
            (Accent::Orange, false) => 0xEA580C,
            (Accent::Rose, true) => 0xFB7185,
            (Accent::Rose, false) => 0xE11D48,
            (Accent::Pink, true) => 0xF472B6,
            (Accent::Pink, false) => 0xDB2777,
            (Accent::Mono, true) => 0xECECF1,
            (Accent::Mono, false) => 0x15161A,
            (Accent::Custom, _) => return None,
        })
    }
}

/// The tone of the surfaces (backgrounds, cards, borders).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Tone {
    /// Neutral greys.
    #[default]
    Graphite,
    /// Cool, a little blue.
    Slate,
    /// Warm, a little brown.
    Warm,
    /// Pure black in dark mode (OLED).
    Black,
}

impl Tone {
    pub const ALL: [Tone; 4] = [Tone::Graphite, Tone::Slate, Tone::Warm, Tone::Black];

    pub fn label(self) -> &'static str {
        match self {
            Tone::Graphite => "Graphite",
            Tone::Slate => "Slate",
            Tone::Warm => "Warm",
            Tone::Black => "Black",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    #[default]
    Left,
    Right,
}

/// Where the terminal sits next to a chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Dock {
    Top,
    Right,
    #[default]
    Bottom,
    Left,
}

impl Dock {
    pub const ALL: [Dock; 4] = [Dock::Top, Dock::Right, Dock::Bottom, Dock::Left];

    pub fn label(self) -> &'static str {
        match self {
            Dock::Top => "Top",
            Dock::Right => "Right",
            Dock::Bottom => "Bottom",
            Dock::Left => "Left",
        }
    }

    /// Beside the chat rather than above or below it.
    pub fn is_side(self) -> bool {
        matches!(self, Dock::Left | Dock::Right)
    }
}

/// What the git graph shows, and how. All of it is changed in the graph itself.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GitGraphSettings {
    pub remotes: bool,
    pub tags: bool,
    pub stashes: bool,
    /// Commits that only the reflog still knows.
    pub reflogs: bool,
    /// Leave out what merges brought in.
    pub first_parent: bool,
    pub show_date: bool,
    pub show_author: bool,
    pub show_hash: bool,
    /// Column widths, once dragged.
    pub graph_width: Option<f32>,
    pub date_width: Option<f32>,
    pub author_width: Option<f32>,
    pub hash_width: Option<f32>,
    /// Height of a commit's details.
    pub details_height: f32,
    /// Changed files as a flat list instead of a tree.
    pub file_list: bool,
    /// Check out a commit (a detached HEAD) without asking.
    pub detach_without_asking: bool,
}

impl Default for GitGraphSettings {
    fn default() -> Self {
        Self {
            remotes: true,
            tags: true,
            stashes: true,
            reflogs: false,
            first_parent: false,
            show_date: true,
            show_author: true,
            show_hash: true,
            graph_width: None,
            date_width: None,
            author_width: None,
            hash_width: None,
            details_height: 250.,
            file_list: false,
            detach_without_asking: false,
        }
    }
}

/// How Mothr looks and where things sit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Appearance {
    pub accent: Accent,
    /// "#RRGGBB" used when `accent` is `Custom`.
    pub custom_accent: Option<String>,
    pub tone: Tone,
    pub sidebar_side: Side,
    /// Where a chat's terminal sits.
    pub terminal_dock: Dock,
    /// How much of a chat's width the panel beside it takes (git graph, changes, artifact), once
    /// its edge was dragged. `None`: what each panel takes by itself.
    pub side_panel: Option<f32>,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            accent: Accent::Violet,
            custom_accent: None,
            tone: Tone::Graphite,
            sidebar_side: Side::Left,
            terminal_dock: Dock::Bottom,
            side_panel: None,
        }
    }
}

impl Appearance {
    /// The part of a chat's width the panel beside it takes; `usual` until it was dragged.
    pub fn side_share(&self, usual: f32) -> f32 {
        self.side_panel.filter(|s| s.is_finite()).unwrap_or(usual).clamp(0.1, 0.9)
    }

    /// The accent as 0xRRGGBB for a dark or light background.
    pub fn accent_hex(&self, dark: bool) -> u32 {
        match self.accent {
            Accent::Custom => self.custom_accent.as_deref().and_then(parse_hex_color).unwrap_or(Accent::Violet.hex(dark).unwrap_or(0x8B7CF6)),
            a => a.hex(dark).unwrap_or(0x8B7CF6),
        }
    }
}

/// "#8B7CF6", "8b7cf6" or "#87f" → 0x8B7CF6.
pub fn parse_hex_color(s: &str) -> Option<u32> {
    let h = s.trim().trim_start_matches('#');
    let full: String = match h.len() {
        3 => h.chars().flat_map(|c| [c, c]).collect(),
        6 => h.to_string(),
        _ => return None,
    };
    u32::from_str_radix(&full, 16).ok()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: ThemePreference,
    /// Directories scanned for development projects.
    pub project_roots: Vec<PathBuf>,
    pub scan_depth: usize,
    pub default_agent: Option<AgentKind>,
    /// The mode new chats start in for an agent that has no `default_mode` of its own (the
    /// nearest mode it has). Older versions kept one for every agent.
    pub default_mode: PermissionMode,
    /// New chats start in the permission mode you last chose for their agent.
    pub remember_permission_mode: bool,
    /// Last permission mode chosen per agent.
    #[serde(deserialize_with = "lenient_map")]
    pub last_modes: BTreeMap<AgentKind, PermissionMode>,
    #[serde(deserialize_with = "lenient_map")]
    pub agents: BTreeMap<AgentKind, AgentOverride>,
    pub remote: RemoteSettings,
    /// Seconds between account-limit refreshes; 0 never asks on its own (the tests' hubs, which
    /// would use the developer's own logins).
    pub usage_poll_secs: u64,
    /// Warn in the UI when any window crosses this fraction.
    pub warn_threshold: f32,
    /// What this desktop notifies about, and how. Phones and browsers keep their own.
    pub notifications: crate::NotifyPrefs,
    /// Phones and browsers neither notify nor ring while the user is at this desktop.
    pub others_wait: bool,
    /// Without a key or the mouse in Mothr for this long, the user isn't there.
    pub away_after_secs: u32,
    /// The one switch older versions had for chats that need input; [`Self::parse`] moves it to
    /// `notifications`.
    #[serde(skip_serializing)]
    pub notify_needs_input: Option<bool>,
    /// Show the agent's reasoning ("Thought · N words") in chats.
    pub show_thinking: bool,
    /// Compact folds each run of finished tool calls into one line; Full shows every call.
    pub chat_detail: crate::steps::ChatDetail,
    /// Interface scale: 1.0 compact, 1.15 default, 1.3 large.
    pub ui_scale: f32,
    /// Start new chats with the agent and model you used last.
    pub remember_last_selection: bool,
    pub last_agent: Option<AgentKind>,
    /// Last model chosen per agent.
    #[serde(deserialize_with = "lenient_map")]
    pub last_models: BTreeMap<AgentKind, String>,
    /// Last reasoning effort chosen per agent.
    #[serde(deserialize_with = "lenient_map")]
    pub last_efforts: BTreeMap<AgentKind, String>,
    /// Last context window chosen per agent.
    #[serde(deserialize_with = "lenient_map")]
    pub last_contexts: BTreeMap<AgentKind, String>,
    /// Whether the sidebar was open when the app last ran.
    pub sidebar_open: bool,
    /// Accent, tone and layout.
    pub appearance: Appearance,
    /// List the enabled skills in every chat's instructions, so agents can pick one on their
    /// own. Off, skills only run when typed as `/name`.
    pub skills_auto: bool,
    /// Download and install new releases in the background; they take effect on the next
    /// start. Off, a new release is offered in the sidebar and installs when clicked. Only
    /// copies installed with the Mothr installer update themselves.
    pub auto_update: bool,
    /// Before a new chat starts in a repo that is on a branch other than one of
    /// `base_branches`, say so and offer to switch (and pull) first.
    pub warn_off_base_branch: bool,
    /// The branches new chats should start from, in order of preference. Empty: never ask.
    pub base_branches: Vec<String>,
    /// Start new chats in a git worktree of their own (a branch beside the repo's checkout) unless
    /// the new-chat box says otherwise. Off: chats run in the repo's checkout.
    pub worktree_by_default: bool,
    /// Watch the GitHub Actions runs of your repos and the pull requests of running chats
    /// through the `gh` CLI, and tell the chats working in a repo when a run finishes.
    pub github_actions: bool,
    /// Quitting Mothr leaves the background hub and the chats working in it running, so they
    /// carry on (and a paired phone keeps working). Off, quitting stops them, as closing an app
    /// does.
    pub keep_chats_running: bool,
    /// Other computers this desktop works with (no secrets: see [`crate::computers::Tokens`]).
    pub computers: Vec<crate::computers::SavedComputer>,
    /// Sharing this screen with your other computers, and viewing theirs.
    pub screen: crate::screen::ScreenSettings,
    /// What the git graph shows, and how.
    pub git_graph: GitGraphSettings,
    /// Public links to files chats made.
    pub sharing: crate::share::SharingSettings,
}

impl Default for Settings {
    fn default() -> Self {
        let home = home_dir();
        let mut roots: Vec<PathBuf> = [
            "projects", "dev", "code", "src", "repos", "workspace", "work", "Developer", "git",
            "Documents/GitHub", "Documents/Projects", "source/repos",
        ]
        .iter()
        .map(|p| home.join(p))
        .filter(|p| p.is_dir())
        .collect();
        if roots.is_empty() {
            roots.push(home);
        }
        Self {
            theme: ThemePreference::System,
            project_roots: roots,
            scan_depth: 4,
            default_agent: None,
            default_mode: PermissionMode::Ask,
            remember_permission_mode: false,
            last_modes: BTreeMap::new(),
            agents: BTreeMap::new(),
            remote: RemoteSettings::default(),
            usage_poll_secs: 120,
            warn_threshold: 0.8,
            notifications: crate::NotifyPrefs::default(),
            others_wait: true,
            away_after_secs: 120,
            notify_needs_input: None,
            show_thinking: true,
            chat_detail: crate::steps::ChatDetail::Compact,
            ui_scale: 1.15,
            remember_last_selection: true,
            last_agent: None,
            last_models: BTreeMap::new(),
            last_efforts: BTreeMap::new(),
            last_contexts: BTreeMap::new(),
            sidebar_open: true,
            appearance: Appearance::default(),
            skills_auto: true,
            auto_update: false,
            warn_off_base_branch: true,
            base_branches: vec!["main".into(), "master".into(), "dev".into(), "develop".into()],
            worktree_by_default: false,
            github_actions: true,
            keep_chats_running: true,
            computers: vec![],
            screen: Default::default(),
            git_graph: GitGraphSettings::default(),
            sharing: Default::default(),
        }
    }
}

impl Settings {
    /// Agent new chats should start with.
    pub fn preferred_agent(&self) -> Option<AgentKind> {
        if self.remember_last_selection {
            self.last_agent.or(self.default_agent)
        } else {
            self.default_agent
        }
    }

    /// The permission mode a new chat with `agent` starts in: the one chosen last when
    /// remembering is on, else the agent's configured default. Always a mode the agent has, and
    /// never a remembered one that approves everything (see [`Self::record_mode`]: a file edited
    /// by hand or by another version may hold one).
    pub fn new_chat_mode(&self, agent: AgentKind) -> PermissionMode {
        let fixed = self.agents.get(&agent).and_then(|o| o.default_mode).unwrap_or(self.default_mode).for_agent(agent);
        if self.remember_permission_mode {
            self.last_modes.get(&agent).map(|m| m.for_agent(agent)).filter(|m| !m.is_dangerous()).unwrap_or(fixed)
        } else {
            fixed
        }
    }

    /// What a new design with `agent` is made in: the engine chosen for it where it has both,
    /// else Mothr's own design files.
    pub fn design_engine(&self, agent: AgentKind) -> crate::DesignEngine {
        if !agent.supports_claude_design() {
            return crate::DesignEngine::MothrFiles;
        }
        self.agents.get(&agent).and_then(|o| o.design_engine).unwrap_or_default()
    }

    /// [`Self::new_chat_mode`] for every agent.
    pub fn new_chat_modes(&self) -> BTreeMap<AgentKind, PermissionMode> {
        AgentKind::ALL.into_iter().map(|a| (a, self.new_chat_mode(a))).collect()
    }

    /// Record the permission mode chosen for `agent` (no-op unless remembering is enabled, and for
    /// modes that approve everything, which never become the start of every new chat). Returns
    /// whether it changed.
    pub fn record_mode(&mut self, agent: AgentKind, mode: PermissionMode) -> bool {
        let mode = mode.for_agent(agent);
        if !self.remember_permission_mode || mode.is_dangerous() {
            return false;
        }
        self.last_modes.insert(agent, mode) != Some(mode)
    }

    /// Model new chats with `agent` should start with (None = the agent's own default).
    pub fn preferred_model(&self, agent: AgentKind) -> Option<String> {
        let fixed = self.agents.get(&agent).and_then(|o| o.default_model.clone());
        if self.remember_last_selection {
            self.last_models.get(&agent).cloned().or(fixed)
        } else {
            fixed
        }
    }

    /// Record a selection (no-op unless remembering is enabled). Returns whether it changed.
    pub fn record_selection(&mut self, agent: AgentKind, model: Option<&str>) -> bool {
        if !self.remember_last_selection {
            return false;
        }
        let mut changed = self.last_agent != Some(agent);
        self.last_agent = Some(agent);
        if let Some(m) = model {
            changed |= self.last_models.get(&agent).map(String::as_str) != Some(m);
            self.last_models.insert(agent, m.to_string());
        }
        changed
    }

    /// Record the model chosen for `agent`; `None` (the agent's own default) clears it. No-op
    /// unless remembering is enabled. Returns whether it changed.
    pub fn record_model(&mut self, agent: AgentKind, model: Option<&str>) -> bool {
        if !self.remember_last_selection {
            return false;
        }
        let mut changed = self.last_agent != Some(agent);
        self.last_agent = Some(agent);
        match model {
            Some(m) => {
                changed |= self.last_models.get(&agent).map(String::as_str) != Some(m);
                self.last_models.insert(agent, m.to_string());
            }
            None => changed |= self.last_models.remove(&agent).is_some(),
        }
        changed
    }

    /// Reasoning effort new chats with `agent` should start with (None = the agent's default).
    pub fn preferred_effort(&self, agent: AgentKind) -> Option<String> {
        self.remember_last_selection.then(|| self.last_efforts.get(&agent).cloned()).flatten()
    }

    /// Context window new chats with `agent` should start with (None = the agent's default).
    pub fn preferred_context(&self, agent: AgentKind) -> Option<String> {
        self.remember_last_selection.then(|| self.last_contexts.get(&agent).cloned()).flatten()
    }

    /// Record the reasoning / context choice for `agent`; `None` clears it back to the agent's
    /// default. No-op unless remembering is enabled. Returns whether anything changed.
    pub fn record_options(&mut self, agent: AgentKind, effort: Option<&str>, context: Option<&str>) -> bool {
        if !self.remember_last_selection {
            return false;
        }
        fn set(map: &mut BTreeMap<AgentKind, String>, agent: AgentKind, v: Option<&str>) -> bool {
            match v {
                Some(v) if map.get(&agent).map(String::as_str) != Some(v) => {
                    map.insert(agent, v.to_string());
                    true
                }
                None => map.remove(&agent).is_some(),
                _ => false,
            }
        }
        let a = set(&mut self.last_efforts, agent, effort);
        let b = set(&mut self.last_contexts, agent, context);
        a | b
    }

    /// The settings on disk, or the defaults. Whatever in the file can't be used is left out and
    /// logged; use [`Self::load_checked`] where the file may be written back.
    pub fn load() -> Self {
        let path = settings_path();
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                let (settings, dropped) = Self::parse(&text);
                if !dropped.is_empty() {
                    tracing::warn!("settings at {}: can't use {}", path.display(), dropped.join(", "));
                }
                settings
            }
            Err(_) => Settings::default(),
        }
    }

    /// Like [`Self::load`], for the owner of the file (the hub, which saves it again): when
    /// anything in it can't be used, the file is first kept as `settings.toml.bak-<time>` and what
    /// went wrong comes back for the user to be told. Nothing is ever dropped without a copy.
    pub fn load_checked() -> (Self, Option<SettingsIssue>) {
        let path = settings_path();
        let (settings, dropped) = match std::fs::read_to_string(&path) {
            Ok(text) => Self::parse(&text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Settings::default(), None),
            Err(e) => (Settings::default(), vec![format!("the whole file ({e})")]),
        };
        if dropped.is_empty() {
            return (settings, None);
        }
        tracing::warn!("settings at {}: can't use {}", path.display(), dropped.join(", "));
        let backup = keep_a_copy(&path);
        (settings, Some(SettingsIssue { dropped, backup }))
    }

    /// Read settings from text, leaving out what can't be used rather than everything: a key
    /// that doesn't fit its type (a theme this version doesn't have) goes back to its default,
    /// and an entry of a map keyed by agent or mode that isn't known (`opencode` for `open_code`)
    /// is skipped. The second part names what was left out.
    fn parse(text: &str) -> (Settings, Vec<String>) {
        let table: toml::Table = match text.parse() {
            Ok(t) => t,
            Err(e) => return (Settings::default(), vec![format!("the whole file ({})", e.message())]),
        };
        let whole = toml::Value::Table(table.clone()).try_into::<Settings>();
        let (mut settings, table, mut dropped) = match whole {
            Ok(settings) => (settings, table, vec![]),
            Err(_) => {
                // One key at a time: the ones that parse stay.
                let (mut kept, mut dropped) = (toml::Table::new(), vec![]);
                for (key, value) in &table {
                    let one = toml::Table::from_iter([(key.clone(), value.clone())]);
                    if toml::Value::Table(one).try_into::<Settings>().is_ok() {
                        kept.insert(key.clone(), value.clone());
                    } else {
                        dropped.push(key.clone());
                    }
                }
                let settings = toml::Value::Table(kept.clone()).try_into::<Settings>().unwrap_or_default();
                (settings, kept, dropped)
            }
        };
        dropped.extend(skipped_entries(&table, &settings));
        settings.take_over_old_keys();
        (settings, dropped)
    }

    fn take_over_old_keys(&mut self) {
        if self.notify_needs_input.take() == Some(false) && self.notifications.chosen.is_empty() {
            self.notifications.switch(crate::NotifyKind::Question, false);
            self.notifications.switch(crate::NotifyKind::Permission, false);
        }
    }

    pub fn save(&self) -> anyhow::Result<()> {
        let path = settings_path();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        write_atomic(&path, toml::to_string_pretty(self)?.as_bytes())
    }
}

/// What was wrong with `settings.toml` when the hub read it.
#[derive(Debug, Clone, PartialEq)]
pub struct SettingsIssue {
    /// The keys (or `map.entry`s) that couldn't be used and went back to their defaults.
    pub dropped: Vec<String>,
    /// Where the file as it was is kept, if that worked.
    pub backup: Option<PathBuf>,
}

impl SettingsIssue {
    /// What to tell the user.
    pub fn message(&self) -> String {
        let shown: Vec<&str> = self.dropped.iter().take(4).map(String::as_str).collect();
        let more = self.dropped.len() - shown.len();
        let what = format!("{}{}", shown.join(", "), if more > 0 { format!(" and {more} more") } else { String::new() });
        match self.backup.as_deref().and_then(Path::file_name) {
            Some(name) => format!("Mothr couldn't use some settings ({what}) and went back to the defaults for them. Your file is kept as {}.", name.to_string_lossy()),
            None => format!("Mothr couldn't use some settings ({what}) and went back to the defaults for them. It couldn't keep a copy of the file."),
        }
    }
}

/// Copy `path` to `<path>.bak-<time>` and say where, so a file Mothr can't fully read is never
/// lost when it writes settings again.
fn keep_a_copy(path: &Path) -> Option<PathBuf> {
    let (dir, base) = (path.parent()?, path.file_name()?.to_string_lossy());
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    // Two copies in one second don't replace each other.
    let backup = std::iter::once(dir.join(format!("{base}.bak-{stamp}"))).chain((2..).map(|n| dir.join(format!("{base}.bak-{stamp}-{n}")))).find(|p| !p.exists())?;
    match std::fs::copy(path, &backup) {
        Ok(_) => Some(backup),
        Err(e) => {
            tracing::warn!("couldn't keep a copy of {}: {e}", path.display());
            None
        }
    }
}

/// A map that skips an entry whose key or value this version doesn't know (a typo, or an agent or
/// mode from another version) instead of refusing the whole file.
pub(crate) fn lenient_map<'de, D, K, V>(deserializer: D) -> Result<BTreeMap<K, V>, D::Error>
where
    D: serde::Deserializer<'de>,
    K: Deserialize<'de> + Ord,
    V: Deserialize<'de>,
{
    struct Entries<K, V>(std::marker::PhantomData<(K, V)>);

    impl<'de, K: Deserialize<'de> + Ord, V: Deserialize<'de>> serde::de::Visitor<'de> for Entries<K, V> {
        type Value = BTreeMap<K, V>;

        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a table")
        }

        fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut out = BTreeMap::new();
            while let Some(Lenient(key)) = map.next_key::<Lenient<K>>()? {
                // The value is read either way, to get past it.
                let value = map.next_value::<Lenient<V>>()?.0;
                if let (Some(key), Some(value)) = (key, value) {
                    out.insert(key, value);
                }
            }
            Ok(out)
        }
    }

    deserializer.deserialize_map(Entries(std::marker::PhantomData))
}

/// Reads a `T`, or nothing when the text doesn't fit.
struct Lenient<T>(Option<T>);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Lenient<T> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(Lenient(T::deserialize(deserializer).ok()))
    }
}

/// The entries of the maps keyed by agent that the file has and `settings` doesn't (see
/// [`lenient_map`]), as `map.entry`.
fn skipped_entries(table: &toml::Table, settings: &Settings) -> Vec<String> {
    fn known<K: Serialize, V>(map: &BTreeMap<K, V>) -> Vec<String> {
        map.keys().filter_map(|k| serde_json::to_value(k).ok()?.as_str().map(String::from)).collect()
    }
    let maps = [
        ("last_modes", known(&settings.last_modes)),
        ("agents", known(&settings.agents)),
        ("last_models", known(&settings.last_models)),
        ("last_efforts", known(&settings.last_efforts)),
        ("last_contexts", known(&settings.last_contexts)),
        ("notifications", known(&settings.notifications.chosen)),
    ];
    let mut skipped = vec![];
    for (name, known) in maps {
        if let Some(toml::Value::Table(entries)) = table.get(name) {
            skipped.extend(entries.keys().filter(|k| !known.contains(k)).map(|k| format!("{name}.{k}")));
        }
    }
    skipped
}

/// Write via temp file + rename so a crash never leaves a half-written file.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// [`write_atomic`] for a file with secrets: only this user can read it.
pub fn write_private(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    use std::io::Write as _;
    let tmp = path.with_extension("tmp");
    // One left behind may be open to others.
    let _ = std::fs::remove_file(&tmp);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options.open(&tmp)?.write_all(bytes)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_branches_are_yours_to_set() {
        // Older files have none of it: the defaults apply, and the check is on.
        let old: Settings = toml::from_str("theme = \"dark\"").unwrap();
        assert!(old.warn_off_base_branch);
        assert!(old.base_branches.contains(&"main".to_string()));
        // Any names, any order; empty means never ask.
        let mine: Settings = toml::from_str("base_branches = [\"trunk\", \"release/next\"]\nwarn_off_base_branch = true").unwrap();
        assert_eq!(mine.base_branches, vec!["trunk", "release/next"]);
        let none: Settings = toml::from_str("base_branches = []").unwrap();
        assert!(none.base_branches.is_empty());
    }

    #[test]
    fn chats_keep_running_unless_told_not_to() {
        let old: Settings = toml::from_str("theme = \"dark\"").unwrap();
        assert!(old.keep_chats_running);
        let off: Settings = toml::from_str("keep_chats_running = false").unwrap();
        assert!(!off.keep_chats_running);
    }

    #[test]
    fn worktrees_are_off_unless_asked_for() {
        let old: Settings = toml::from_str("theme = \"dark\"").unwrap();
        assert!(!old.worktree_by_default);
        let on: Settings = toml::from_str("worktree_by_default = true").unwrap();
        assert!(on.worktree_by_default);
    }

    #[test]
    fn appearance_round_trips_and_old_bar_settings_are_ignored() {
        let mut s = Settings::default();
        s.appearance.accent = Accent::Custom;
        s.appearance.custom_accent = Some("#12ab34".into());
        s.appearance.sidebar_side = Side::Right;
        let text = toml::to_string(&s).unwrap();
        let back: Settings = toml::from_str(&text).unwrap();
        assert_eq!(back.appearance, s.appearance);
        assert_eq!(back.appearance.accent_hex(true), 0x12AB34);
        // Settings from the version with a separate bar still load.
        let old = text.replace("[appearance]", "[appearance]\nbar_position = \"bottom\"\nbar_items = [\"brand\"]");
        let back: Settings = toml::from_str(&old).unwrap();
        assert_eq!(back.appearance, s.appearance);
        // Older files without the section get the defaults.
        let old: Settings = toml::from_str("theme = \"dark\"").unwrap();
        assert_eq!(old.appearance, Appearance::default());
        assert_eq!(parse_hex_color("#87f"), Some(0x8877FF));
        assert_eq!(parse_hex_color("nope"), None);
    }

    #[test]
    fn the_side_panel_keeps_the_width_it_was_dragged_to() {
        let mut s = Settings::default();
        assert_eq!(s.appearance.side_share(0.52), 0.52);
        s.appearance.side_panel = Some(0.4);
        let back: Settings = toml::from_str(&toml::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.appearance.side_share(0.52), 0.4);
        // A hand-edited file can't push either side off the screen.
        for (set, want) in [(7., 0.9), (-1., 0.1), (f32::NAN, 0.52)] {
            s.appearance.side_panel = Some(set);
            assert_eq!(s.appearance.side_share(0.52), want);
        }
    }

    #[test]
    fn remembered_selection_wins_when_enabled() {
        let mut s = Settings { default_agent: Some(AgentKind::Copilot), ..Settings::default() };
        assert!(s.record_selection(AgentKind::ClaudeCode, Some("opus")));
        assert_eq!(s.preferred_agent(), Some(AgentKind::ClaudeCode));
        assert_eq!(s.preferred_model(AgentKind::ClaudeCode).as_deref(), Some("opus"));
        // Recording the same thing again is not a change.
        assert!(!s.record_selection(AgentKind::ClaudeCode, Some("opus")));
    }

    #[test]
    fn fixed_defaults_apply_when_remembering_is_off() {
        let mut s = Settings { remember_last_selection: false, default_agent: Some(AgentKind::Hermes), ..Settings::default() };
        s.agents.entry(AgentKind::Hermes).or_default().default_model = Some("anthropic:claude-sonnet-5".into());
        assert!(!s.record_selection(AgentKind::ClaudeCode, Some("opus")));
        assert_eq!(s.preferred_agent(), Some(AgentKind::Hermes));
        assert_eq!(s.preferred_model(AgentKind::Hermes).as_deref(), Some("anthropic:claude-sonnet-5"));
    }

    #[test]
    fn remembered_options_are_per_agent_and_clearable() {
        let mut s = Settings::default();
        assert!(s.record_options(AgentKind::Copilot, Some("high"), Some("long_context")));
        assert!(!s.record_options(AgentKind::Copilot, Some("high"), Some("long_context")));
        assert_eq!(s.preferred_effort(AgentKind::Copilot).as_deref(), Some("high"));
        assert_eq!(s.preferred_context(AgentKind::Copilot).as_deref(), Some("long_context"));
        assert_eq!(s.preferred_effort(AgentKind::ClaudeCode), None);
        assert!(s.record_options(AgentKind::Copilot, None, None));
        assert_eq!(s.preferred_effort(AgentKind::Copilot), None);
    }

    #[test]
    fn old_funnel_setting_becomes_tailscale() {
        let remote: RemoteSettings = toml::from_str(
            "enabled = true\nbind = \"127.0.0.1\"\nport = 7878\ntoken = \"t\"\ntunnel = \"tailscale_funnel\"",
        )
        .unwrap();
        assert_eq!(remote.tunnel, TunnelKind::Tailscale);
    }

    #[test]
    fn settings_roundtrip_through_toml() {
        let mut s = Settings::default();
        s.record_selection(AgentKind::Codex, Some("gpt-6-sol"));
        let back: Settings = toml::from_str(&toml::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.last_models.get(&AgentKind::Codex).map(String::as_str), Some("gpt-6-sol"));
    }

    #[test]
    fn default_mode_falls_back_per_agent() {
        assert_eq!(PermissionMode::Auto.for_agent(AgentKind::ClaudeCode), PermissionMode::Auto);
        assert_eq!(PermissionMode::Auto.for_agent(AgentKind::Hermes), PermissionMode::AcceptEdits);
        assert_eq!(PermissionMode::Plan.for_agent(AgentKind::Codex), PermissionMode::ReadOnly);
        assert_eq!(PermissionMode::AcceptEdits.for_agent(AgentKind::Copilot), PermissionMode::Ask);
        assert_eq!(PermissionMode::AllowAll.for_agent(AgentKind::OpenCode), PermissionMode::Ask);
    }

    #[test]
    fn new_chats_start_in_the_remembered_mode() {
        let mut s = Settings::default();
        // Off by default: older settings files behave as before.
        let old: Settings = toml::from_str("default_mode = \"plan\"").unwrap();
        assert!(!old.remember_permission_mode && old.last_modes.is_empty());
        assert_eq!(old.new_chat_mode(AgentKind::ClaudeCode), PermissionMode::Plan);
        assert_eq!(old.new_chat_mode(AgentKind::Hermes), PermissionMode::Ask);

        assert!(!s.record_mode(AgentKind::Copilot, PermissionMode::Plan), "not remembering yet");
        assert_eq!(s.new_chat_mode(AgentKind::Copilot), PermissionMode::Ask);

        s.remember_permission_mode = true;
        assert!(s.record_mode(AgentKind::Copilot, PermissionMode::Plan));
        assert!(!s.record_mode(AgentKind::Copilot, PermissionMode::Plan), "unchanged");
        assert!(s.record_mode(AgentKind::ClaudeCode, PermissionMode::AcceptEdits));
        // Each agent keeps its own.
        assert_eq!(s.new_chat_mode(AgentKind::Copilot), PermissionMode::Plan);
        assert_eq!(s.new_chat_mode(AgentKind::ClaudeCode), PermissionMode::AcceptEdits);
        assert_eq!(s.new_chat_mode(AgentKind::Hermes), PermissionMode::Ask);
        // Modes that approve everything aren't carried into the next chat.
        assert!(!s.record_mode(AgentKind::ClaudeCode, PermissionMode::AllowAll));
        assert_eq!(s.new_chat_mode(AgentKind::ClaudeCode), PermissionMode::AcceptEdits);
        // A stored mode its agent no longer has maps to the nearest one.
        s.last_modes.insert(AgentKind::OpenCode, PermissionMode::AllowAll);
        assert_eq!(s.new_chat_mode(AgentKind::OpenCode), PermissionMode::Ask);
        // Switched off, the agent's own default applies again.
        s.remember_permission_mode = false;
        s.agents.entry(AgentKind::Copilot).or_default().default_mode = Some(PermissionMode::Auto);
        assert_eq!(s.new_chat_mode(AgentKind::Copilot), PermissionMode::Auto);
        let back: Settings = toml::from_str(&toml::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.last_modes.get(&AgentKind::Copilot), Some(&PermissionMode::Plan));
    }

    #[test]
    fn a_remembered_mode_that_approves_everything_is_never_a_start_mode() {
        // Recording refuses them; a file edited by hand (or by another version) may still hold one.
        let mut s = Settings { remember_permission_mode: true, ..Settings::default() };
        s.last_modes.insert(AgentKind::ClaudeCode, PermissionMode::AllowAll);
        s.last_modes.insert(AgentKind::Copilot, PermissionMode::Autopilot);
        s.last_modes.insert(AgentKind::Hermes, PermissionMode::AcceptEdits);
        assert_eq!(s.new_chat_mode(AgentKind::ClaudeCode), PermissionMode::Ask);
        assert_eq!(s.new_chat_mode(AgentKind::Copilot), PermissionMode::Ask);
        assert_eq!(s.new_chat_mode(AgentKind::Hermes), PermissionMode::AcceptEdits);
        // The agent's own configured default is what takes its place.
        s.default_mode = PermissionMode::Plan;
        assert_eq!(s.new_chat_mode(AgentKind::ClaudeCode), PermissionMode::Plan);
        assert_eq!(s.new_chat_modes()[&AgentKind::Copilot], PermissionMode::Plan);
    }

    #[test]
    fn the_old_notify_switch_moves_to_the_new_choices() {
        use crate::{NotifyKind, NotifyPrefs, NotifyStyle};
        let (on, dropped) = Settings::parse("notify_needs_input = true\n");
        assert_eq!((on.notifications, dropped.len()), (NotifyPrefs::default(), 0));
        let (off, _) = Settings::parse("notify_needs_input = false\n");
        assert!(!off.notifications.any_on());
        let text = toml::to_string_pretty(&off).unwrap();
        assert!(!text.contains("notify_needs_input"));
        assert_eq!(Settings::parse(&text).0.notifications, off.notifications);
        let (new, dropped) = Settings::parse("[notifications]\nfinished = \"notify\"\nmoon_phase = \"ring\"\n");
        assert_eq!(new.notifications.style(NotifyKind::Finished), NotifyStyle::Notify);
        assert_eq!(dropped, ["notifications.moon_phase"]);
    }

    #[test]
    fn an_unknown_agent_or_mode_in_a_map_is_skipped_not_fatal() {
        let text = "theme = \"light\"\n[last_modes]\nopencode = \"plan\"\nclaude_code = \"plan\"\ncopilot = \"bogus\"\n[last_models]\ncodex = \"gpt\"\nnope = \"x\"\n[agents.hermes]\ndefault_mode = \"plan\"\n[agents.nobody]\ndefault_mode = \"plan\"\n";
        assert!(toml::from_str::<Settings>(text).is_ok());
        let (s, dropped) = Settings::parse(text);
        assert_eq!(s.theme, ThemePreference::Light);
        assert_eq!(s.last_modes.len(), 1);
        assert_eq!(s.last_modes.get(&AgentKind::ClaudeCode), Some(&PermissionMode::Plan));
        assert_eq!(s.last_models.get(&AgentKind::Codex).map(String::as_str), Some("gpt"));
        assert!(s.agents.contains_key(&AgentKind::Hermes) && s.agents.len() == 1);
        let mut dropped = dropped;
        dropped.sort();
        assert_eq!(dropped, ["agents.nobody", "last_models.nope", "last_modes.copilot", "last_modes.opencode"]);
    }

    #[test]
    fn a_bad_key_resets_only_itself() {
        let (s, dropped) = Settings::parse("theme = \"purple\"\nscan_depth = 7\n[appearance]\naccent = \"nope\"\n");
        assert_eq!(s.scan_depth, 7);
        assert_eq!(s.theme, Settings::default().theme);
        assert_eq!(dropped, ["appearance", "theme"]);
        let (s, dropped) = Settings::parse("theme = ");
        assert_eq!(s, Settings::default());
        assert!(dropped[0].starts_with("the whole file"));
        assert!(Settings::parse("scan_depth = 2\n").1.is_empty());
    }
}
