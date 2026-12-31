//! Starting a chat: where it runs, on what, and its first message. What is typed is a draft on
//! the computer, so it is there on every device until it is sent.

use crate::chat::pick_files;
use crate::hub::{self, Hub};
use crate::platform::{Haptic, platform};
use crate::projects::ProjectList;
use crate::shell::{self, Route};
use crate::ui::*;
use crate::prefs;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{InputEvent, Textarea, TextareaState},
    spinner::Spinner,
    switch::Switch,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use mothr_core::*;
use mothr_ui::commit_ref::{self, CommitRef, with_refs};
use mothr_ui::kit::*;
use mothr_ui::message::{file_chip, image_view, is_image, mime_for};
use mothr_ui::options::{Pick, RunSettings, mode_menu, mode_tip, run_settings, settings_for};
use mothr_ui::prompt_editor::{EditorInfo, PromptEditor, PromptEditorEvent, SaveState};
use mothr_ui::tokens::{self, sz};
use std::path::PathBuf;
use std::time::Duration;

/// Typing has to rest this long before the draft is saved.
const REST: Duration = Duration::from_millis(600);

/// What a new chat starts from.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Start {
    /// Go on with this one.
    pub draft: Option<DraftId>,
    pub project: Option<PathBuf>,
}

pub struct NewChatPage {
    hub: Entity<Hub>,
    draft: Draft,
    mode: Option<PermissionMode>,
    input: Entity<TextareaState>,
    uploading: usize,
    /// Asked to start; the computer is making the chat.
    starting: bool,
    save: SaveState,
    saving: Task<()>,
    editor: Option<Entity<PromptEditor>>,
    _subs: Vec<Subscription>,
}

/// The new chats being written, for [`save_all`].
#[derive(Default)]
struct Writing(Vec<WeakEntity<NewChatPage>>);
impl Global for Writing {}

/// Save what is being written now: the app is about to leave the screen.
pub fn save_all(cx: &mut App) {
    for page in cx.default_global::<Writing>().0.clone() {
        let _ = page.update(cx, |p, cx| {
            if matches!(p.save, SaveState::Pending) {
                p.save_now(cx);
            }
        });
    }
}

