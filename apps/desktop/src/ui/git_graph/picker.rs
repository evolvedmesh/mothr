//! The Branches dropdown: every branch to show, some of them, or just one.

use super::super::kit::*;
use super::super::tokens::{self, sz};
use gpui_kit::component::{
    Sizable as _, h_flex,
    input::{Input, InputEvent, InputState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

pub enum PickerEvent {
    /// The branches to show; empty is all of them.
    Show(Vec<String>),
    Close,
}

pub struct BranchPicker {
    locals: Vec<String>,
    remotes: Vec<String>,
    current: Option<String>,
    shown: Vec<String>,
    search: Entity<InputState>,
    scroll: UniformListScrollHandle,
    _subs: Vec<Subscription>,
}

impl EventEmitter<PickerEvent> for BranchPicker {}

enum Item {
    All,
    Label(&'static str),
    Branch(String),
}

impl BranchPicker {
    pub fn new(locals: Vec<String>, remotes: Vec<String>, current: Option<String>, shown: Vec<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Find a branch"));
        search.update(cx, |s, cx| s.focus(window, cx));
        let subs = vec![cx.subscribe(&search, |this, _, ev: &InputEvent, cx| match ev {
            InputEvent::Change => cx.notify(),
            // The first match, alone.
            InputEvent::PressEnter { .. } => {
                let first = this.items(cx).into_iter().find_map(|i| if let Item::Branch(b) = i { Some(b) } else { None });
                if let Some(b) = first {
                    this.shown = vec![b];
                    cx.emit(PickerEvent::Show(this.shown.clone()));
                    cx.emit(PickerEvent::Close);
                }
            }
            _ => {}
        })];
        Self { locals, remotes, current, shown, search, scroll: UniformListScrollHandle::new(), _subs: subs }
    }

    fn items(&self, cx: &App) -> Vec<Item> {
        let q = self.search.read(cx).value().trim().to_lowercase();
        let hit = |b: &&String| q.is_empty() || b.to_lowercase().contains(&q);
        let mut out = vec![];
        if q.is_empty() {
            out.push(Item::All);
        }
        for (label, list) in [("Local", &self.locals), ("Remote", &self.remotes)] {
            let found: Vec<Item> = list.iter().filter(hit).map(|b| Item::Branch(b.clone())).collect();
            if !found.is_empty() {
                out.push(Item::Label(label));
                out.extend(found);
            }
        }
        out
    }

    fn click(&mut self, branch: Option<String>, only: bool, cx: &mut Context<Self>) {
        match branch {
            None => self.shown.clear(),
            Some(b) if only => self.shown = vec![b],
            Some(b) => match self.shown.iter().position(|s| *s == b) {
                Some(i) => {
                    self.shown.remove(i);
                }
                None => self.shown.push(b),
            },
        }
        cx.emit(PickerEvent::Show(self.shown.clone()));
        cx.notify();
    }
}

impl Render for BranchPicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = tokens::p(cx);
        let n = self.items(cx).len();
        v_flex()
            .id("gg-picker")
            .occlude()
            .w(sz(300.))
            .rounded(sz(tokens::radius::MD))
            .bg(pal.raised)
            .border_1()
            .border_color(pal.border_strong)
            .shadow(tokens::shadow_md(&pal))
            .on_mouse_down_out(cx.listener(|_, _, _, cx| cx.emit(PickerEvent::Close)))
            .child(div().p(sz(8.)).border_b_1().border_color(pal.border).child(Input::new(&self.search).small().prefix(icon("search").small())))
            .child(
                uniform_list(
                    "gg-picker-list",
                    n,
                    cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                        let items = this.items(cx);
                        range.filter_map(|i| items.get(i).map(|item| this.render_item(i, item, cx))).collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.scroll)
                .h(sz(26. * n.clamp(1, 13) as f32))
                .my(sz(4.)),
            )
            .when(n == 0, |d| d.child(div().px(sz(12.)).pb(sz(10.)).text_size(sz(tokens::text::SM)).text_color(pal.text_faint).child("No branch with this name")))
            .child(
                div().px(sz(12.)).py(sz(6.)).border_t_1().border_color(pal.border).text_size(sz(tokens::text::XS)).text_color(pal.text_faint).child("Click to add or remove, double-click for just one"),
            )
    }
}

impl BranchPicker {
    fn render_item(&self, i: usize, item: &Item, cx: &mut Context<Self>) -> AnyElement {
        let pal = tokens::p(cx);
        let row = h_flex().id(("gg-pick-branch", i)).w_full().h(sz(26.)).px(sz(12.)).gap(sz(8.)).items_center().text_size(sz(tokens::text::SM));
        let (label, branch) = match item {
            Item::Label(l) => return row.text_size(sz(tokens::text::XS)).text_color(pal.text_faint).child(*l).into_any_element(),
            Item::All => ("Show all".to_string(), None),
            Item::Branch(b) => (b.clone(), Some(b.clone())),
        };
        let on = match &branch {
            None => self.shown.is_empty(),
            Some(b) => self.shown.contains(b),
        };
        let current = branch.is_some() && branch == self.current;
        row.cursor_pointer()
            .hover(move |d| d.bg(pal.surface_hover))
            .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| this.click(branch.clone(), ev.click_count() == 2, cx)))
            .child(div().w(sz(13.)).flex_none().when(on, |d| d.child(icon("check").size(sz(13.)).text_color(pal.brand))))
            .child(div().flex_1().min_w_0().truncate().when(current, |d| d.font_weight(FontWeight::SEMIBOLD)).child(label))
            .when(current, |d| d.child(div().text_size(sz(tokens::text::XS)).text_color(pal.text_faint).child("checked out")))
            .into_any_element()
    }
}
