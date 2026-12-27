//! Settings → Repos: the folders scanned for them, the branches chats start from, GitHub.

use super::*;
use gpui_kit::component::{Sizable as _, button::{Button, ButtonVariants as _}, input::Input};

impl SettingsView {
    fn add_root(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hub = self.store.read(cx).hub.clone();
        let computer = self.store.read(cx).computer_name.clone();
        let weak = cx.entity().downgrade();
        crate::ui::folder::pick(&hub, computer, "Add a folder to scan for repos", window, cx, move |path, _, cx| {
            weak.update(cx, |this, cx| {
                this.update(cx, |s| {
                    if !s.project_roots.contains(&path) {
                        s.project_roots.push(path);
                    }
                })
            })
            .ok();
        });
    }

    pub(super) fn render_repos(&mut self, s: &Settings, cx: &mut Context<Self>) -> AnyElement {
        let pal = tokens::p(cx);
        let found = match self.store.read(cx).project_count {
            Some(n) => format!("{n} repos found. Mothr scans these folders, and the folders your agents have worked in."),
            None => "Scanning…".into(),
        };
        let mut roots: Vec<AnyElement> = vec![];
        for (i, r) in s.project_roots.iter().enumerate() {
            roots.push(
                h_flex()
                    .gap(sz(10.))
                    .items_center()
                    .child(icon("folder").flex_none().size(sz(14.)).text_color(pal.text_faint))
                    .child(div().flex_1().min_w_0().truncate().text_size(sz(tokens::text::BASE)).child(tildify(r)))
                    .child(Button::new(SharedString::from(format!("rm-root-{i}"))).ghost().small().icon(icon("x")).tooltip("Stop scanning this folder").on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.update(cx, |s| {
                                if i < s.project_roots.len() {
                                    s.project_roots.remove(i);
                                }
                            })
                        },
                    )))
                    .into_any_element(),
            );
        }
        let add = Button::new("add-root").small().outline().icon(icon("plus")).label("Add folder").on_click(cx.listener(|this, _, window, cx| this.add_root(window, cx)));
        let folders = v_flex().gap(sz(8.)).when(!roots.is_empty(), |d| d.child(rows(roots, cx))).child(h_flex().child(add));

        let branches = [
            row("Base branches", "Where new chats start from; commas, best first", div().w(sz(260.)).child(Input::new(&self.base_input).small()), cx),
            self.toggle(
                "warn-branch",
                "Check the branch before a chat",
                "Offer to switch and pull when a repo isn’t on a base branch",
                s.warn_off_base_branch,
                |s, v| s.warn_off_base_branch = v,
                cx,
            ),
            self.toggle(
                "worktree-default",
                "Worktree for each chat",
                "New chats in a git repo get a branch and folder of their own; the new-chat box can still say otherwise",
                s.worktree_by_default,
                |s, v| s.worktree_by_default = v,
                cx,
            ),
        ];
        let actions = self.toggle(
            "github-actions",
            "GitHub Actions",
            "Show a repo’s runs through the gh CLI and tell its chats when one finishes",
            s.github_actions,
            |s, v| s.github_actions = v,
            cx,
        );

        groups()
            .child(group("Folders", found, folders, cx))
            .child(group("Branches", "", rows(branches, cx), cx))
            .child(group("GitHub", "", rows([actions], cx), cx))
            .into_any_element()
    }
}
