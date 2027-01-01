//! The run-settings chip: agent, model, reasoning effort and context window behind one button,
//! shared by the new-chat box and a chat's composer.

use super::kit::*;
use super::tokens::{self, sz};
use gpui_kit::component::{
    h_flex,
    button::{Button, ButtonVariants as _},
    menu::DropdownMenu as _,
    popover::Popover,
    tooltip::Tooltip,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use mothr_core::{AgentInstall, AgentKind, ChoiceInfo, ModelInfo, PermissionMode, effort_label, model_name};
use std::rc::Rc;

/// What `model` can be set to; shared with the phone app through mothr-client.
pub use mothr_core::model_settings as settings_for;

/// Applies one [`Pick`] to whatever owns the chip.
/// What a picked setting does.
pub type OnPick = Rc<dyn Fn(Pick, &mut Window, &mut App)>;

/// Everything the run-settings chip shows and lets you change.
#[derive(Clone)]
pub struct RunSettings {
    /// Agents to choose from; empty when the agent is fixed (a running chat).
    pub agents: Vec<AgentInstall>,
    pub agent: Option<AgentKind>,
    pub models: Vec<ModelInfo>,
    pub model: Option<String>,
    pub efforts: Vec<String>,
    pub effort: Option<String>,
    pub contexts: Vec<ChoiceInfo>,
    pub context: Option<String>,
    /// New chats can go back to the agent's default; a running chat can't unset a value.
    pub allow_default: bool,
    /// Short on room: a running chat names just the model; the tooltip has the rest.
    pub compact: bool,
}

/// One change made in the run-settings popover. `None` means the agent's own default.
#[derive(Clone)]
pub enum Pick {
    Agent(AgentKind),
    Model(Option<String>),
    Effort(Option<String>),
    Context(Option<String>),
}

impl RunSettings {
    fn model_name(&self) -> Option<String> {
        Some(model_name(&self.models, self.model.as_ref()?))
    }

    fn context_label(&self) -> Option<String> {
        let c = self.context.as_ref()?;
        Some(self.contexts.iter().find(|x| &x.id == c).map(|x| x.label.clone()).unwrap_or_else(|| c.clone()))
    }

    /// "High", plus the context window when one is picked.
    fn detail(&self) -> String {
        let parts: Vec<String> = self.effort.iter().map(|e| effort_label(e)).chain(self.context_label()).collect();
        parts.join(" · ")
    }

    /// "Claude Code · Opus 5.5 · High", plus the context window when one is picked.
    pub fn summary(&self) -> String {
        let mut parts: Vec<String> = vec![];
        if !self.agents.is_empty() {
            parts.push(self.agent.map(|k| k.display_name().to_string()).unwrap_or_else(|| "No agent".into()));
        }
        match self.model_name() {
            Some(m) => parts.push(m),
            None if self.agents.is_empty() => parts.push("Default model".into()),
            None => {}
        }
        parts.extend(Some(self.detail()).filter(|d| !d.is_empty()));
        parts.join(" · ")
    }
}

/// The chip and its popover, which opens above it (it sits in a composer). `set` gets each
/// change; the popover stays open so several settings can be changed in one go.
pub fn run_settings<T: 'static>(
    id: &'static str,
    s: RunSettings,
    weak: WeakEntity<T>,
    set: impl Fn(&mut T, Pick, &mut Window, &mut Context<T>) + Clone + 'static,
    cx: &App,
) -> AnyElement {
    let pal = tokens::p(cx);
    let trigger = Button::new(id).ghost().tappable().dropdown_caret(true).map(|b| match (s.agents.is_empty(), s.agent) {
        // A new chat also picks the agent, so its logo leads.
        (false, Some(k)) => b.icon(agent_logo(k)).label(s.summary()).tooltip("Agent, model and reasoning"),
        (false, None) => b.icon(icon("brain")).label(s.summary()).tooltip("Agent, model and reasoning"),
        // A running chat names its model, with the settings it runs with set back.
        (true, _) => {
            let detail = Some(s.detail()).filter(|d| !d.is_empty() && !s.compact);
            b.child(
                h_flex()
                    .gap(sz(6.))
                    .items_center()
                    .child(s.model_name().unwrap_or_else(|| "Default model".into()))
                    .when_some(detail, |d, detail| d.child(div().text_color(pal.text_faint).child(detail))),
            )
            .tooltip(if s.compact { s.summary() } else { "Model and reasoning".to_string() })
        }
    });
    let s = Rc::new(s);
    let pick: OnPick = Rc::new(move |p, window, cx| {
        if let Some(e) = weak.upgrade() {
            e.update(cx, |t, cx| set(t, p, window, cx));
        }
    });
    Popover::new(SharedString::from(format!("{id}-popover")))
        .anchor(Anchor::BottomRight)
        .trigger(trigger)
        .content(move |_, window, cx| panel(&s, &pick, window, cx))
        .into_any_element()
}

