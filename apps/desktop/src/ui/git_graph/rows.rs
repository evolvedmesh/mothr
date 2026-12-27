//! The table: its headers, a row per commit and the labels of branches, tags and stashes.

use super::super::kit::*;
use super::super::tokens::{self, sz};
use super::draw::{self, Dot, LANE_W, PAD, ROW_H, Rows};
use super::menus::Target;
use super::text::{self, Mark, Rich};
use super::words::{count, short};
use super::{Column, Drag, GitGraph, Sel};
use gpui_kit::component::{Sizable as _, h_flex, tooltip::Tooltip, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use mothr_git::{Commit, RefKind};
use std::ops::Range;

fn local(t: i64) -> Option<chrono::DateTime<chrono::Local>> {
    chrono::DateTime::from_timestamp(t, 0).map(|d| d.with_timezone(&chrono::Local))
}

pub fn day(t: i64) -> String {
    local(t).map(|d| d.format("%b %d, %Y").to_string()).unwrap_or_default()
}

fn minute(t: i64) -> String {
    local(t).map(|d| d.format("%b %d, %Y %H:%M").to_string()).unwrap_or_default()
}

pub fn full_time(t: i64) -> String {
    local(t).map(|d| format!("{} ({})", d.format("%a, %b %d, %Y %H:%M:%S %:z"), relative_time(d.with_timezone(&chrono::Utc)))).unwrap_or_default()
}

/// A label at a commit: a local branch with the remotes that are at the same place, a remote
/// branch on its own, a tag or a stash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Label {
    pub kind: LabelKind,
    pub name: String,
    /// The remotes whose branch of this name is here too.
    pub remotes: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum LabelKind {
    /// HEAD, on no branch.
    Detached,
    Branch,
    Remote,
    Tag,
    Stash,
}

/// The labels of a commit: branches first (a remote's copy of one joins it), then remote
/// branches, then tags.
pub fn labels(c: &Commit, remotes: &[String]) -> Vec<Label> {
    let mut out: Vec<Label> = vec![];
    for r in &c.refs {
        match r.kind {
            RefKind::Head if r.name == "HEAD" => out.push(Label { kind: LabelKind::Detached, name: "HEAD".into(), remotes: vec![] }),
            RefKind::Head | RefKind::Branch => {
                let on = remotes.iter().filter(|m| c.refs.iter().any(|x| x.kind == RefKind::Remote && x.name.strip_prefix(m.as_str()).and_then(|n| n.strip_prefix('/')) == Some(r.name.as_str())));
                out.push(Label { kind: LabelKind::Branch, name: r.name.clone(), remotes: on.cloned().collect() });
            }
            _ => {}
        }
    }
    for r in c.refs.iter().filter(|r| r.kind == RefKind::Remote) {
        if !out.iter().any(|l| l.remotes.iter().any(|m| format!("{m}/{}", l.name) == r.name)) {
            out.push(Label { kind: LabelKind::Remote, name: r.name.clone(), remotes: vec![] });
        }
    }
    out.extend(c.refs.iter().filter(|r| r.kind == RefKind::Tag).map(|r| Label { kind: LabelKind::Tag, name: r.name.clone(), remotes: vec![] }));
    // Git has its own order; by kind and name is easier to find one in. What is checked out leads.
    let current = c.refs.iter().find(|r| r.kind == RefKind::Head).map(|r| r.name.clone());
    out.sort_by_cached_key(|l| (l.kind, Some(&l.name) != current.as_ref(), l.name.clone()));
    out
}

/// `rich` text with the parts at `found` marked as search matches.
pub fn styled(r: Rich, found: &[Range<usize>], pal: &tokens::Palette) -> StyledText {
    let marks = r.marks.into_iter().map(|(range, m)| {
        let style = match m {
            Mark::Bold => HighlightStyle { font_weight: Some(FontWeight::SEMIBOLD), ..Default::default() },
            Mark::Italic => HighlightStyle { font_style: Some(FontStyle::Italic), ..Default::default() },
            Mark::Code => HighlightStyle { background_color: Some(pal.text.opacity(0.09)), ..Default::default() },
        };
        (range, style)
    });
    let links = r.links.into_iter().map(|(range, _)| (range, HighlightStyle { color: Some(pal.info), ..Default::default() }));
    let found = found.iter().map(|range| (range.clone(), HighlightStyle { background_color: Some(pal.warning.opacity(0.35)), ..Default::default() }));
    let all: Vec<_> = combine_highlights(combine_highlights(marks, links).collect::<Vec<_>>(), found).collect();
    StyledText::new(r.text).with_highlights(all)
}

/// Widths of the columns after the description; 0 for a hidden one.
#[derive(Clone, Copy)]
pub struct Widths {
    pub graph: Pixels,
    pub date: Pixels,
    pub author: Pixels,
    pub hash: Pixels,
}

impl GitGraph {
    /// Column widths as set, or as they fit: a narrow panel leaves out the less telling columns.
    pub fn widths(&self) -> Widths {
        let p = &self.prefs;
        let total = self.width();
        let room = |min: f32| total >= sz(min);
        let own = sz(PAD * 2. + LANE_W * self.lanes.cols.saturating_sub(1) as f32);
        let graph = p.graph_width.map(sz).unwrap_or_else(|| own.min(total * 0.32)).clamp(sz(PAD * 2.), total * 0.6);
        let col = |on: bool, min: f32, set: Option<f32>, default: f32| if on && room(min) { sz(set.unwrap_or(default).clamp(48., 400.)) } else { px(0.) };
        Widths { graph, date: col(p.show_date, 480., p.date_width, 128.), author: col(p.show_author, 640., p.author_width, 118.), hash: col(p.show_hash, 560., p.hash_width, 74.) }
    }

    pub fn render_header(&self, w: Widths, cx: &mut Context<Self>) -> AnyElement {
        let pal = tokens::p(cx);
        // A thin grip on the edge a column is resized by.
        let grip = |col: Column, now: Pixels, cx: &mut Context<Self>| {
            div()
                .id(ElementId::Name(format!("gg-grip-{col:?}").into()))
                .absolute()
                .top_0()
                .h_full()
                .w(sz(9.))
                .map(|d| if col == Column::Graph { d.right(sz(-4.)) } else { d.left(sz(-4.)) })
                .flex()
                .justify_center()
                .cursor_col_resize()
                .group("grip")
                .child(div().w(px(1.)).h_full().bg(pal.border).group_hover("grip", |d| d.w(sz(2.)).bg(pal.brand)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.drag = Some(Drag { what: col, from: ev.position, was: now });
                        cx.notify();
                    }),
                )
        };
        let cell = |label: &'static str| div().relative().flex_none().h_full().flex().items_center().px(sz(8.)).child(label);
        h_flex()
            .id("gg-header")
            .flex_none()
            .h(sz(26.))
            .items_center()
            .border_b_1()
            .border_color(pal.border)
            .text_size(sz(tokens::text::XS))
            .text_color(pal.text_faint)
            .on_mouse_down(MouseButton::Right, cx.listener(|this, ev: &MouseDownEvent, window, cx| this.open_menu(Target::Columns, ev.position, window, cx)))
            .child(cell(if w.graph > sz(48.) { "Graph" } else { "" }).w(w.graph).pl(sz(12.)).child(grip(Column::Graph, w.graph, cx)))
            .child(cell("Description").flex_1().min_w_0())
            .when(w.date > px(0.), |d| d.child(cell("Date").w(w.date).child(grip(Column::Date, w.date, cx))))
            .when(w.author > px(0.), |d| d.child(cell("Author").w(w.author).child(grip(Column::Author, w.author, cx))))
            .when(w.hash > px(0.), |d| d.child(cell("Commit").w(w.hash).child(grip(Column::Hash, w.hash, cx))))
            .into_any_element()
    }

    /// Rows: the uncommitted changes, if any, then the commits.
    pub fn offset(&self) -> usize {
        usize::from(self.snap.uncommitted.files > 0)
    }

    pub fn row_count(&self) -> usize {
        self.offset() + self.snap.commits.len()
    }

    pub fn sel_at(&self, row: usize) -> Option<Sel> {
        if row < self.offset() { Some(Sel::Uncommitted) } else { self.snap.commits.get(row - self.offset()).map(|c| Sel::Commit(c.hash.clone())) }
    }

    pub fn row_of(&self, sel: &Sel) -> Option<usize> {
        match sel {
            Sel::Uncommitted => (self.offset() > 0).then_some(0),
            Sel::Commit(h) => self.index.get(h).map(|i| i + self.offset()),
        }
    }

    pub fn geometry(&self) -> Rows {
        let open = self.open.as_ref().and_then(|s| self.row_of(s)).map(|r| (r, self.details_height()));
        Rows { row_h: sz(ROW_H), open }
    }

    pub fn dot(&self, row: usize) -> Dot {
        if row < self.offset() {
            return Dot::Open;
        }
        let Some(c) = self.snap.commits.get(row - self.offset()) else { return Dot::Commit };
        if self.snap.head.as_ref() == Some(&c.hash) {
            Dot::Head
        } else if self.snap.stash_of(&c.hash).is_some() {
            Dot::Stash
        } else {
            Dot::Commit
        }
    }

    /// A menu or a question is over the rows: their tooltips would be in its way.
    fn covered(&self) -> bool {
        self.menu.is_open() || self.dialog.is_some() || self.drag.is_some()
    }

    pub fn render_row(&self, row: usize, top: Pixels, w: Widths, cx: &mut Context<Self>) -> AnyElement {
        let pal = tokens::p(cx);
        let Some(sel) = self.sel_at(row) else { return div().into_any_element() };
        let commit = row.checked_sub(self.offset()).and_then(|i| self.snap.commits.get(i));
        let open = self.open.as_ref() == Some(&sel);
        let against = self.against.as_ref() == Some(&sel);
        let stash = commit.and_then(|c| self.snap.stash_of(&c.hash));
        let target = match (commit, stash) {
            (None, _) => Target::Uncommitted,
            (Some(c), Some(_)) => Target::Stash(c.hash.clone()),
            (Some(c), None) => Target::Commit(c.hash.clone()),
        };
        let menu_here = self.menu.is_open() && self.menu_on.as_ref() == Some(&target);
        let found = self.find.as_ref().is_some_and(|f| f.at_row() == Some(row));
        let is_head = commit.is_some_and(|c| self.snap.head.as_ref() == Some(&c.hash));
        // Merges say little on their own: they step back.
        let quiet = commit.is_some_and(|c| c.parents.len() > 1) && !is_head;
        let strong = commit.is_none() || (is_head && self.offset() == 0);
        let color = self.lanes.nodes.get(row).map(|n| draw::lane_color(&pal, n.color)).unwrap_or(pal.text_faint);
        let node_x = self.lanes.nodes.get(row).map(|n| draw::lane_x(n.col)).unwrap_or_default();
        let click = sel.clone();
        let line = h_flex()
            .id(("gg-row", row))
            .absolute()
            .left_0()
            .top(top)
            .w_full()
            .h(sz(ROW_H))
            .items_center()
            .cursor_pointer()
            .text_size(sz(tokens::text::SM))
            .map(|d| {
                if open {
                    d.bg(pal.brand_soft)
                } else if against {
                    d.bg(pal.info.opacity(0.14))
                } else if found {
                    d.bg(pal.warning.opacity(0.14))
                } else if menu_here {
                    d.bg(pal.surface_hover)
                } else {
                    d.hover(move |d| d.bg(pal.surface_hover))
                }
            })
            .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                if *over {
                    this.hover = Some(row);
                    cx.notify();
                } else if this.hover == Some(row) {
                    this.hover = None;
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                this.focus.focus(window, cx);
                let m = ev.modifiers();
                if (m.shift || m.control || m.platform) && this.open.is_some() {
                    this.compare_with(click.clone(), window, cx);
                } else if this.open.as_ref() == Some(&click) && this.against.is_none() {
                    this.close_details(cx);
                } else {
                    this.open_details(click.clone(), cx);
                }
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                this.open_menu(target.clone(), ev.position, window, cx)
            }));
        let line = match commit {
            // Drag it into a message to reference it.
            Some(c) => line.on_drag(
                super::super::commit_ref::CommitRef { repo: self.repo.clone(), hash: c.hash.clone(), subject: c.subject.clone(), author: c.author.clone(), date: day(c.time) },
                |r, _, _, cx| cx.new(|_| r.clone()),
            ),
            None => line,
        };
        let me = cx.entity().downgrade();
        let dot = div()
            .id(("gg-dot", row))
            .absolute()
            .left(node_x - sz(8.))
            .top(sz(ROW_H / 2. - 8.))
            .size(sz(16.))
            .when(node_x < w.graph && commit.is_some() && !self.covered(), |d| {
                d.tooltip(move |window, cx| {
                    let me = me.clone();
                    Tooltip::element(move |_, cx| me.upgrade().map(|e| e.read(cx).render_included(row, cx)).unwrap_or_else(|| div().into_any_element())).build(window, cx)
                })
            });
        let faint = |d: Div| d.flex_none().truncate().px(sz(8.)).text_size(sz(tokens::text::XS)).text_color(if quiet { pal.text_faint } else { pal.text_muted });
        let (subject, ranges) = match commit {
            Some(c) => {
                let r = text::rich(&c.subject, None, &|_| None);
                let ranges = self.find.as_ref().map(|f| f.ranges(&r.text)).unwrap_or_default();
                (r, ranges)
            }
            None => (Rich { text: format!("Uncommitted changes ({})", self.snap.uncommitted.files), ..Default::default() }, vec![]),
        };
        let mut chips: Vec<AnyElement> = vec![];
        if let Some(s) = stash {
            chips.push(self.render_label(row, &Label { kind: LabelKind::Stash, name: s.name.clone(), remotes: vec![] }, &s.hash, color, cx));
        }
        if let Some(c) = commit {
            chips.extend(labels(c, &self.snap.remotes).iter().map(|l| self.render_label(row, l, &c.hash, color, cx)));
        }
        line.child(div().relative().w(w.graph).h_full().flex_none().child(dot))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_hidden()
                    .px(sz(8.))
                    .gap(sz(6.))
                    .items_center()
                    .children(chips)
                    .child(div().min_w_0().truncate().when(quiet, |d| d.text_color(pal.text_faint)).when(strong, |d| d.font_weight(FontWeight::SEMIBOLD)).child(styled(subject, &ranges, &pal))),
            )
            .when(w.date > px(0.), |d| d.child(faint(div()).w(w.date).child(commit.map(|c| minute(c.time)).unwrap_or_default())))
            .when(w.author > px(0.), |d| d.child(faint(div()).w(w.author).child(commit.map(|c| c.author.clone()).unwrap_or_default())))
            .when(w.hash > px(0.), |d| d.child(faint(div()).w(w.hash).font_family(tokens::FONT_MONO).child(commit.map(|c| short(&c.hash)).unwrap_or_default())))
            .into_any_element()
    }

    /// A branch, tag or stash label. Double-click one to check it out, right-click for its menu;
    /// each remote named on a branch's label is that remote's branch, with a menu of its own.
    fn render_label(&self, row: usize, l: &Label, hash: &str, color: Hsla, cx: &mut Context<Self>) -> AnyElement {
        let pal = tokens::p(cx);
        let current = match l.kind {
            LabelKind::Branch => self.snap.branch.as_ref() == Some(&l.name),
            LabelKind::Detached => true,
            _ => false,
        };
        let (icon_name, target) = match l.kind {
            LabelKind::Detached => ("git-commit-horizontal", Target::Commit(hash.to_string())),
            LabelKind::Branch => ("git-branch", Target::Branch(l.name.clone())),
            LabelKind::Remote => ("cloud", Target::Remote(l.name.clone())),
            LabelKind::Tag => ("tag", Target::Tag(l.name.clone())),
            LabelKind::Stash => ("archive", Target::Stash(hash.to_string())),
        };
        let local = (l.kind == LabelKind::Branch).then(|| self.snap.local(&l.name)).flatten();
        let mut tip = match l.kind {
            LabelKind::Detached => "Checked out, on no branch".to_string(),
            LabelKind::Branch if current => format!("{} is checked out", l.name),
            LabelKind::Branch | LabelKind::Remote => "Double-click to check out".into(),
            LabelKind::Tag => format!("Tag {}", l.name),
            LabelKind::Stash => format!("Stash {}", l.name),
        };
        if let Some(b) = local {
            if let Some(up) = b.upstream.as_ref().filter(|_| b.behind + b.ahead > 0) {
                let both = [(b.behind, "behind"), (b.ahead, "ahead of")].iter().filter(|x| x.0 > 0).map(|(n, w)| format!("{} {w}", count(*n, "commit"))).collect::<Vec<_>>().join(", ");
                tip = format!("{tip}. {both} {up}");
            }
            if b.gone {
                tip = format!("{tip}. Its remote branch was deleted");
            }
            if let Some(tree) = &b.worktree {
                tip = format!("{tip}. In the worktree {tree}");
            }
        }
        let covered = self.covered();
        let busy = self.busy_on.as_ref() == Some(&target);
        let marked = self.menu.is_open() && self.menu_on.as_ref() == Some(&target);
        let found = self.find.as_ref().map(|f| f.ranges(&l.name)).unwrap_or_default();
        // One part of the label: the branch itself, or a remote it is on.
        let part = |key: String, target: Target, cx: &mut Context<Self>| {
            let double = target.clone();
            h_flex()
                .id(ElementId::Name(key.into()))
                .h_full()
                .items_center()
                .gap(sz(4.))
                .px(sz(5.))
                .hover(move |d| d.bg(color.opacity(0.18)))
                .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                    // Not a click on the row: its details would push the label away under a
                    // double-click.
                    cx.stop_propagation();
                    if ev.click_count() == 2 {
                        this.double_click(&double, window, cx);
                    }
                }))
                .on_mouse_down(MouseButton::Right, cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.open_menu(target.clone(), ev.position, window, cx)
                }))
        };
        let name = Rich { text: l.name.clone(), ..Default::default() };
        let key = format!("gg-label-{row}-{:?}-{}", l.kind, l.name);
        // The border and the lines between the parts belong to the label too, not to the commit.
        let edge = target.clone();
        let mut chip = h_flex()
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                this.open_menu(edge.clone(), ev.position, window, cx)
            }))
            .flex_none()
            .h(sz(18.))
            .items_center()
            .overflow_hidden()
            .rounded(sz(tokens::radius::XS))
            .border_1()
            .border_color(color.opacity(if current || marked { 0.95 } else { 0.42 }))
            .bg(color.opacity(if current { 0.26 } else { 0.1 }))
            .text_size(sz(tokens::text::XS))
            .text_color(pal.text)
            .child(
                part(key.clone(), target, cx)
                    .when(!covered, |d| d.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx)))
                    .when(current, |d| d.font_weight(FontWeight::SEMIBOLD))
                    .child(if busy { gpui_kit::component::spinner::Spinner::new().with_size(gpui_kit::component::Size::Size(sz(10.))).into_any_element() } else { icon(icon_name).size(sz(10.)).text_color(color).into_any_element() })
                    .child(styled(name, &found, &pal))
                    .when_some(local.filter(|b| b.worktree.is_some()), |d, _| d.child(icon("folder-git-2").size(sz(10.)).text_color(pal.text_muted)))
                    .when_some(local.filter(|b| b.behind > 0), |d, b| d.child(div().text_color(pal.warning).child(format!("↓{}", b.behind))))
                    .when_some(local.filter(|b| b.ahead > 0), |d, b| d.child(div().text_color(pal.text_muted).child(format!("↑{}", b.ahead)))),
            );
        for r in &l.remotes {
            let full = format!("{r}/{}", l.name);
            let tip = format!("{full} is here too");
            let marked = self.menu.is_open() && self.menu_on.as_ref() == Some(&Target::Remote(full.clone()));
            chip = chip.child(div().w(px(1.)).h_full().bg(color.opacity(0.42))).child(
                part(format!("{key}@{r}"), Target::Remote(full), cx)
                    .text_color(pal.text_muted)
                    .italic()
                    .when(marked, |d| d.bg(color.opacity(0.18)))
                    .when(!covered, |d| d.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx)))
                    .child(r.clone()),
            );
        }
        chip.into_any_element()
    }

    /// Whether HEAD has this commit, and which branches, tags and stashes do.
    fn render_included(&self, row: usize, cx: &App) -> AnyElement {
        let pal = tokens::p(cx);
        let Some(c) = row.checked_sub(self.offset()).and_then(|i| self.snap.commits.get(i)) else { return div().into_any_element() };
        let with = self.descendants(row);
        let mut lists: [(&str, Vec<String>); 3] = [("Branches", vec![]), ("Tags", vec![]), ("Stashes", vec![])];
        let mut in_head = false;
        for c in self.snap.commits.iter().zip(&with[self.offset()..]).filter(|x| *x.1).map(|x| x.0) {
            in_head |= self.snap.head.as_ref() == Some(&c.hash);
            for l in labels(c, &self.snap.remotes) {
                let name = if l.remotes.is_empty() { l.name.clone() } else { format!("{} ({})", l.name, l.remotes.join(", ")) };
                match l.kind {
                    LabelKind::Branch | LabelKind::Remote => lists[0].1.push(name),
                    LabelKind::Tag => lists[1].1.push(name),
                    _ => {}
                }
            }
            if let Some(s) = self.snap.stash_of(&c.hash) {
                lists[2].1.push(s.name.clone());
            }
        }
        const MOST: usize = 12;
        v_flex()
            .max_w(sz(340.))
            .py(sz(2.))
            .gap(sz(6.))
            .text_size(sz(tokens::text::XS))
            .child(
                h_flex()
                    .gap(sz(6.))
                    .items_center()
                    .child(div().font_family(tokens::FONT_MONO).font_weight(FontWeight::SEMIBOLD).child(short(&c.hash)))
                    .child(icon(if in_head { "check" } else { "x" }).size(sz(11.)).text_color(if in_head { pal.success } else { pal.text_faint }))
                    .child(div().text_color(pal.text_muted).child(if in_head { "Included in HEAD" } else { "Not included in HEAD" })),
            )
            .children(lists.into_iter().filter(|l| !l.1.is_empty()).map(|(what, names)| {
                let more = names.len().saturating_sub(MOST);
                v_flex()
                    .gap(sz(3.))
                    .child(div().text_color(pal.text_faint).child(what.to_string()))
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap(sz(4.))
                            .children(names.into_iter().take(MOST).map(|n| div().px(sz(5.)).rounded(sz(tokens::radius::XS)).border_1().border_color(pal.border_strong).child(n)))
                            .when(more > 0, |d| d.child(div().text_color(pal.text_faint).child(format!("+{more} more")))),
                    )
            }))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{LabelKind, labels};
    use mothr_git::{Commit, RefKind, RefLabel};

    fn commit(refs: &[(RefKind, &str)]) -> Commit {
        Commit {
            hash: "h".into(),
            parents: vec![],
            author: String::new(),
            email: String::new(),
            time: 0,
            refs: refs.iter().map(|(kind, name)| RefLabel { kind: *kind, name: name.to_string() }).collect(),
            subject: String::new(),
        }
    }

    #[test]
    fn a_branch_and_its_remotes_are_one_label() {
        let c = commit(&[
            (RefKind::Tag, "v1"),
            (RefKind::Remote, "origin/dev"),
            (RefKind::Head, "dev"),
            (RefKind::Remote, "fork/dev"),
            (RefKind::Remote, "origin/other"),
            (RefKind::Branch, "feat/x"),
            (RefKind::Remote, "origin/feat/x"),
        ]);
        let got: Vec<(LabelKind, String, String)> = labels(&c, &["origin".into(), "fork".into()]).into_iter().map(|l| (l.kind, l.name, l.remotes.join(","))).collect();
        let l = |k, n: &str, r: &str| (k, n.to_string(), r.to_string());
        assert_eq!(
            got,
            [
                l(LabelKind::Branch, "dev", "origin,fork"),
                l(LabelKind::Branch, "feat/x", "origin"),
                l(LabelKind::Remote, "origin/other", ""),
                l(LabelKind::Tag, "v1", ""),
            ]
        );
    }

    #[test]
    fn a_remote_branch_elsewhere_stays_on_its_own() {
        let c = commit(&[(RefKind::Remote, "origin/dev"), (RefKind::Head, "HEAD")]);
        let got: Vec<LabelKind> = labels(&c, &["origin".into()]).into_iter().map(|l| l.kind).collect();
        assert_eq!(got, [LabelKind::Detached, LabelKind::Remote]);
    }
}
