//! A chat: the shared transcript, composer and question dock under a header with what there is
//! to open about it.

use crate::chats::{chat_menu, subagents};
use crate::host::host;
use crate::hub::{self, Hub};
use crate::platform::{File, Haptic, platform};
use crate::shell::{self, Route};
use crate::ui::*;
use gpui_kit::component::{
    Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    menu::DropdownMenu as _,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use mothr_core::*;
use mothr_ui::composer::{Composer, ComposerEvent, context_gauge, model_picker};
use mothr_ui::host::HostRef;
use mothr_ui::kit::*;
use mothr_ui::message::turn_started;
use mothr_ui::prompt_editor::{EditorInfo, PromptEditor, PromptEditorEvent};
use mothr_ui::question::{self, QuestionDock};
use mothr_ui::tokens::{self, sz};
use mothr_ui::transcript::{Transcript, TranscriptEvent};
use std::path::PathBuf;
use std::sync::Arc;

pub struct ChatPage {
    id: SessionId,
    hub: Entity<Hub>,
    host: HostRef,
    transcript: Entity<Transcript>,
    composer: Entity<Composer>,
    question: Entity<QuestionDock>,
    /// The chat as last drawn: the store hands out a new one when it changes.
    seen: Option<Arc<SessionState>>,
    paging: mothr_ui::host::Paging,
    stats: (u64, DiffStats),
    editor: Option<Entity<PromptEditor>>,
    _subs: Vec<Subscription>,
}

impl ChatPage {
    pub fn new(id: SessionId, hub: Entity<Hub>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let host = host(&hub);
        let transcript = cx.new(|cx| Transcript::new(id, host.clone(), cx).with_changes_panel());
        let composer = cx.new(|cx| Composer::new(id, host.clone(), window, cx));
        composer.update(cx, |c, _| c.set_compact(true));
        let question = cx.new(|_| QuestionDock::new(id, host.clone()));
        let subs = vec![
            cx.observe_in(&hub, window, |this, _, window, cx| {
                let had = this.seen.is_some();
                this.look(cx);
                if had && this.seen.is_none() && this.hub.read(cx).store.loaded {
                    shell::close_chat(this.id, window, cx); // Deleted, here or elsewhere.
                }
            }),
            cx.subscribe_in(&transcript, window, |this, _, ev, window, cx| this.on_transcript(ev, window, cx)),
            cx.subscribe_in(&hub, window, |this, _, ev, window, cx| {
                if let hub::HubEvent::Mention(id, path) = ev
                    && *id == this.id
                {
                    this.composer.update(cx, |c, cx| c.mention(path, window, cx));
                }
            }),
            cx.subscribe_in(&composer, window, |this, _, ev, window, cx| this.on_composer(ev, window, cx)),
        ];
        hub.update(cx, |h, cx| h.load_files(id, cx));
        let mut this = Self { id, hub: hub.clone(), host, transcript, composer, question, seen: None, paging: Default::default(), stats: (0, DiffStats::default()), editor: None, _subs: subs };
        this.look(cx);
        // The computer reads a checkout's state only when somebody looks at it.
        if let Some(m) = hub.read(cx).store.meta(id)
            && m.parent.is_none()
            && !m.general
        {
            drop(hub.read(cx).client.command(AppCommand::PrRefresh { id }));
        }
        this
    }

    /// Redraw what the news is about, if it is about this chat.
    fn look(&mut self, cx: &mut Context<Self>) {
        let store = &self.hub.read(cx).store;
        let now = store.sessions.get(&self.id).cloned();
        let paging = self.host.paging(self.id, cx);
        let same = match (&self.seen, &now) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (a, b) => a.is_none() && b.is_none(),
        };
        if !same || paging != self.paging {
            self.seen = now;
            self.paging = paging;
            self.transcript.update(cx, |t, cx| t.changed(cx));
            self.composer.update(cx, |_, cx| cx.notify());
            self.question.update(cx, |_, cx| cx.notify());
            self.push_editor_info(cx);
            if let Some(s) = &self.seen {
                let print = s.changes_fingerprint();
                if self.stats.0 != print {
                    self.stats = (print, ChangeSummary::of(&s.file_changes()).stats);
                }
            }
        }
        // On screen, so read, once the user is there.
        if self.seen.as_ref().is_some_and(|s| s.meta.unread) && platform(cx).watched() {
            drop(self.hub.read(cx).client.command(AppCommand::MarkRead { id: self.id }));
        }
        cx.notify();
    }

    fn on_transcript(&mut self, ev: &TranscriptEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            TranscriptEvent::OpenChat(id) => shell::open(Route::Chat(*id), window, cx),
            TranscriptEvent::OpenArtifact(entry) => crate::artifact::open(&self.hub, self.id, entry.clone(), window, cx),
            TranscriptEvent::OpenChanges => shell::open(Route::Changes(self.id), window, cx),
            TranscriptEvent::Edit { entry, text } => self.composer.update(cx, |c, cx| c.start_edit(entry.clone(), text.clone(), window, cx)),
            TranscriptEvent::Quote(text) => self.composer.update(cx, |c, cx| c.quote(text, window, cx)),
        }
    }

    fn on_composer(&mut self, ev: &ComposerEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            ComposerEvent::Sent => {
                platform(cx).haptic(Haptic::Tick);
                self.transcript.update(cx, |t, cx| t.scroll_to_end(cx));
            }
            ComposerEvent::Editing => {
                let editing = self.composer.read(cx).editing().cloned();
                self.transcript.update(cx, |t, cx| t.set_editing(editing, cx));
            }
            ComposerEvent::Attach => {
                let composer = self.composer.clone();
                pick_files(
                    &self.hub,
                    move |n, cx| composer.update(cx, |c, cx| c.uploading(n, cx)),
                    {
                        let composer = self.composer.clone();
                        move |paths, cx| composer.update(cx, |c, cx| c.attach(paths, cx))
                    },
                    window,
                    cx,
                );
            }
            ComposerEvent::OpenEditor => self.open_editor(window, cx),
        }
    }

    // --------------------------------------------------------------------- full-screen editor

    fn editor_info(&self, cx: &App) -> EditorInfo {
        let meta = self.seen.as_ref().map(|s| &s.meta);
        EditorInfo {
            agent: meta.map(|m| m.agent),
            title: meta.map(|m| m.title.clone()).unwrap_or_default(),
            place: meta.map(|m| m.projects_label()).unwrap_or_default(),
            attachments: self.composer.read(cx).extras(),
            save: None,
            running: self.composer.read(cx).is_busy(cx),
            steer: matches!(self.composer.read(cx).enter_delivery(cx), Delivery::Steer),
        }
    }

    fn push_editor_info(&self, cx: &mut Context<Self>) {
        if let Some(editor) = &self.editor {
            let info = self.editor_info(cx);
            editor.update(cx, |e, cx| e.set_info(info, cx));
        }
    }

    fn open_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (text, info) = (self.composer.read(cx).text(cx), self.editor_info(cx));
        let editor = cx.new(|cx| PromptEditor::new(&text, info, window, cx));
        // The composer's text stays the one that counts, so going back loses nothing.
        cx.subscribe_in(&editor, window, |this, editor, ev, window, cx| {
            let text = editor.read(cx).text(cx);
            let mut put = |this: &mut Self, text: &str, cx: &mut Context<Self>| this.composer.update(cx, |c, cx| c.set_text(text, window, cx));
            let delivery = match ev {
                PromptEditorEvent::Changed => return put(this, &text, cx),
                PromptEditorEvent::Close => {
                    this.editor = None;
                    return shell::back(window, cx);
                }
                PromptEditorEvent::Delete => {
                    put(this, "", cx);
                    this.editor = None;
                    return shell::back(window, cx);
                }
                PromptEditorEvent::Send => this.composer.read(cx).enter_delivery(cx),
                PromptEditorEvent::Queue => Delivery::Normal,
                PromptEditorEvent::SendNow => Delivery::Interrupt,
            };
            put(this, &text, cx);
            this.editor = None;
            shell::back(window, cx);
            this.composer.update(cx, |c, cx| c.send(delivery, window, cx));
        })
        .detach();
        self.editor = Some(editor.clone());
        shell::open_view(Route::Editor, editor.clone().into(), window, cx);
        // Once it is on screen: the keyboard stays up between the two fields.
        window.defer(cx, move |window, cx| editor.update(cx, |e, cx| e.focus_end(window, cx)));
    }

    // ------------------------------------------------------------------------------- drawing

    fn render_header(&self, s: &SessionState, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let pal = tokens::p(cx);
        let m = &s.meta;
        let id = self.id;
        let store = &self.hub.read(cx).store;
        let account = store.account_label(m);
        let who = account.map_or_else(|| m.agent.display_name().to_string(), |a| format!("{} · {a}", m.agent.display_name()));
        let hub = self.hub.clone();
        let elapsed = turn_started(s).map(|t| t.elapsed()).filter(|_| m.status.is_busy());
        let subs = subagents(store, id);
        let (added, removed) = (self.stats.1.added, self.stats.1.removed);
        let changed = added + removed > 0;
        let dirty = store.pull_requests.get(&id).map_or(0, |p| p.git.uncommitted);
        let in_repo = self.host.in_repo(id, cx);
        let pr = m.pr.clone();

        let mut chips = h_flex().id("about").flex_none().w_full().px(sz(14.)).pb(sz(10.)).gap(sz(8.)).items_center().overflow_x_scroll();
        chips = chips.child(div().flex_none().child(status_pill(&format!("chat-{id}"), &m.status, elapsed, false, cx)));
        if changed || dirty > 0 {
            let label = if changed { format!("+{added} −{removed}") } else { format!("{dirty} changed") };
            chips = chips.child(chip("changes", Some("file-diff"), label, pal.text_muted, &pal).on_click(move |_, window, cx| shell::open(Route::Changes(id), window, cx)));
        }
        let files = self.hub.read(cx).chat_files(id).map_or(0, <[ChatFile]>::len);
        if files > 0 {
            chips = chips.child(chip("files", Some("files"), mothr_ui::files::count(files), pal.text_muted, &pal).on_click(move |_, window, cx| shell::open(Route::Files(id), window, cx)));
        }
        if subs.total > 0 {
            let label = if subs.waiting > 0 { format!("{} waiting", subs.waiting) } else if subs.running > 0 { format!("{} of {} running", subs.running, subs.total) } else { format!("{} subagents", subs.total) };
            let color = if subs.waiting > 0 { pal.warning } else if subs.running > 0 { pal.brand } else { pal.text_muted };
            chips = chips.child(chip("subagents", Some("network"), label, color, &pal).on_click(move |_, window, cx| shell::open(Route::Subagents(id), window, cx)));
        }
        if m.parent.is_none() && m.kind == SessionKind::Chat && (in_repo || pr.is_some()) {
            let (label, icon_name) = match &pr {
                Some(pr) => (format!("#{} {}", pr.number, pr.state.label().to_lowercase()), "git-pull-request"),
                None => ("Commit & push".to_string(), "git-pull-request"),
            };
            chips = chips.child(chip("pr", Some(icon_name), label, pal.text_muted, &pal).on_click(move |_, window, cx| shell::open(Route::PullRequest(id), window, cx)));
        }
        if m.parent.is_none() {
            chips = chips.child(chip("terminal", Some("square-terminal"), "Terminal", pal.text_muted, &pal).on_click(move |_, window, cx| shell::open(Route::Terminal(id), window, cx)));
        }
        if let Some(w) = &m.worktree {
            let label = if w.creating { "Creating worktree…".to_string() } else if w.removed { "worktree removed".to_string() } else { mothr_ui::worktree::short_branch(&w.branch).to_string() };
            let branch = w.branch.clone();
            chips = chips.child(chip("worktree", Some("git-fork"), label, pal.text_muted, &pal).on_click(move |_, window, cx| mothr_ui::menus::copy_text(branch.clone(), window, cx)));
        }
        if m.kind == SessionKind::Design {
            let hub = self.hub.clone();
            chips = chips.child(chip("design", Some("palette"), "Open design", pal.brand, &pal).on_click(move |_, window, cx| crate::artifact::open_design(&hub, id, window, cx)));
        }
        v_flex()
            .flex_none()
            .w_full()
            .border_b_1()
            .border_color(pal.border)
            .child(
                bar()
                    .child(back())
                    .child(div().flex_none().pr(sz(10.)).child(agent_avatar(m.agent, 34.)))
                    .child(titles(m.title.clone(), Some(format!("{who} · {}", m.projects_label())), &pal))
                    .child(
                        Button::new("more").ghost().w(sz(40.)).h(sz(44.)).rounded_full().icon(icon("ellipsis-vertical").size(sz(20.))).dropdown_menu(move |menu, _, cx| chat_menu(menu, &hub, id, cx)),
                    ),
            )
            .child(chips)
    }

    /// What stands in the composer's place in a subagent's chat: nobody writes to it.
    fn render_subagent_foot(&self, s: &SessionState, cx: &mut Context<Self>) -> AnyElement {
        let pal = tokens::p(cx);
        let live = s.meta.status.is_live();
        let hub = self.hub.clone();
        let id = self.id;
        v_flex()
            .w_full()
            .p(sz(12.))
            .gap(sz(8.))
            .rounded(sz(tokens::radius::XL))
            .border_1()
            .border_color(pal.border)
            .bg(pal.surface)
            .child(div().text_size(sz(tokens::text::SM)).text_color(pal.text_muted).child(if live {
                "Runs on its own. Approve or answer its requests above."
            } else {
                "Finished. Its result went back to the orchestrator."
            }))
            .child(
                h_flex()
                    .gap(sz(8.))
                    .items_center()
                    .children(model_picker(&self.host, s, true, cx))
                    .children(context_gauge(&s.meta, true, cx))
                    .child(div().flex_1())
                    .when(live, |d| {
                        d.child(Button::new("stop-sub").small().danger().icon(icon("square")).tappable().label("Stop").on_click(move |_, window, cx| hub::command(&hub, AppCommand::Session { id, command: SessionCommand::Cancel }, window, cx)))
                    }),
            )
            .into_any_element()
    }
}

