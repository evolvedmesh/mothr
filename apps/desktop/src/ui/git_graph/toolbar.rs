//! The bar above the graph, and what is going on: an action running, a merge that stopped.

use super::super::kit::*;
use super::super::tokens::{self, sz};
use super::picker::{BranchPicker, PickerEvent};
use super::words::{self, count};
use super::{GitGraph, GitGraphEvent, fetch_wait};
use gpui_kit::component::{
    Disableable as _, Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    menu::{DropdownMenu as _, PopupMenuItem},
    spinner::Spinner,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use mothr_git::Action;

type Does = Box<dyn Fn(&mut GitGraph, &mut Window, &mut Context<GitGraph>)>;

impl GitGraph {
    fn open_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (locals, remotes): (Vec<String>, Vec<String>) = self.snap.branches.iter().cloned().partition(|b| self.snap.local(b).is_some());
        let (current, shown) = (self.snap.branch.clone(), self.branches.clone());
        let picker = cx.new(|cx| BranchPicker::new(locals, remotes, current, shown, window, cx));
        let sub = cx.subscribe_in(&picker, window, |this, _, ev: &PickerEvent, window, cx| match ev {
            PickerEvent::Show(b) => this.set_branches(b.clone(), cx),
            PickerEvent::Close => {
                this.picker = None;
                this.focus.focus(window, cx);
                cx.notify();
            }
        });
        self.picker = Some((picker, sub));
        cx.notify();
    }

    pub fn render_toolbar(&self, cx: &mut Context<Self>) -> AnyElement {
        let pal = tokens::p(cx);
        let narrow = self.width() < sz(700.);
        let shown = match &self.branches[..] {
            [] => "All branches".to_string(),
            [one] => one.clone(),
            many => format!("{} branches", many.len()),
        };
        let wait = fetch_wait(&self.repo);
        let has_remote = !self.snap.remotes.is_empty();
        let fetch_tip = if !has_remote {
            "No remotes to fetch from".to_string()
        } else if self.fetching {
            "Fetching…".into()
        } else if let Some(w) = wait {
            format!("Fetched a moment ago. Again in {}s", w.as_secs() + 1)
        } else {
            "Fetch from the remotes and prune deleted branches (git fetch --all --prune)".into()
        };
        let at = self.picker_at.clone();
        let picker = Button::new("gg-branches").ghost().small().dropdown_caret(true).selected(!self.branches.is_empty()).icon(icon("git-branch")).label(shown).tooltip("Branches to show").on_click(
            cx.listener(|this, _, window, cx| this.open_picker(window, cx)),
        );
        let remotes = self.prefs.remotes;
        h_flex()
            .flex_none()
            .h(sz(44.))
            .px(sz(10.))
            .gap(sz(4.))
            .items_center()
            .border_b_1()
            .border_color(pal.border)
            // A page of its own says whose graph it is above.
            .when(self.panel && !narrow, |d| {
                d.child(h_flex().flex_none().gap(sz(8.)).px(sz(4.)).items_center().child(icon("git-graph").size(sz(15.)).text_color(pal.brand)).child(div().font_weight(FontWeight::MEDIUM).child(self.name.clone())))
            })
            .child(div().relative().min_w_0().child(canvas(move |b, _, _| at.set(b), |_, _, _, _| {}).absolute().size_full()).child(picker))
            .child(
                Button::new("gg-remotes")
                    .ghost()
                    .small()
                    .selected(remotes)
                    .icon(icon(if remotes { "cloud" } else { "cloud-off" }))
                    .tooltip(if remotes { "Hide remote branches" } else { "Show remote branches" })
                    .on_click(cx.listener(|this, _, _, cx| this.set_prefs(cx, |p| p.remotes = !p.remotes))),
            )
            .child(div().flex_1())
            .child(Button::new("gg-find-open").ghost().small().selected(self.find.is_some()).icon(icon("search")).tooltip("Find a commit (Ctrl F)").on_click(cx.listener(|this, _, window, cx| {
                if this.find.is_some() { this.close_find(window, cx) } else { this.open_find(window, cx) }
            })))
            .child(
                Button::new("gg-head")
                    .ghost()
                    .small()
                    .disabled(self.snap.head.is_none())
                    .icon(icon("crosshair"))
                    .tooltip("Go to what is checked out (Ctrl H)")
                    .on_click(cx.listener(|this, _, _, cx| this.go_to_head(cx))),
            )
            .child(
                Button::new("gg-fetch")
                    .ghost()
                    .small()
                    .loading(self.fetching)
                    .disabled(self.fetching || wait.is_some() || !has_remote)
                    .icon(icon("cloud-download"))
                    .when(!narrow, |b| b.label("Fetch"))
                    .tooltip(fetch_tip)
                    .on_click(cx.listener(|this, _, _, cx| this.fetch(true, cx))),
            )
            .child(Button::new("gg-refresh").ghost().small().icon(icon("refresh-cw")).tooltip("Reload (Ctrl R)").on_click(cx.listener(|this, _, _, cx| this.reload(cx))))
            .child(self.render_view_menu(cx))
            .when(self.panel, |d| {
                let full = self.full;
                d.child(div().w(px(1.)).h(sz(16.)).mx(sz(4.)).bg(pal.border))
                    .child(
                        Button::new("gg-full")
                            .ghost()
                            .small()
                            .icon(icon(if full { "minimize-2" } else { "maximize-2" }))
                            .tooltip(if full { "Back to the side" } else { "Full screen" })
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(GitGraphEvent::ToggleFull))),
                    )
                    .child(Button::new("gg-close").ghost().small().icon(icon("x")).tooltip("Close").on_click(cx.listener(|_, _, _, cx| cx.emit(GitGraphEvent::Close))))
            })
            .into_any_element()
    }

    /// What to show, the clean-up and the remotes.
    fn render_view_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let me = cx.entity().downgrade();
        let (prefs, remotes) = (self.prefs.clone(), self.snap.remotes.clone());
        Button::new("gg-view")
            .ghost()
            .small()
            .icon(icon("ellipsis"))
            .tooltip("What to show, clean-up and remotes")
            .dropdown_menu(move |menu, window, cx| {
                let toggle = |label: &'static str, on: bool, f: fn(&mut mothr_core::GitGraphSettings)| {
                    let me = me.clone();
                    PopupMenuItem::new(label).checked(on).on_click(move |_, _, cx| {
                        me.update(cx, |t, cx| t.set_prefs(cx, f)).ok();
                    })
                };
                let does = |label: String, me: &WeakEntity<GitGraph>, f: Does| {
                    let me = me.clone();
                    PopupMenuItem::new(label).on_click(move |_, window, cx| {
                        me.update(cx, |t, cx| f(t, window, cx)).ok();
                    })
                };
                let mut menu = menu
                    .item(toggle("Tags", prefs.tags, |p| p.tags = !p.tags))
                    .item(toggle("Stashes", prefs.stashes, |p| p.stashes = !p.stashes))
                    .item(toggle("Commits only in the reflog", prefs.reflogs, |p| p.reflogs = !p.reflogs))
                    .item(toggle("Only the first parent of merges", prefs.first_parent, |p| p.first_parent = !p.first_parent))
                    .separator()
                    .item(does("Clean up branches…".into(), &me, Box::new(|t, w, cx| t.start_cleanup(w, cx))))
                    .separator();
                for r in &remotes {
                    let (me, name) = (me.clone(), r.clone());
                    menu = menu.submenu(format!("Remote {r}"), window, cx, move |menu, _, _| {
                        let (fetch, edit, remove) = (name.clone(), name.clone(), name.clone());
                        menu.item(does("Fetch".into(), &me, Box::new(move |t, w, cx| t.run(vec![Action::FetchRemote { remote: fetch.clone(), prune: true }], w, cx))))
                            .item(does("Edit…".into(), &me, Box::new(move |t, w, cx| t.ask_edit_remote(&edit, w, cx))))
                            .item(does("Remove…".into(), &me, Box::new(move |t, w, cx| t.ask_delete_remote(&remove, w, cx))))
                    });
                }
                menu.item(does("Add a remote…".into(), &me, Box::new(|t, w, cx| t.ask_add_remote(w, cx))))
            })
            .into_any_element()
    }

    /// The branches dropdown, below its button; a click anywhere else closes it.
    pub fn render_picker(&self, origin: Point<Pixels>, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (picker, _) = self.picker.as_ref()?;
        let b = self.picker_at.get();
        Some(
            div()
                .id("gg-picker-back")
                .occlude()
                .absolute()
                .inset_0()
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| {
                    this.picker = None;
                    this.focus.focus(window, cx);
                    cx.notify();
                }))
                .child(div().absolute().left(b.origin.x - origin.x).top(b.bottom() - origin.y + sz(4.)).child(picker.clone()))
                .into_any_element(),
        )
    }

    /// A merge, rebase, cherry pick or revert that stopped halfway.
    pub fn render_operation(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let op = self.snap.operation?;
        let pal = tokens::p(cx);
        let kind = op.kind;
        let left = if op.conflicts > 0 { format!("{} with conflicts left. Resolve and stage them to continue.", count(op.conflicts, "file")) } else { "No conflicts left.".into() };
        Some(
            h_flex()
                .flex_none()
                .px(sz(14.))
                .py(sz(7.))
                .gap(sz(8.))
                .items_center()
                .flex_wrap()
                .bg(pal.warning.opacity(0.1))
                .border_b_1()
                .border_color(pal.border)
                .text_size(sz(tokens::text::SM))
                .child(icon("git-merge-conflict").size(sz(14.)).text_color(pal.warning))
                .child(div().font_weight(FontWeight::MEDIUM).child(format!("{} in progress", words::operation(kind))))
                .child(div().flex_1().min_w(sz(140.)).text_color(pal.text_muted).child(left))
                .child(Button::new("gg-abort").xsmall().ghost().label("Abort…").disabled(self.busy.is_some()).on_click(cx.listener(move |this, _, window, cx| this.ask_abort(kind, window, cx))))
                .child(
                    Button::new("gg-continue")
                        .xsmall()
                        .primary()
                        .label("Continue")
                        .disabled(op.conflicts > 0 || self.busy.is_some())
                        .on_click(cx.listener(move |this, _, window, cx| this.run(vec![Action::Continue(kind)], window, cx))),
                )
                .into_any_element(),
        )
    }

    /// What is running, over the bottom of the graph.
    pub fn render_busy(&self, cx: &App) -> Option<AnyElement> {
        let busy = self.busy.as_ref()?;
        let pal = tokens::p(cx);
        Some(
            div()
                .absolute()
                .bottom(sz(14.))
                .left_0()
                .w_full()
                .flex()
                .justify_center()
                .child(
                    h_flex()
                        .gap(sz(8.))
                        .px(sz(12.))
                        .py(sz(7.))
                        .items_center()
                        .rounded_full()
                        .bg(pal.raised)
                        .border_1()
                        .border_color(pal.border_strong)
                        .shadow(tokens::shadow_md(&pal))
                        .text_size(sz(tokens::text::SM))
                        .child(Spinner::new().small())
                        .child(busy.clone()),
                )
                .into_any_element(),
        )
    }
}
