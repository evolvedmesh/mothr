//! The box a chat is written in: text, files, commits, slash commands, how the agent runs, and
//! what happens to a message while the agent is busy (steer, queue, send now).

use super::commit_ref::{self, CommitRef};
use super::host::HostRef;
use super::kit::*;
use super::menus;
use super::message::{file_chip, image_view, is_image};
use super::options::{EDITOR_KEYS, Pick, RunSettings, mode_menu, mode_tip, run_settings, settings_for};
use super::tokens::{self, sz};
use gpui_kit::component::{
    Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{InputEvent, Textarea, TextareaState},
    progress::ProgressCircle,
    spinner::Spinner,
    tooltip::Tooltip,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use mothr_core::*;
use std::path::PathBuf;

pub enum ComposerEvent {
    Sent,
    /// An edit of a sent message began or ended ([`Composer::editing`]).
    Editing,
    /// Pick files, then hand them to [`Composer::attach`].
    Attach,
    /// Write the message full screen.
    OpenEditor,
}

impl EventEmitter<ComposerEvent> for Composer {}

pub struct Composer {
    id: SessionId,
    host: HostRef,
    input: Entity<TextareaState>,
    attachments: Vec<PathBuf>,
    /// Files on their way to the chat's computer; sending waits for them.
    uploading: usize,
    /// Commits dragged in from the git graph, sent with the next message.
    commit_refs: Vec<CommitRef>,
    /// The user message being edited (edit & resend).
    editing: Option<EntryId>,
    /// Highlighted row in the slash-command menu.
    slash_sel: usize,
    /// The placeholder currently set (it explains Enter, which depends on the state), as (a turn
    /// is running, the chat has ended).
    placeholder_state: Option<(bool, bool)>,
    /// Short on room: buttons lose their labels.
    compact: bool,
    editor_allowed: bool,
    _subs: Vec<Subscription>,
}

/// How full the context window is, as a small ring, with Copilot's credits beside it.
pub fn context_gauge(meta: &SessionMeta, compact: bool, cx: &App) -> Option<AnyElement> {
    let pal = tokens::p(cx);
    let ctx = meta.context;
    if ctx.used_tokens == 0 && ctx.credits.is_none() {
        return None;
    }
    let f = ctx.fraction();
    let level = UsageLevel::from_fraction(f);
    let credits = ctx.credits.filter(|_| !compact);
    let share = if ctx.window_tokens > 0 {
        format!("{:.0}%", f * 100.0)
    } else {
        format_tokens(ctx.used_tokens)
    };
    let mut tip = format!(
        "Context window: {} of {} tokens",
        format_tokens(if ctx.window_tokens > 0 { ctx.used_tokens.min(ctx.window_tokens) } else { ctx.used_tokens }),
        if ctx.window_tokens > 0 { format_tokens(ctx.window_tokens) } else { "?".into() },
    );
    if let Some(c) = ctx.cost_usd {
        tip.push_str(&format!(" · session cost ${c:.2}"));
    }
    if let Some(c) = ctx.credits {
        tip.push_str(&format!(" · {} used", format_credits(c)));
    }
    Some(
        h_flex()
            .id("ctx-gauge")
            .flex_none()
            .h(sz(30.))
            .px(sz(8.))
            .gap(sz(6.))
            .items_center()
            .rounded(sz(tokens::radius::MD))
            .text_size(sz(tokens::text::SM))
            .text_color(pal.text_muted)
            .hover(|d| d.bg(pal.surface_hover))
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            // Short on room, the ring says it and the tooltip has the numbers.
            .when(ctx.used_tokens > 0 || compact, |d| {
                d.child(ProgressCircle::new("ctx-ring").value(f * 100.0).color(level_color(level, cx)).size(sz(14.)))
            })
            .when(ctx.used_tokens > 0 && !compact, |d| d.child(share))
            .when_some(credits, |d, c| d.child(div().text_color(pal.text_faint).child(format_credits(c))))
            .into_any_element(),
    )
}

/// The model, reasoning and context-window picker, once the agent has listed its models.
pub fn model_picker<T: 'static>(host: &HostRef, s: &SessionState, compact: bool, cx: &mut Context<T>) -> Option<AnyElement> {
    if s.models.is_empty() {
        return None;
    }
    let settings = settings_of(s, compact);
    let weak = cx.entity().downgrade();
    let (host, id) = (host.clone(), s.meta.id);
    Some(run_settings("chat-run", settings, weak, move |_: &mut T, pick, window, cx| apply_pick(&host, id, pick, window, cx), cx))
}