fn panel(s: &RunSettings, pick: &OnPick, window: &Window, cx: &App) -> AnyElement {
    let pal = tokens::p(cx);
    let room = window.viewport_size();
    // On a phone the columns go under each other.
    let narrow = room.width < sz(500.);
    let with_agents = !s.agents.is_empty();

    let agents = with_agents.then(|| {
        let mut col = if narrow { h_flex().flex_wrap().gap(sz(4.)) } else { v_flex().w(sz(176.)).flex_none().gap(sz(1.)).child(section("Agent", &pal)) };
        for a in s.agents.iter().filter(|a| a.available()) {
            let kind = a.kind;
            let p = pick.clone();
            col = col.child(
                row(SharedString::from(format!("rs-agent-{}", kind.display_name())), Some(agent_logo(kind)), kind.display_name(), s.agent == Some(kind), &pal)
                    .when(narrow && s.agent == Some(kind), |d| d.bg(pal.surface_hover))
                    .on_click(move |_, window, cx| p(Pick::Agent(kind), window, cx)),
            );
        }
        col
    });

    let mut models = v_flex().id("rs-models").flex_1().min_w_0().max_h(if narrow { sz(264.).min(room.height * 0.3) } else { sz(264.) }).overflow_y_scroll().gap(sz(1.));
    if s.allow_default {
        let p = pick.clone();
        models = models.child(row("rs-model-default", None, "Agent default", s.model.is_none(), &pal).on_click(move |_, window, cx| p(Pick::Model(None), window, cx)));
    }
    for m in &s.models {
        let p = pick.clone();
        let id = m.id.clone();
        let tip = m.description.clone();
        models = models.child(
            row(SharedString::from(format!("rs-model-{}", m.id)), None, model_name(&s.models, &m.id), s.model.as_deref() == Some(m.id.as_str()), &pal)
                .when_some(tip, |r, tip| r.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx)))
                .on_click(move |_, window, cx| p(Pick::Model(Some(id.clone())), window, cx)),
        );
    }
    if s.models.is_empty() {
        models = models.child(div().px(sz(8.)).py(sz(6.)).text_size(sz(tokens::text::SM)).text_color(pal.text_faint).child("Loading models…"));
    }
    let models = v_flex().when(!narrow, |d| d.flex_1()).min_w_0().gap(sz(1.)).child(section("Model", &pal)).child(models);

    let line = if narrow { div().h(px(1.)).w_full() } else { div().w(px(1.)).self_stretch() };
    let top = if narrow { v_flex() } else { h_flex().items_start() }.gap(sz(8.)).when_some(agents, |d, a| d.child(a).child(line.bg(pal.border))).child(models);

    let mut knobs = v_flex().gap(sz(8.));
    if !s.efforts.is_empty() {
        let mut opts: Vec<(Option<String>, String)> = vec![];
        if s.allow_default {
            opts.push((None, "Default".into()));
        }
        opts.extend(s.efforts.iter().map(|e| (Some(e.clone()), short_effort(e))));
        knobs = knobs.child(knob("Reasoning", "rs-effort", opts, s.effort.clone(), pick, Pick::Effort, &pal));
    }
    if !s.contexts.is_empty() {
        let mut opts: Vec<(Option<String>, String)> = vec![];
        if s.allow_default {
            opts.push((None, "Default".into()));
        }
        opts.extend(s.contexts.iter().map(|c| (Some(c.id.clone()), c.label.clone())));
        knobs = knobs.child(knob("Context", "rs-context", opts, s.context.clone(), pick, Pick::Context, &pal));
    }
    let has_knobs = !s.efforts.is_empty() || !s.contexts.is_empty();

    v_flex()
        .w(sz(if with_agents { 468. } else { 360. }).min(room.width - sz(44.)))
        .gap(sz(10.))
        .child(top)
        .when(has_knobs, |d| d.child(div().h(px(1.)).bg(pal.border)).child(knobs))
        .into_any_element()
}