impl NewChatPage {
    pub fn new(start: Start, hub: Entity<Hub>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = &hub.read(cx).store;
        let p = prefs::prefs(cx);
        let mut draft = match start.draft.and_then(|id| store.draft(id)) {
            Some(d) => d.clone(),
            None => {
                let mut d = Draft::new(DraftId::new_v4());
                let known = |path: &PathBuf| store.projects().into_iter().find(|p| p.path == *path).cloned();
                d.project = match &start.project {
                    Some(path) => Some(known(path).unwrap_or_else(|| ProjectRef::from_path(path.clone()))),
                    None => p.last_project.as_ref().and_then(known).or_else(|| store.projects().first().map(|p| (*p).clone())),
                };
                d.general = d.project.is_none();
                d
            }
        };
        let available = |k: AgentKind| store.agents.iter().any(|a| a.kind == k && a.available());
        draft.agent = draft.agent.or(p.last_agent).filter(|k| available(*k)).or_else(|| store.agents.iter().find(|a| a.available()).map(|a| a.kind));
        let input = cx.new(|cx| TextareaState::new(window, cx).auto_grow(2, 8).autocorrect(true).autocapitalize(Autocapitalize::Sentences).placeholder("What should it do?").default_value(draft.text.clone()));
        input.update(cx, |i, cx| i.focus(window, cx));
        let subs = vec![
            cx.observe(&hub, |_, _, cx| cx.notify()),
            cx.subscribe_in(&input, window, |this, input, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.draft.text = input.read(cx).value().to_string();
                    this.changed(cx);
                }
            }),
            cx.on_release(|this, cx| {
                if matches!(this.save, SaveState::Pending) && !this.starting {
                    drop(this.hub.read(cx).client.save_draft(this.draft.clone()));
                }
            }),
        ];
        let me = cx.weak_entity();
        let writing = &mut cx.default_global::<Writing>().0;
        writing.retain(|w| w.upgrade().is_some());
        writing.push(me);
        Self { hub, draft, mode: None, input, uploading: 0, starting: false, save: SaveState::Empty, saving: Task::ready(()), editor: None, _subs: subs }
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.save = SaveState::Pending;
        self.saving = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(REST).await;
            let _ = this.update(cx, |this, cx| this.save_now(cx));
        });
        cx.notify();
    }

    fn save_now(&mut self, cx: &mut Context<Self>) {
        if self.starting {
            return;
        }
        let answer = self.hub.read(cx).client.save_draft(self.draft.clone());
        self.saving = cx.spawn(async move |this, cx| {
            let done = answer.await;
            let _ = this.update(cx, |this, cx| {
                this.save = match done {
                    Ok(_) => SaveState::Saved(chrono::Local::now()),
                    Err(e) => SaveState::Failed(e.to_string()),
                };
                this.push_info(cx);
                cx.notify();
            });
        });
    }

    fn mode(&self, agent: AgentKind, cx: &App) -> PermissionMode {
        let last = || prefs::prefs(cx).last_mode.get(agent.id()).copied();
        self.mode.or_else(last).unwrap_or_else(|| self.hub.read(cx).store.new_chat_mode(agent)).for_agent(agent)
    }

    /// Commits dragged in from the desktop's git graph.
    fn commits(&self) -> Vec<CommitRef> {
        self.draft.commits.iter().cloned().map(Into::into).collect()
    }

    fn can_worktree(&self) -> bool {
        !self.draft.general && self.draft.project.as_ref().is_some_and(|p| p.git_branch.is_some() || p.tags.iter().any(|t| t == "git"))
    }

    fn use_worktree(&self, cx: &App) -> bool {
        let remembered = || self.draft.project.as_ref().and_then(|p| prefs::prefs(cx).worktree.get(&p.path.display().to_string()).copied());
        self.can_worktree() && self.draft.worktree.or_else(remembered).unwrap_or(false)
    }

    fn set_project(&mut self, project: Option<ProjectRef>, cx: &mut Context<Self>) {
        self.draft.general = project.is_none();
        self.draft.extra_projects.retain(|e| Some(&e.path) != project.as_ref().map(|p| &p.path));
        self.draft.project = project;
        self.draft.worktree = None;
        self.changed(cx);
    }

    fn attach(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.draft.attachments.extend(paths);
        self.changed(cx);
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = with_refs(self.draft.text.trim(), &self.commits());
        let Some(agent) = self.draft.agent else { return hub::fail("No agent is installed on this computer.", window, cx) };
        if self.starting || self.uploading > 0 || (text.is_empty() && self.draft.attachments.is_empty()) {
            return;
        }
        let d = &self.draft;
        let mode = self.mode(agent, cx);
        let worktree = self.use_worktree(cx);
        let attachments: Vec<Attachment> = d.attachments.iter().map(|p| Attachment { mime: mime_for(p), path: p.clone() }).collect();
        let store = &self.hub.read(cx).store;
        let command = AppCommand::NewSession {
            agent,
            kind: SessionKind::Chat,
            project: d.project.as_ref().filter(|_| !d.general).map(|p| p.path.clone()).unwrap_or_default(),
            mode,
            model: d.model.clone(),
            effort: d.effort.clone(),
            context: d.context.clone(),
            // Attachments travel with the first message, so it goes as a prompt of its own.
            prompt: attachments.is_empty().then(|| text.clone()),
            workspace: store.active_workspace,
            extra_projects: if d.general { vec![] } else { d.extra_projects.iter().map(|p| p.path.clone()).collect() },
            worktree: worktree.then(WorktreeRequest::default),
            account: d.account.clone().filter(|a| find_account(&store.accounts, agent, Some(a)).is_some()),
        };
        let project = d.project.clone().filter(|_| !d.general);
        prefs::update(cx, |p| {
            p.last_agent = Some(agent);
            p.last_mode.insert(agent.id().to_string(), mode);
            if let Some(project) = project {
                p.worktree.insert(project.path.display().to_string(), worktree);
                p.last_project = Some(project.path);
            }
        });
        self.starting = true;
        self.saving = Task::ready(());
        let hub = self.hub.clone();
        let draft = self.draft.id;
        let answer = hub.read(cx).client.command(command);
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            let _ = this.update_in(cx, |this, window, cx| match answer {
                Ok(Some(id)) => {
                    let client = hub.read(cx).client.clone();
                    if !attachments.is_empty() {
                        hub::command(&hub, AppCommand::Session { id, command: SessionCommand::Prompt { text, attachments, delivery: Delivery::Normal } }, window, cx);
                    }
                    drop(client.command(AppCommand::DeleteDraft { id: draft }));
                    platform(cx).haptic(Haptic::Success);
                    this.save = SaveState::Empty;
                    shell::replace(Route::Chat(id), window, cx);
                }
                other => {
                    // The text is still here and still a draft.
                    this.starting = false;
                    this.changed(cx);
                    let why = other.err().map_or_else(|| "The computer didn't start it.".to_string(), |e| e.to_string());
                    hub::fail(why, window, cx);
                }
            });
        })
        .detach();
        cx.notify();
    }

    // --------------------------------------------------------------------- full-screen editor

    fn info(&self) -> EditorInfo {
        EditorInfo {
            agent: self.draft.agent,
            title: "New chat".into(),
            place: self.place(),
            attachments: self.draft.attachments.len(),
            save: Some(self.save.clone()),
            running: false,
            steer: false,
        }
    }

    fn push_info(&self, cx: &mut Context<Self>) {
        if let Some(e) = &self.editor {
            let info = self.info();
            e.update(cx, |e, cx| e.set_info(info, cx));
        }
    }

    fn open_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (text, info) = (self.draft.text.clone(), self.info());
        let editor = cx.new(|cx| PromptEditor::new(&text, info, window, cx));
        cx.subscribe_in(&editor, window, |this, editor, ev, window, cx| {
            let text = if matches!(ev, PromptEditorEvent::Delete) { String::new() } else { editor.read(cx).text(cx) };
            this.input.update(cx, |i, cx| i.set_value(text.clone(), window, cx));
            this.draft.text = text;
            this.changed(cx);
            this.push_info(cx);
            if !matches!(ev, PromptEditorEvent::Changed) {
                this.editor = None;
                shell::back(window, cx);
            }
            if matches!(ev, PromptEditorEvent::Send) {
                this.start(window, cx);
            }
        })
        .detach();
        self.editor = Some(editor.clone());
        shell::open_view(Route::Editor, editor.clone().into(), window, cx);
        // Once it is on screen: the keyboard stays up between the two fields.
        window.defer(cx, move |window, cx| editor.update(cx, |e, cx| e.focus_end(window, cx)));
    }

    // ------------------------------------------------------------------------------- drawing

    fn place(&self) -> String {
        match &self.draft.project {
            Some(p) if !self.draft.general => match self.draft.extra_projects.len() {
                0 => p.name.clone(),
                n => format!("{} +{n}", p.name),
            },
            _ => "General".into(),
        }
    }

    fn pick_project(&self, extra: bool, window: &mut Window, cx: &mut Context<Self>) {
        let me = cx.weak_entity();
        let list = cx.new(|cx| {
            ProjectList::new(
                self.hub.clone(),
                move |project, window, cx| {
                    let _ = me.update(cx, |this, cx| {
                        if !extra {
                            return this.set_project(project, cx);
                        }
                        if let Some(p) = project.filter(|p| this.draft.project.as_ref().is_none_or(|m| m.path != p.path) && this.draft.extra_projects.iter().all(|e| e.path != p.path)) {
                            this.draft.extra_projects.push(p);
                            this.changed(cx);
                        }
                    });
                    shell::close_sheet(window, cx);
                },
                window,
                cx,
            )
            .with_general(!extra)
        });
        shell::open_sheet(if extra { "Add a project" } else { "Where it works" }, list, window, cx);
    }

    fn pick_account(&self, agent: AgentKind, window: &mut Window, cx: &mut Context<Self>) {
        let (me, hub) = (cx.weak_entity(), self.hub.clone());
        let on = self.draft.account.clone().unwrap_or_else(|| hub.read(cx).store.new_chat_account(agent));
        let sheet = shell::drawn(cx, move |_, cx| {
            let pal = tokens::p(cx);
            let store = &hub.read(cx).store;
            let rows = store.account_choices(agent).into_iter().map(|a| {
                let (id, me) = (a.id.clone(), me.clone());
                row(SharedString::from(format!("account-{id}")), Some("circle-user"), a.label(), None, &pal)
                    .cursor_pointer()
                    .when(on == id, |d| d.child(icon("check").size(sz(17.)).text_color(pal.brand)))
                    .on_click(move |_, window, cx| {
                        let _ = me.update(cx, |this, cx| {
                            this.draft.account = Some(id.clone());
                            this.changed(cx);
                        });
                        shell::close_sheet(window, cx);
                    })
                    .into_any_element()
            });
            div().p(sz(14.)).child(group(None, rows.collect(), &pal)).into_any_element()
        });
        shell::open_sheet("Account", sheet, window, cx);
    }

    /// Where it works: the project, more of them, a worktree, the account.
    fn render_place(&self, cx: &mut Context<Self>) -> AnyElement {
        let pal = tokens::p(cx);
        let d = &self.draft;
        let mut rows = vec![];
        let (name, sub, icon_name) = match d.project.as_ref().filter(|_| !d.general) {
            Some(p) => (p.name.clone(), p.git_branch.clone().map_or_else(|| p.path.display().to_string(), |b| format!("on {b}")), "folder"),
            None => ("No project".into(), "A general chat, not tied to a folder".into(), "message-square"),
        };
        rows.push(link_row("project", Some(icon_name), name, Some(sub), &pal, cx.listener(|this, _, window, cx| this.pick_project(false, window, cx))).into_any_element());
        for (i, p) in d.extra_projects.iter().enumerate().filter(|_| !d.general) {
            rows.push(
                row(("extra", i), Some("folder-plus"), p.name.clone(), Some("Also in reach".into()), &pal)
                    .child(icon_button(("rm-extra", i), "x").text_color(pal.text_faint).on_click(cx.listener(move |this, _, _, cx| {
                        if i < this.draft.extra_projects.len() {
                            this.draft.extra_projects.remove(i);
                            this.changed(cx);
                        }
                    })))
                    .into_any_element(),
            );
        }
        if self.can_worktree() {
            let on = self.use_worktree(cx);
            let sub = if on { "On a new branch in a folder of its own" } else { "Works in the repo's own folder" };
            rows.push(
                row("worktree", Some("git-fork"), "New worktree", Some(sub.into()), &pal)
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.draft.worktree = Some(!on);
                        this.changed(cx);
                    }))
                    // The row takes the tap.
                    .child(Switch::new("worktree-on").checked(on))
                    .into_any_element(),
            );
        }
        if let Some(agent) = d.agent {
            let store = &self.hub.read(cx).store;
            let choices = store.account_choices(agent);
            if !choices.is_empty() {
                let on = d.account.clone().unwrap_or_else(|| store.new_chat_account(agent));
                let label = choices.iter().find(|a| a.id == on).map(|a| a.label()).unwrap_or_default();
                rows.push(link_row("account", Some("circle-user"), label, Some(format!("{} account", agent.display_name())), &pal, cx.listener(move |this, _, window, cx| this.pick_account(agent, window, cx))).into_any_element());
            }
        }
        v_flex()
            .w_full()
            .gap(sz(8.))
            .child(group(None, rows, &pal))
            .when(!d.general && d.project.is_some(), |v| {
                v.child(
                    h_flex().child(Button::new("add-project").ghost().small().icon(icon("plus")).tappable().label("Add another project").text_color(pal.text_muted).on_click(cx.listener(|this, _, window, cx| this.pick_project(true, window, cx)))),
                )
            })
            .into_any_element()
    }

    fn render_run(&self, cx: &mut Context<Self>) -> AnyElement {
        let store = &self.hub.read(cx).store;
        let d = &self.draft;
        let models = d.agent.map(|a| store.new_chat_models(a, d.account.as_deref()).to_vec()).unwrap_or_default();
        let (efforts, contexts) = settings_for(&models, d.model.as_deref());
        let s = RunSettings {
            agents: store.agents.clone(),
            agent: d.agent,
            models,
            model: d.model.clone(),
            efforts,
            effort: d.effort.clone(),
            contexts,
            context: d.context.clone(),
            allow_default: true,
            compact: true,
        };
        run_settings(
            "new-run",
            s,
            cx.weak_entity(),
            |this: &mut Self, pick, _, cx| {
                match pick {
                    Pick::Agent(k) => {
                        // Another agent has other models and accounts.
                        this.draft = Draft { agent: Some(k), model: None, effort: None, context: None, account: None, ..this.draft.clone() };
                        this.mode = None;
                    }
                    Pick::Model(m) => {
                        this.draft.model = m;
                        let Some(agent) = this.draft.agent else { return };
                        let (efforts, contexts) = this.hub.read(cx).store.new_chat_settings(agent, this.draft.model.as_deref(), this.draft.account.as_deref());
                        this.draft.effort = this.draft.effort.take().filter(|e| efforts.contains(e));
                        this.draft.context = this.draft.context.take().filter(|c| contexts.iter().any(|x| &x.id == c));
                    }
                    Pick::Effort(e) => this.draft.effort = e,
                    Pick::Context(c) => this.draft.context = c,
                }
                this.changed(cx);
            },
            cx,
        )
    }

    /// The slash commands that match what is typed.
    fn render_commands(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let pal = tokens::p(cx);
        let query = self.draft.text.strip_prefix('/').filter(|q| !q.contains(char::is_whitespace))?;
        let matches = rank_commands(&self.hub.read(cx).store.commands(self.draft.agent?), query);
        if matches.is_empty() {
            return None;
        }
        let rows = matches.into_iter().take(6).map(|c| {
            let name = c.name.clone();
            row(SharedString::from(format!("slash-{name}")), None, format!("/{name}"), c.description, &pal)
                .cursor_pointer()
                .active(move |d| d.bg(pal.surface_hover))
                .when(c.skill, |d| d.child(skill_tag(&pal)))
                .on_click(cx.listener(move |this, _, window, cx| {
                    let text = format!("/{name} ");
                    this.input.update(cx, |i, cx| {
                        i.set_value(text.clone(), window, cx);
                        i.focus(window, cx);
                    });
                    this.draft.text = text;
                    this.changed(cx);
                }))
                .into_any_element()
        });
        Some(group(None, rows.collect(), &pal).into_any_element())
    }

    fn render_message(&self, cx: &mut Context<Self>) -> AnyElement {
        let pal = tokens::p(cx);
        let d = &self.draft;
        let empty = d.text.trim().is_empty() && d.attachments.is_empty() && d.commits.is_empty();
        let agent = d.agent;
        let mode = agent.map(|a| (a, self.mode(a, cx), permission_modes(a, self.hub.read(cx).store.new_chat_models(a, d.account.as_deref()), d.model.as_deref())));
        let mut files = h_flex().px(sz(12.)).pt(sz(10.)).gap(sz(6.)).flex_wrap();
        for (i, p) in d.attachments.iter().enumerate() {
            let look = if is_image(p) { image_view(p, &Hub::picture(&self.hub, p, cx), format!("new-{i}"), 72., 56., cx).into_any_element() } else { file_chip(p, cx).into_any_element() };
            files = files.child(h_flex().items_center().child(look).child(Button::new(("rm", i)).ghost().small().tappable().icon(icon("x")).on_click(cx.listener(move |this, _, _, cx| {
                if i < this.draft.attachments.len() {
                    this.draft.attachments.remove(i);
                    this.changed(cx);
                }
            }))));
        }
        v_flex()
            .w_full()
            .rounded(sz(24.))
            .border_1()
            .border_color(pal.border_strong)
            .bg(if pal.dark { pal.raised } else { pal.surface })
            .shadow(tokens::shadow_md(&pal))
            .when(!d.commits.is_empty(), |v| {
                v.child(commit_ref::row().px(sz(12.)).pt(sz(10.)).children(self.commits().iter().enumerate().map(|(i, r)| commit_ref::card(r, ElementId::from(("commit", i)), &pal))))
            })
            .when(!d.attachments.is_empty(), |v| v.child(files))
            .when(self.uploading > 0, |v| {
                v.child(h_flex().px(sz(14.)).pt(sz(10.)).gap(sz(8.)).items_center().text_size(sz(tokens::text::SM)).text_color(pal.text_muted).child(Spinner::new().small()).child("Sending to the computer…"))
            })
            .child(div().px(sz(8.)).pt(sz(8.)).text_size(sz(tokens::text::READ)).child(Textarea::new(&self.input).appearance(false).tappable()))
            .child(
                h_flex()
                    .px(sz(8.))
                    .pb(sz(8.))
                    .gap(sz(4.))
                    .items_end()
                    .child(
                        // One row: what doesn't fit is a swipe away.
                        h_flex()
                            .id("new-tools")
                            .flex_1()
                            .min_w_0()
                            .overflow_x_scroll()
                            .gap(sz(2.))
                            .items_center()
                            .child(Button::new("attach").ghost().tappable().icon(glyph("plus")).on_click(cx.listener(|this, _, window, cx| {
                                let (up, done) = (cx.weak_entity(), cx.weak_entity());
                                pick_files(
                                    &this.hub,
                                    move |n, cx| {
                                        let _ = up.update(cx, |t, cx| {
                                            t.uploading = t.uploading.saturating_add_signed(n);
                                            cx.notify();
                                        });
                                    },
                                    move |paths, cx| {
                                        let _ = done.update(cx, |t, cx| t.attach(paths, cx));
                                    },
                                    window,
                                    cx,
                                );
                            })))
                            .when(!d.text.trim().is_empty(), |v| v.child(Button::new("editor").ghost().tappable().icon(glyph("maximize-2")).on_click(cx.listener(|this, _, window, cx| this.open_editor(window, cx)))))
                            .children(mode.map(|(a, m, modes)| {
                                mode_menu("new-mode", a, modes, m, Some(mode_tip(a, m)), cx.weak_entity(), |this: &mut Self, m, _, cx| {
                                    this.mode = Some(m);
                                    cx.notify();
                                })
                            }))
                            .child(self.render_run(cx)),
                    )
                    .child(
                        Button::new("start")
                            .bg(if empty { pal.surface_hover } else { pal.text })
                            .text_color(if empty { pal.text_faint } else { pal.bg })
                            .border_0()
                            .size(sz(40.))
                            .rounded_full()
                            .icon(icon("arrow-up").size(sz(20.)))
                            .loading(self.starting)
                            .disabled(empty || self.uploading > 0 || self.starting)
                            .on_click(cx.listener(|this, _, window, cx| this.start(window, cx))),
                    ),
            )
            .into_any_element()
    }
}