/// How a running chat runs, and what it can change to.
pub fn settings_of(s: &SessionState, compact: bool) -> RunSettings {
    let m = &s.meta;
    let (efforts, contexts) = settings_for(&s.models, m.model.as_deref());
    RunSettings {
        agents: vec![],
        agent: Some(m.agent),
        models: s.models.clone(),
        model: m.model.clone(),
        efforts,
        effort: m.effort.clone(),
        contexts,
        context: m.context_limit.clone(),
        allow_default: false,
        compact,
    }
}

/// A change of a running chat's settings.
pub fn apply_pick(host: &HostRef, id: SessionId, pick: Pick, window: &mut Window, cx: &mut App) {
    let Some(meta) = host.session(id, cx).map(|s| s.meta.clone()) else { return };
    let command = match &pick {
        Pick::Model(Some(model)) => SessionCommand::SetModel { model: model.clone() },
        Pick::Effort(Some(effort)) => SessionCommand::SetEffort { effort: effort.clone() },
        Pick::Context(Some(context)) => SessionCommand::SetContext { context: context.clone() },
        // A running chat can't go back to the agent's default or change agent.
        _ => return,
    };
    host.session_command(id, command, window, cx);
    host.picked(&meta, &pick, cx);
}

impl Composer {
    pub fn new(id: SessionId, host: HostRef, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| TextareaState::new(window, cx).auto_grow(1, if tokens::touch() { 6 } else { 10 }).submit_on_enter(!tokens::touch()).autocorrect(true).autocapitalize(Autocapitalize::Sentences).placeholder("Reply…"));
        let weak = cx.entity().downgrade();
        let subs = vec![
            cx.subscribe_in(&input, window, |this, _, ev: &InputEvent, window, cx| match ev {
                // Enter steers a running turn (or sends when idle); Shift+Enter inserts a newline and
                // Alt+Enter / Ctrl+Shift+Enter are handled in `on_keystroke`.
                InputEvent::PressEnter { shift: false, .. } if !tokens::touch() => {
                    let delivery = this.enter_delivery(cx);
                    this.send(delivery, window, cx)
                }
                InputEvent::Change => {
                    this.slash_sel = 0;
                    cx.notify();
                }
                _ => {}
            }),
            cx.intercept_keystrokes(move |ev, window, cx| {
                if let Some(this) = weak.upgrade() {
                    this.update(cx, |this, cx| this.on_keystroke(ev, window, cx));
                }
            }),
        ];
        Self {
            id,
            host,
            input,
            attachments: vec![],
            uploading: 0,
            commit_refs: vec![],
            editing: None,
            slash_sel: 0,
            placeholder_state: None,
            compact: false,
            editor_allowed: true,
            _subs: subs,
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |i, cx| i.focus(window, cx));
    }

    pub fn has_focus(&self, window: &Window, cx: &App) -> bool {
        self.input.read(cx).focus_handle(cx).is_focused(window)
    }

    pub fn text(&self, cx: &App) -> String {
        self.input.read(cx).value().to_string()
    }

    pub fn set_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let text = text.to_string();
        self.input.update(cx, |i, cx| i.set_value(text, window, cx));
        cx.notify();
    }

    /// Say less when the chat is narrow. Set by the view around, before it draws.
    pub fn set_compact(&mut self, compact: bool) {
        self.compact = compact;
    }

    /// Offer the full-screen editor or not (a view with no room for it).
    pub fn set_editor_allowed(&mut self, allowed: bool) {
        self.editor_allowed = allowed;
    }

    pub fn editor_allowed(&self) -> bool {
        self.editor_allowed
    }

    /// The message being changed, while one is.
    pub fn editing(&self) -> Option<&EntryId> {
        self.editing.as_ref()
    }

    /// How many files and commits go with the message.
    pub fn extras(&self) -> usize {
        self.attachments.len() + self.commit_refs.len()
    }

    /// Whether there is something to send.
    pub fn has_draft(&self, cx: &App) -> bool {
        !self.input.read(cx).value().trim().is_empty() || self.extras() > 0
    }

    /// The files going with the message.
    pub fn attachments(&self) -> &[PathBuf] {
        &self.attachments
    }

    pub fn unattach(&mut self, file: &std::path::Path, cx: &mut Context<Self>) {
        self.attachments.retain(|f| f != file);
        cx.notify();
    }

    /// The commits going with the message.
    pub fn commit_refs(&self) -> &[CommitRef] {
        &self.commit_refs
    }

    pub fn remove_commit(&mut self, r: &CommitRef, cx: &mut Context<Self>) {
        self.commit_refs.retain(|c| c != r);
        cx.notify();
    }

    /// Empty the message box, and stop editing a sent message.
    pub fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_edit(window, cx);
        self.attachments.clear();
        self.commit_refs.clear();
        self.input.update(cx, |i, cx| i.set_value("", window, cx));
        cx.notify();
    }

    pub fn attach(&mut self, files: Vec<PathBuf>, cx: &mut Context<Self>) {
        for file in files {
            if !self.attachments.contains(&file) {
                self.attachments.push(file);
            }
        }
        cx.notify();
    }

    /// `n` more files are on their way to the chat's computer (or have arrived, negative).
    pub fn uploading(&mut self, n: isize, cx: &mut Context<Self>) {
        self.uploading = self.uploading.saturating_add_signed(n);
        cx.notify();
    }

    /// Send what is written: as an edit of an earlier message while one is being edited.
    pub fn send(&mut self, delivery: Delivery, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.input.read(cx).value().trim().to_string();
        if self.uploading > 0 || (typed.is_empty() && self.attachments.is_empty() && self.commit_refs.is_empty()) {
            return;
        }
        let text = commit_ref::with_refs(&typed, &self.commit_refs);
        let (id, host) = (self.id, self.host.clone());
        if let Some(entry_id) = self.editing.take() {
            host.dispatch(AppCommand::EditMessage { id, entry_id, text }, window, cx);
        } else if host.send(id, text, self.attachments.clone(), delivery, window, cx) {
            self.attachments.clear();
        } else {
            return;
        }
        self.commit_refs.clear();
        self.input.update(cx, |i, cx| i.set_value("", window, cx));
        cx.emit(ComposerEvent::Sent);
        cx.notify();
    }

    /// Developer hook: commits waiting in the composer, as if dragged in.
    pub fn dev_commit_refs(&mut self, refs: Vec<CommitRef>, cx: &mut Context<Self>) {
        self.commit_refs = refs;
        cx.notify();
    }

    /// Put text in the composer and focus it (dev hooks, shortcuts).
    pub fn prefill(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let t = text.to_string();
        self.input.update(cx, |i, cx| {
            i.set_value(t, window, cx);
            i.focus(window, cx);
        });
        cx.notify();
    }

    /// Put a sent message back to change it and send it again.
    pub fn start_edit(&mut self, entry_id: EntryId, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.editing = Some(entry_id);
        cx.emit(ComposerEvent::Editing);
        self.input.update(cx, |i, cx| {
            i.set_value(text, window, cx);
            i.focus(window, cx);
        });
        cx.notify();
    }

    /// Adds `text` to the composer as a Markdown quote, to answer under it.
    pub fn quote(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.add_text(&menus::quote(text), "\n\n", window, cx);
    }

    /// Name a file of the chat in the message, after what is typed already.
    pub fn mention(&mut self, path: &std::path::Path, window: &mut Window, cx: &mut Context<Self>) {
        self.add_text(&format!("`{}` ", path.display()), " ", window, cx);
    }

    fn add_text(&mut self, text: &str, between: &str, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.input.read(cx).value().trim_end().to_string();
        let value = if typed.is_empty() { text.to_string() } else { format!("{typed}{between}{text}") };
        self.input.update(cx, |i, cx| {
            i.set_value(value, window, cx);
            i.focus(window, cx);
        });
        cx.notify();
    }

    pub fn cancel_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing.take().is_some() {
            cx.emit(ComposerEvent::Editing);
            self.input.update(cx, |i, cx| i.set_value("", window, cx));
            cx.notify();
        }
    }

    /// Slash commands matching what's typed (only while typing the command name).
    fn slash_matches(&self, cx: &App) -> Vec<CommandInfo> {
        let text = self.input.read(cx).value();
        let Some(query) = text.strip_prefix('/') else { return vec![] };
        if query.contains(char::is_whitespace) {
            return vec![];
        }
        let Some(session) = self.host.session(self.id, cx) else { return vec![] };
        // Until the agent reports its own commands, use the ones it had last time.
        let commands = if !session.commands.iter().any(|c| !c.skill) {
            self.host.known_commands(session.meta.agent, cx)
        } else {
            session.commands.clone()
        };
        rank_commands(&commands, query)
    }

    /// Start the message with a slash command.
    pub fn pick_slash(&mut self, cmd: &CommandInfo, window: &mut Window, cx: &mut Context<Self>) {
        let value = format!("/{} ", cmd.name);
        self.input.update(cx, |i, cx| i.set_value(value, window, cx));
        self.slash_sel = 0;
        cx.notify();
    }

    /// Keyboard handling for the slash menu and edit mode (runs before the text box).
    fn on_keystroke(&mut self, ev: &KeystrokeEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.input.read(cx).focus_handle(cx).is_focused(window) {
            return;
        }
        let k = &ev.keystroke;
        if k.key == "e" && k.modifiers.secondary(cx) && k.modifiers.shift && !k.modifiers.alt {
            if self.editor_allowed {
                cx.emit(ComposerEvent::OpenEditor);
            }
            cx.stop_propagation();
            return;
        }
        if k.key == "v" && k.modifiers.secondary(cx) && !k.modifiers.shift && !k.modifiers.alt {
            // A pasted screenshot / copied file becomes an attachment; text falls through to the box.
            let pasted = self.host.take_pasted(cx);
            if !pasted.is_empty() {
                self.attach(pasted, cx);
                cx.stop_propagation();
            }
            return;
        }
        if k.key == "enter" && self.editing.is_none() {
            let busy = self.is_busy(cx);
            let has_text = !self.input.read(cx).value().trim().is_empty() || !self.attachments.is_empty();
            let m = &k.modifiers;
            if m.alt && !m.shift && !m.secondary(cx) {
                // Alt+Enter stops a running turn and sends right away; when idle it just sends.
                if has_text {
                    let delivery = if busy { Delivery::Interrupt } else { self.enter_delivery(cx) };
                    self.send(delivery, window, cx);
                }
                cx.stop_propagation();
                return;
            }
            if busy && has_text && m.shift && m.secondary(cx) {
                // Ctrl+Shift+Enter queues. Plain Shift+Enter falls through to the textarea,
                // which inserts a newline.
                self.send(Delivery::Normal, window, cx);
                cx.stop_propagation();
                return;
            }
        }
        if k.modifiers.modified() {
            return;
        }
        let matches = self.slash_matches(cx);
        if matches.is_empty() {
            if k.key == "escape" && self.editing.is_some() {
                self.cancel_edit(window, cx);
                cx.stop_propagation();
            }
            return;
        }
        match k.key.as_str() {
            "up" => self.slash_sel = (self.slash_sel + matches.len() - 1) % matches.len(),
            "down" => self.slash_sel = (self.slash_sel + 1) % matches.len(),
            "tab" | "enter" => {
                let cmd = matches[self.slash_sel.min(matches.len() - 1)].clone();
                self.pick_slash(&cmd, window, cx);
            }
            "escape" => {
                self.input.update(cx, |i, cx| i.set_value("", window, cx));
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// The agent is mid-turn (or waiting on you), so a new message queues or steers.
    pub fn is_busy(&self, cx: &App) -> bool {
        self.host.session(self.id, cx).is_some_and(|s| matches!(s.meta.status, SessionStatus::Working | SessionStatus::NeedsInput | SessionStatus::Starting))
    }

    /// What plain Enter does: steer the running turn where the agent allows it, else queue.
    pub fn enter_delivery(&self, cx: &App) -> Delivery {
        let steer = self.host.session(self.id, cx).is_some_and(|s| s.meta.agent.supports_steering());
        if steer && self.is_busy(cx) { Delivery::Steer } else { Delivery::Normal }
    }
}

impl Render for Composer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(s) = self.host.session(self.id, cx).map(|s| SessionState { entries: vec![], meta: s.meta.clone(), models: s.models.clone(), modes: s.modes.clone(), commands: vec![] }) else {
            return div().into_any_element();
        };
        let pal = tokens::p(cx);
        let working = matches!(s.meta.status, SessionStatus::Working | SessionStatus::NeedsInput | SessionStatus::Starting);
        let ended = matches!(s.meta.status, SessionStatus::Ended | SessionStatus::Error(_));
        let compact = self.compact;
        let touch = tokens::touch();
        let context = context_gauge(&s.meta, compact, cx);
        let model_picker = model_picker(&self.host, &s, compact, cx);
        let weak = cx.entity().downgrade();
        let agent = s.meta.agent;
        let mode = s.meta.permission_mode;
        // Only what the chat's model can run (Claude's auto mode needs a model with it).
        let modes = if s.models.is_empty() {
            permission_modes(agent, &self.host.known_models(agent, s.meta.account.as_deref(), cx), s.meta.model.as_deref())
        } else {
            s.permission_modes()
        };
        let attachments = self.attachments.clone();
        let focused = self.input.read(cx).focus_handle(cx).is_focused(window);
        let has_draft = !self.input.read(cx).value().trim().is_empty() || !attachments.is_empty() || !self.commit_refs.is_empty();
        let matches = self.slash_matches(cx);
        let sel = self.slash_sel.min(matches.len().saturating_sub(1));
        let queue = s.meta.queue.clone();
        let editing = self.editing.is_some();
        let steer = agent.supports_steering();
        if self.placeholder_state != Some((working, ended)) {
            self.placeholder_state = Some((working, ended));
            // A phone's keyboard has no shortcuts to explain; its Enter starts a new line.
            let text = match (working, steer) {
                (true, true) if tokens::touch() => "Steer the agent…",
                (true, false) if tokens::touch() => "Queue a message…",
                _ if tokens::touch() && ended => "Reply to resume this chat…",
                _ if tokens::touch() => "Reply…",
                (true, true) => "Steer… (↵ steer · Alt↵ send now · Ctrl⇧↵ queue · ⇧↵ newline)",
                (true, false) => "Queue… (↵ queue · Alt↵ send now · ⇧↵ newline)",
                _ if ended => "Reply to resume this chat… (↵ to send, ⇧↵ for a newline)",
                _ => "Reply… (↵ to send, ⇧↵ for a newline)",
            };
            self.input.update(cx, |i, cx| i.set_placeholder(text, window, cx));
        }

        // Messages waiting for the current turn to end.
        let queue_view = (!queue.is_empty()).then(|| {
            let mut col = v_flex().gap(sz(4.)).mb_2();
            for q in &queue {
                let qid = q.id.clone();
                let qid2 = q.id.clone();
                let text = q.text.clone();
                col = col.child(
                    h_flex()
                        .gap_2()
                        .px(sz(12.))
                        .py(sz(8.))
                        .items_center()
                        .rounded(sz(tokens::radius::LG))
                        .bg(pal.surface_hover)
                        .border_1()
                        .border_color(pal.border)
                        .child(icon("clock").size(sz(14.)).text_color(pal.text_faint))
                        .child(div().flex_1().min_w_0().truncate().text_size(sz(tokens::text::BASE)).text_color(pal.text_muted).child(q.text.clone()))
                        .child(
                            Button::new(ElementId::Name(format!("q-now-{qid}").into()))
                                .ghost()
                                .small().tappable()
                                .label("Send now")
                                .tooltip("Interrupt the agent and send this now")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let (id, queue_id) = (this.id, qid.clone());
                                    this.host.dispatch(AppCommand::Dequeue { id, queue_id }, window, cx);
                                    this.host.session_command(this.id, SessionCommand::Prompt { text: text.clone(), attachments: vec![], delivery: Delivery::Interrupt }, window, cx);
                                })),
                        )
                        .child(
                            Button::new(ElementId::Name(format!("q-rm-{qid2}").into()))
                                .ghost()
                                .small().tappable()
                                .icon(icon("x"))
                                .tooltip("Remove from queue")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let (id, queue_id) = (this.id, qid2.clone());
                                    this.host.dispatch(AppCommand::Dequeue { id, queue_id }, window, cx);
                                })),
                        ),
                );
            }
            col
        });

        let slash_menu = (!matches.is_empty()).then(|| {
            let mut list = v_flex().p(sz(4.)).gap(sz(1.));
            for (i, c) in matches.iter().enumerate() {
                let active = i == sel;
                let cmd = c.clone();
                list = list.child(
                    h_flex()
                        .id(ElementId::Name(format!("slash-{}", c.name).into()))
                        .gap_3()
                        .px(sz(10.))
                        .py(sz(if touch { 12. } else { 7. }))
                        .rounded(sz(tokens::radius::MD))
                        .items_center()
                        .cursor_pointer()
                        .when(active, |d| d.bg(pal.surface_hover))
                        .hover(|d| d.bg(pal.surface_hover))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.pick_slash(&cmd, window, cx);
                            this.focus(window, cx);
                        }))
                        .child(div().flex_none().text_size(sz(tokens::text::BASE)).font_family(tokens::FONT_MONO).text_color(pal.text).child(format!("/{}", c.name)))
                        .when_some(c.hint.clone(), |d, h| d.child(div().flex_none().text_size(sz(tokens::text::SM)).text_color(pal.text_faint).child(h)))
                        .when(c.skill, |d| d.child(skill_tag(&pal)))
                        .child(div().flex_1().min_w_0().truncate().text_size(sz(tokens::text::SM)).text_color(pal.text_muted).child(c.description.clone().unwrap_or_default())),
                );
            }
            div()
                .absolute()
                .bottom_full()
                .left_0()
                .right_0()
                .mb_2()
                .rounded(sz(tokens::radius::LG))
                .border_1()
                .border_color(pal.border_strong)
                .bg(pal.raised)
                .shadow(tokens::shadow_lg(&pal))
                .child(list)
                .child(
                    h_flex()
                        .px(sz(12.))
                        .py(sz(6.))
                        .gap_3()
                        .border_t_1()
                        .border_color(pal.border)
                        .text_size(tokens::fine())
                        .text_color(pal.text_faint)
                        .when(!tokens::touch(), |d| d.child("↑↓ choose").child("Tab or Enter to insert").child("Esc to close"))
                        .when(tokens::touch(), |d| d.child("Tap a command to insert it")),
                )
        });

        let card = div()
            .relative()
            .w_full()
            .rounded(sz(if touch { 24. } else { tokens::radius::XL }))
            .border_1()
            .border_color(match (editing, focused) {
                (true, _) => pal.warning.opacity(0.6),
                // The keyboard says that a phone's field has the focus.
                _ if touch => pal.border_strong,
                (_, true) => pal.text_faint,
                _ => pal.border_strong,
            })
            .bg(if touch && pal.dark { pal.raised } else { pal.surface })
            .shadow(tokens::shadow_md(&pal))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                this.attach(paths.paths().to_vec(), cx);
            }))
            // A commit dragged from the git graph becomes a reference.
            .drag_over::<CommitRef>({
                let brand = pal.brand;
                move |s, _, _, _| s.border_color(brand).bg(brand.opacity(0.05))
            })
            .on_drop(cx.listener(|this, r: &CommitRef, window, cx| {
                if !commit_ref::contains(&this.commit_refs, r) {
                    this.commit_refs.push(r.clone());
                }
                this.focus(window, cx);
                cx.notify();
            }))
            .when_some(slash_menu, |d, m| d.child(m))
            .when(!self.commit_refs.is_empty(), |d| {
                let mut row = commit_ref::row().px_3().pt(sz(10.));
                for (i, r) in self.commit_refs.iter().enumerate() {
                    row = row.child(
                        commit_ref::card(r, ElementId::Name(format!("compose-commit-{i}").into()), &pal).child(
                            div()
                                .id(ElementId::Name(format!("rm-commit-{i}").into()))
                                .flex_none()
                                .ml(sz(2.))
                                .size(sz(18.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(sz(tokens::radius::SM))
                                .cursor_pointer()
                                .text_color(pal.text_faint)
                                .hover(move |d| d.bg(pal.surface).text_color(pal.text))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if i < this.commit_refs.len() {
                                        this.commit_refs.remove(i);
                                    }
                                    cx.notify();
                                }))
                                .child(icon("x").size(sz(12.))),
                        ),
                    );
                }
                d.child(row)
            })
            .when(editing, |d| {
                d.child(
                    h_flex()
                        .px(sz(14.))
                        .pt(sz(10.))
                        .gap_2()
                        .items_center()
                        .text_size(sz(tokens::text::SM))
                        .text_color(pal.warning)
                        .child(icon("pencil").size(sz(13.)))
                        .child(div().flex_1().child("Editing — the chat and any file changes rewind to this message, then it's sent again"))
                        .child(
                            Button::new("cancel-edit")
                                .ghost()
                                .small().tappable()
                                .label("Cancel")
                                .on_click(cx.listener(|this, _, window, cx| this.cancel_edit(window, cx))),
                        ),
                )
            })
            .when(self.uploading > 0, |d| {
                d.child(
                    h_flex()
                        .px(sz(14.))
                        .pt(sz(10.))
                        .gap_2()
                        .items_center()
                        .text_size(sz(tokens::text::SM))
                        .text_color(pal.text_muted)
                        .child(Spinner::new().small())
                        .child(if self.uploading == 1 { "Sending a file to the computer…".to_string() } else { format!("Sending {} files to the computer…", self.uploading) }),
                )
            })
            .when(!attachments.is_empty(), |d| {
                d.child(h_flex().px_3().pt_2().gap_1().flex_wrap().children(attachments.iter().enumerate().map(|(i, p)| {
                    h_flex()
                        .gap_1()
                        .items_center()
                        .child(if is_image(p) { image_view(p, &self.host.waiting_picture(p, cx), format!("compose-{i}"), 72., 56., cx).into_any_element() } else { file_chip(p, cx).into_any_element() })
                        .child(
                            Button::new(ElementId::Name(format!("rm-att-{i}").into()))
                                .ghost()
                                .small().tappable()
                                .icon(icon("x"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if i < this.attachments.len() {
                                        this.attachments.remove(i);
                                    }
                                    cx.notify();
                                })),
                        )
                })))
            })
            .child(
                div()
                    .map(|d| if touch { d.px(sz(8.)).pt(sz(8.)) } else { d.px(sz(16.)).pt(sz(12.)).pb_1() })
                    .text_size(sz(tokens::text::READ))
                    .child(Textarea::new(&self.input).appearance(false).tappable()),
            )
            .child(
                h_flex()
                    .px(sz(8.))
                    .pb(sz(8.))
                    .gap_1()
                    .items_end()
                    .child(
                        // Controls wrap when the composer is narrow; the primary button stays put.
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .min_h(sz(34.))
                            .flex_wrap()
                            .gap_1()
                            .items_center()
                            .child(
                                Button::new("attach")
                                    .ghost()
                                    .tappable()
                                    .icon(glyph(if touch { "plus" } else { "paperclip" }))
                                    .tooltip("Attach files or images (drop or paste them too)")
                                    .on_click(cx.listener(|_, _, _, cx| cx.emit(ComposerEvent::Attach))),
                            )
                            // Offered once there's something to write on: the full-screen editor.
                            .when(self.editor_allowed && !self.input.read(cx).value().trim().is_empty(), |d| {
                                d.child(appear(
                                    "chat-editor-in",
                                    Button::new("chat-editor")
                                        .ghost()
                                        .tappable()
                                        .icon(glyph("maximize-2"))
                                        .when(!compact, |b| b.label("Editor"))
                                        .tooltip(format!("Write it in the full-screen Markdown editor  ({EDITOR_KEYS})"))
                                        .on_click(cx.listener(|_, _, _, cx| cx.emit(ComposerEvent::OpenEditor))),
                                ))
                            })
                            .child(mode_menu("chat-mode", agent, modes, mode, Some(mode_tip(agent, mode)), weak, |this: &mut Composer, m, window, cx| {
                                this.host.session_command(this.id, SessionCommand::SetMode { mode: m }, window, cx);
                            }))
                            .child(
                                // One group, so a narrow composer wraps it whole and keeps it right.
                                h_flex()
                                    .ml_auto()
                                    .gap_1()
                                    .items_center()
                                    .children(context)
                                    .children(model_picker)
                                    .when(working && has_draft && !editing, |d| {
                                        d.when(steer, |d| {
                                            d.child(
                                                Button::new("queue")
                                                    .ghost()
                                                    .tappable()
                                                    .icon(glyph("list-plus"))
                                                    .when(!compact, |b| b.label("Queue"))
                                                    .tooltip("Send when the agent finishes this turn  (Ctrl+Shift+Enter)")
                                                    .on_click(cx.listener(|this, _, window, cx| this.send(Delivery::Normal, window, cx))),
                                            )
                                        })
                                        .child(
                                            Button::new("send-now")
                                                .ghost()
                                                .tappable()
                                                .icon(glyph("zap"))
                                                .when(!compact, |b| b.label("Send now"))
                                                .tooltip("Stop the current turn and send this immediately  (Alt+Enter)")
                                                .on_click(cx.listener(|this, _, window, cx| this.send(Delivery::Interrupt, window, cx))),
                                        )
                                    })
                                    // With something typed, the primary button sends it, so Stop steps aside.
                                    .when(working && (has_draft || editing), |d| {
                                        d.child(
                                            Button::new("stop")
                                                .ghost()
                                                .tappable()
                                                .icon(glyph("square"))
                                                .tooltip("Stop the agent")
                                                .on_click(cx.listener(|this, _, window, cx| this.host.session_command(this.id, SessionCommand::Cancel, window, cx))),
                                        )
                                    }),
                            ),
                    )
                    .child(if working && !has_draft && !editing {
                        primary_button("stop-turn", true, &pal)
                            .tooltip(|window, cx| Tooltip::new("Stop the agent").build(window, cx))
                            .on_click(cx.listener(|this, ev: &ClickEvent, window, cx| {
                                // The second click of a double-click on Send must not stop the turn
                                // the first one started.
                                if ev.click_count() < 2 {
                                    this.host.session_command(this.id, SessionCommand::Cancel, window, cx);
                                }
                            }))
                            .child(div().size(sz(11.)).rounded(sz(2.5)).bg(pal.bg))
                    } else {
                        primary_button("send", has_draft, &pal)
                            .tooltip(move |window, cx| {
                                let tip = match (working && !editing, steer) {
                                    (true, true) => "Steer — the agent reads it at its next step  (Enter)",
                                    (true, false) => "Queue — sends when the agent finishes  (Enter)",
                                    _ => "Send  (Enter)",
                                };
                                Tooltip::new(tip).build(window, cx)
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                let delivery = this.enter_delivery(cx);
                                this.send(delivery, window, cx)
                            }))
                            .child(icon(if working && !editing { if steer { "corner-down-right" } else { "list-plus" } } else { "arrow-up" }).size(sz(if touch { 20. } else { 17. })))
                    }),
            );

        v_flex().w_full().when_some(queue_view, |d, q| d.child(q)).child(card).into_any_element()
    }
}

/// The composer's own button: send, or stop the running turn.
fn primary_button(id: &'static str, enabled: bool, pal: &tokens::Palette) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .map(|d| if tokens::touch() { d.size(sz(40.)).rounded_full() } else { d.size(sz(34.)).rounded(sz(tokens::radius::LG)) })
        .flex()
        .items_center()
        .justify_center()
        .bg(if enabled { pal.text } else { pal.surface_hover })
        .text_color(if enabled { pal.bg } else { pal.text_faint })
        .cursor_pointer()
        .when(enabled, |d| d.hover(|d| d.opacity(0.85)))
}