/// Small heading over a column of the popover.
pub fn section(label: &'static str, pal: &tokens::Palette) -> Div {
    div().px(sz(8.)).pb(sz(4.)).text_size(tokens::note()).font_weight(FontWeight::MEDIUM).text_color(pal.text_faint).child(label)
}

/// One choice in a column: a check marks the current one.
fn row(id: impl Into<ElementId>, lead: Option<gpui_kit::component::Icon>, label: impl Into<SharedString>, selected: bool, pal: &tokens::Palette) -> Stateful<Div> {
    let pal = *pal;
    h_flex()
        .id(id)
        .flex_none()
        .h(sz(if tokens::touch() { 40. } else { 30. }))
        .px(sz(8.))
        .gap(sz(8.))
        .items_center()
        .rounded(sz(tokens::radius::MD))
        .text_size(sz(tokens::text::BASE))
        .cursor_pointer()
        .hover(move |d| d.bg(pal.surface_hover))
        .when(selected, |d| d.text_color(pal.text).font_weight(FontWeight::MEDIUM))
        .when(!selected, |d| d.text_color(pal.text_muted))
        .when_some(lead, |d, i| d.child(i.size(sz(15.))))
        .child(div().flex_1().min_w_0().truncate().child(label.into()))
        .child(div().flex_none().w(sz(14.)).when(selected, |d| d.child(icon("check").size(sz(14.)).text_color(pal.brand))))
}

/// A labelled segmented control for one setting.
fn knob(
    label: &'static str,
    id: &'static str,
    opts: Vec<(Option<String>, String)>,
    current: Option<String>,
    pick: &OnPick,
    wrap: fn(Option<String>) -> Pick,
    pal: &tokens::Palette,
) -> Div {
    let mut track = segment_track(pal);
    for (i, (value, text)) in opts.into_iter().enumerate() {
        let p = pick.clone();
        let active = value == current;
        track = track.child(segment(SharedString::from(format!("{id}-{i}")), text, active, pal).on_click(move |_, window, cx| p(wrap(value.clone()), window, cx)));
    }
    if tokens::touch() {
        let track = div().id(id).w_full().overflow_x_scroll().child(h_flex().child(track));
        return v_flex().w_full().px(sz(8.)).gap(sz(5.)).child(div().text_size(sz(tokens::text::SM)).text_color(pal.text_muted).child(label)).child(track);
    }
    h_flex()
        .px(sz(8.))
        .gap(sz(12.))
        .items_center()
        .child(div().w(sz(72.)).flex_none().text_size(sz(tokens::text::SM)).text_color(pal.text_muted).child(label))
        .child(track)
}

/// Effort names short enough for a segment.
fn short_effort(e: &str) -> String {
    match e {
        "xhigh" => "X-high".into(),
        "medium" => "Med".into(),
        "minimal" => "Min".into(),
        other => effort_label(other),
    }
}