/// Pick files on the device and put them on the computer: `uploading` hears how many started or
/// finished, `done` gets their paths there.
pub fn pick_files(hub: &Entity<Hub>, uploading: impl Fn(isize, &mut App) + 'static, done: impl Fn(Vec<PathBuf>, &mut App) + 'static, window: &mut Window, cx: &mut App) {
    let picked = platform(cx).pick_files(false);
    let hub = hub.clone();
    window
        .spawn(cx, async move |cx| {
            // Dropped: nothing was picked.
            let Ok(files) = picked.await else { return };
            for File { name, bytes, .. } in files {
                let Ok(answer) = cx.update(|_, cx| {
                    uploading(1, cx);
                    hub.read(cx).client.upload(name.clone(), bytes.clone())
                }) else {
                    return;
                };
                let sent = answer.await;
                let _ = cx.update(|window, cx| {
                    uploading(-1, cx);
                    match sent {
                        Ok(path) => {
                            hub.read(cx).remember_picture(path.clone(), bytes);
                            done(vec![path], cx);
                        }
                        Err(e) => hub::fail(format!("Couldn't send {name}: {e}"), window, cx),
                    }
                });
            }
        })
        .detach();
}

impl Render for ChatPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(s) = self.seen.clone() else {
            return v_flex()
                .size_full()
                .child(bar().child(back()))
                .child(div().flex_1().flex().items_center().justify_center().child(empty_state("message-square", "Chat not found", "It may have been deleted.", cx)))
                .into_any_element();
        };
        let asking = question::pending(&s).is_some();
        let foot = if s.meta.is_subagent() {
            self.render_subagent_foot(&s, cx)
        } else if asking {
            self.question.clone().into_any_element()
        } else {
            self.composer.clone().into_any_element()
        };
        v_flex()
            .size_full()
            .child(self.render_header(&s, cx))
            .child(div().flex_1().min_h_0().child(self.transcript.clone()))
            .child(div().flex_none().w_full().max_w(sz(860.)).mx_auto().px(sz(10.)).pb(sz(10.)).pt(sz(4.)).child(foot))
            .into_any_element()
    }
}