impl Render for NewChatPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = tokens::p(cx);
        let hub = self.hub.read(cx);
        let no_agent = hub.store.loaded && !hub.store.agents.iter().any(|a| a.available());
        let saved = match &self.save {
            SaveState::Failed(e) => Some(format!("Draft not saved: {e}")),
            SaveState::Saved(_) if !self.draft.is_empty() => Some("Draft saved".into()),
            _ => Some(format!("On {}", hub.name())),
        };
        let danger = cx.theme().danger;
        let commands = self.render_commands(cx);
        let started = !self.draft.is_empty();
        let hub = self.hub.clone();
        let draft = self.draft.id;
        v_flex()
            .size_full()
            .child(title_bar("New chat", saved, &pal).when(started, |d| {
                d.child(icon_button("delete-draft", "trash").text_color(pal.text_muted).on_click(cx.listener(move |this, _, window, cx| {
                    this.starting = true; // Nothing more is saved.
                    this.saving = Task::ready(());
                    crate::chats::delete_draft(&hub, draft, window, cx);
                    shell::back(window, cx);
                })))
            }))
            .child(
                scroll("new-chat")
                    .child(
                        v_flex()
                            .w_full()
                            .max_w(sz(720.))
                            .mx_auto()
                            .px(sz(14.))
                            .py(sz(14.))
                            .gap(sz(12.))
                            .when(no_agent, |d| d.child(div().text_color(danger).child("No agent is installed on this computer. Install Claude Code, Codex, Copilot, OpenCode or Hermes there.")))
                            .child(self.render_place(cx)),
                    ),
            )
            .child(v_flex().flex_none().w_full().max_w(sz(740.)).mx_auto().gap(sz(8.)).px(sz(10.)).pb(sz(10.)).children(commands).child(self.render_message(cx)))
    }
}