#[cfg(target_os = "macos")]
pub const EDITOR_KEYS: &str = "⌘⇧E";
#[cfg(not(target_os = "macos"))]
pub const EDITOR_KEYS: &str = "Ctrl+Shift+E";

/// Button that picks one of the detected agents.
pub fn agent_menu<T: 'static>(
    id: &'static str,
    agents: Vec<AgentInstall>,
    current: Option<AgentKind>,
    weak: WeakEntity<T>,
    set: impl Fn(&mut T, AgentKind, &mut Context<T>) + Clone + 'static,
) -> impl IntoElement {
    Button::new(id)
        .ghost()
        .when_some(current, |b, k| b.icon(agent_logo(k)))
        .label(current.map(|k| k.display_name()).unwrap_or("No agent"))
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, _| {
            menu = menu.label("Agent");
            for a in &agents {
                let weak = weak.clone();
                let set = set.clone();
                let kind = a.kind;
                let note = if a.available() { a.version.clone().map(|v| format!("  v{v}")).unwrap_or_default() } else { "  — not installed".into() };
                menu = menu.item(
                    super::menus::item(format!("{}{}", kind.display_name(), note))
                        .icon(agent_logo(kind))
                        .checked(current == Some(kind))
                        .disabled(!a.available())
                        .on_click(move |_, _, cx| {
                            if let Some(e) = weak.upgrade() {
                                e.update(cx, |t, cx| set(t, kind, cx));
                            }
                        }),
                );
            }
            menu
        })
}

/// Permission-mode picker. In a composer it is a quiet chip (`chip`: no caret, and the mode's
/// description as its tooltip); in Settings it reads as a form control.
pub fn mode_menu<T: 'static>(
    id: impl Into<ElementId>,
    agent: AgentKind,
    modes: Vec<PermissionMode>,
    mode: PermissionMode,
    chip: Option<String>,
    weak: WeakEntity<T>,
    set: impl Fn(&mut T, PermissionMode, &mut Window, &mut Context<T>) + Clone + 'static,
) -> impl IntoElement {
    let danger = mode.is_dangerous();
    Button::new(id)
        .ghost()
        .tappable()
        .icon(glyph(mode_icon(mode)))
        .label(agent.mode_label(mode))
        .map(|b| match &chip {
            Some(tip) => b.tooltip(tip.clone()),
            None => b.dropdown_caret(true),
        })
        .when(danger, |b| b.text_color(hex(0xEF4444)))
        .dropdown_menu(move |mut menu, _, _| {
            menu = menu.label("Permissions");
            for m in &modes {
                let m = *m;
                let spec = agent.mode_spec(m);
                let weak = weak.clone();
                let set = set.clone();
                menu = menu.item(
                    super::menus::item_with(spec.label, spec.description, m == mode)
                        .icon(icon(mode_icon(m)))
                        .checked(m == mode)
                        .on_click(move |_, window, cx| {
                            if let Some(e) = weak.upgrade() {
                                e.update(cx, |t, cx| set(t, m, window, cx));
                            }
                        }),
                );
            }
            menu
        })
}

/// The tooltip of a mode picker: what `agent` calls the mode, and what it does.
pub fn mode_tip(agent: AgentKind, mode: PermissionMode) -> String {
    let spec = agent.mode_spec(mode);
    format!("{} — {}", spec.label, spec.description)
}

pub fn mode_icon(m: PermissionMode) -> &'static str {
    match m {
        PermissionMode::Ask => "shield-check",
        PermissionMode::AcceptEdits => "file-pen",
        PermissionMode::Auto => "zap",
        PermissionMode::Plan => "map",
        PermissionMode::AllowAll => "shield-alert",
        PermissionMode::Autopilot => "plane",
        PermissionMode::DontAsk => "file-check",
        PermissionMode::ReadOnly => "eye",
    }
}
