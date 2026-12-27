//! The questions the graph asks before it does something, and what it says when that failed.

use super::super::kit::*;
use super::super::tokens::{self, sz};
use super::text::{self, Mark};
use super::words::{self, count, here, short};
use super::{GitGraph, GitGraphEvent};
use gpui_kit::component::{
    Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    h_flex,
    input::{Input, InputEvent, InputState},
    radio::Radio,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use mothr_git::{Action, OperationKind, ResetMode};
use std::rc::Rc;

type Run = Rc<dyn Fn(&mut GitGraph, &Values, &mut Window, &mut Context<GitGraph>)>;

/// What was filled in, by the field's place.
pub struct Values(Vec<Value>);

enum Value {
    Text(String),
    On(bool),
    Pick(usize),
}

impl Values {
    pub fn text(&self, i: usize) -> String {
        match self.0.get(i) {
            Some(Value::Text(t)) => t.clone(),
            _ => String::new(),
        }
    }

    pub fn on(&self, i: usize) -> bool {
        matches!(self.0.get(i), Some(Value::On(true)))
    }

    pub fn pick(&self, i: usize) -> usize {
        match self.0.get(i) {
            Some(Value::Pick(p)) => *p,
            _ => 0,
        }
    }
}

/// What a text field takes.
#[derive(Clone, Copy, PartialEq)]
enum Takes {
    Anything,
    Something,
    /// A name git accepts for a branch, tag or remote.
    Name,
}

enum Kind {
    Text { input: Entity<InputState>, takes: Takes },
    Check(bool),
    Pick { options: Vec<(String, &'static str)>, at: usize },
}

struct Field {
    label: String,
    hint: Option<&'static str>,
    kind: Kind,
}

#[derive(Clone, Copy, PartialEq)]
enum Look {
    Primary,
    Danger,
    Plain,
}

struct Answer {
    label: String,
    look: Look,
    run: Run,
}

/// One question. Its first answer is what Enter gives.
pub struct Dialog {
    /// `**bold**` around the names in it.
    text: String,
    note: Option<String>,
    /// What git said, word for word.
    output: Option<String>,
    fields: Vec<Field>,
    answers: Vec<Answer>,
    dismiss: &'static str,
    pub running: bool,
    subs: Vec<Subscription>,
}

impl Dialog {
    pub fn new(text: impl Into<String>) -> Self {
        Self { text: text.into(), note: None, output: None, fields: vec![], answers: vec![], dismiss: "Cancel", running: false, subs: vec![] }
    }

    fn note(mut self, note: impl Into<String>) -> Self {
        self.note = Some(note.into());
        self
    }

    fn check(mut self, label: impl Into<String>, on: bool, hint: Option<&'static str>) -> Self {
        self.fields.push(Field { label: label.into(), hint, kind: Kind::Check(on) });
        self
    }

    fn pick(mut self, label: impl Into<String>, options: Vec<(String, &'static str)>, at: usize) -> Self {
        self.fields.push(Field { label: label.into(), hint: None, kind: Kind::Pick { options, at } });
        self
    }

    fn input(mut self, label: impl Into<String>, value: &str, placeholder: &'static str, takes: Takes, window: &mut Window, cx: &mut Context<GitGraph>) -> Self {
        let value = value.to_string();
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder).default_value(value));
        self.subs.push(cx.subscribe_in(&input, window, |this, _, ev: &InputEvent, window, cx| match ev {
            InputEvent::PressEnter { .. } => this.answer(0, window, cx),
            InputEvent::Change => cx.notify(),
            _ => {}
        }));
        self.fields.push(Field { label: label.into(), hint: None, kind: Kind::Text { input, takes } });
        self
    }

    fn answer(mut self, label: impl Into<String>, look: Look, run: impl Fn(&mut GitGraph, &Values, &mut Window, &mut Context<GitGraph>) + 'static) -> Self {
        self.answers.push(Answer { label: label.into(), look, run: Rc::new(run) });
        self
    }

    /// An answer that runs actions.
    pub fn does(self, label: impl Into<String>, actions: impl Fn(&Values) -> Vec<Action> + 'static) -> Self {
        self.answer(label, Look::Primary, move |t, v, window, cx| t.run(actions(v), window, cx))
    }

    pub fn does_harm(self, label: impl Into<String>, actions: impl Fn(&Values) -> Vec<Action> + 'static) -> Self {
        self.answer(label, Look::Danger, move |t, v, window, cx| t.run(actions(v), window, cx))
    }

    pub fn or_does(self, label: impl Into<String>, actions: impl Fn(&Values) -> Vec<Action> + 'static) -> Self {
        self.answer(label, Look::Plain, move |t, v, window, cx| t.run(actions(v), window, cx))
    }

    fn values(&self, cx: &App) -> Values {
        Values(
            self.fields
                .iter()
                .map(|f| match &f.kind {
                    Kind::Text { input, .. } => Value::Text(input.read(cx).value().trim().to_string()),
                    Kind::Check(on) => Value::On(*on),
                    Kind::Pick { at, .. } => Value::Pick(*at),
                })
                .collect(),
        )
    }

    /// Why it can't be answered yet: `Some("")` when a name is just missing.
    fn missing(&self, cx: &App) -> Option<&'static str> {
        self.fields.iter().find_map(|f| match &f.kind {
            Kind::Text { input, takes } => {
                let value = input.read(cx).value();
                let v = value.trim();
                match takes {
                    Takes::Anything => None,
                    _ if v.is_empty() => Some(""),
                    Takes::Name if !valid_name(v) => Some("Git doesn't take this name: no spaces, and none of ~ ^ : ? * [ \\ or two dots in a row."),
                    _ => None,
                }
            }
            _ => None,
        })
    }
}

fn valid_name(n: &str) -> bool {
    mothr_git::check_ref(n).is_ok()
        && !n.contains("//")
        && !n.contains("@{")
        && !n.starts_with(['/', '.'])
        && !n.ends_with(['/', '.'])
        && !n.ends_with(".lock")
        && !n.contains("/.")
        && n != "@"
        && !n.chars().any(char::is_control)
}

/// What is merged or pulled in, for its question.
#[derive(Clone, Copy, PartialEq)]
pub enum What {
    Branch,
    Remote,
    Commit,
}

impl What {
    fn name(self) -> &'static str {
        match self {
            What::Branch => "branch",
            What::Remote => "remote branch",
            What::Commit => "commit",
        }
    }
}

impl GitGraph {
    pub fn show(&mut self, dialog: Dialog, window: &mut Window, cx: &mut Context<Self>) {
        let input = dialog.fields.iter().find_map(|f| match &f.kind {
            Kind::Text { input, .. } => Some(input.clone()),
            _ => None,
        });
        match input {
            Some(input) => {
                input.update(cx, |i, cx| i.focus(window, cx));
                // A suggestion is there to be typed over. The field takes it once it is drawn.
                window.on_next_frame(|window, _| {
                    window.on_next_frame(|window, cx| window.dispatch_action(Box::new(gpui_kit::component::input::SelectAll), cx));
                    window.refresh();
                });
            }
            // Enter and Escape answer it from here.
            None => self.focus.focus(window, cx),
        }
        self.dialog = Some(dialog);
        cx.notify();
    }

    pub fn close_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dialog.as_ref().is_some_and(|d| !d.running) {
            self.dialog = None;
            self.focus.focus(window, cx);
            cx.notify();
        }
    }

    pub fn answer(&mut self, n: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.dialog.as_ref().filter(|d| !d.running) else { return };
        if d.answers.is_empty() {
            return self.close_dialog(window, cx);
        }
        let Some(a) = d.answers.get(n) else { return };
        if d.missing(cx).is_some() {
            return;
        }
        let (run, values) = (a.run.clone(), d.values(cx));
        run(self, &values, window, cx);
    }

    // ------------------------------------------------------------------ branches

    /// Check out a local branch. One that is behind its upstream asks whether to pull too.
    pub fn check_out(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let name = name.to_string();
        let current = self.snap.branch.as_deref() == Some(name.as_str());
        let local = self.snap.local(&name).cloned().unwrap_or_default();
        let Some(upstream) = local.upstream.clone().filter(|_| local.behind > 0) else {
            if current {
                return self.say(format!("{name} is checked out already"), cx);
            }
            return self.run(vec![Action::Checkout(name)], window, cx);
        };
        let (remote, branch) = self.split_remote(&upstream);
        let mut text = format!("**{name}** is {} behind **{upstream}**.", count(local.behind, "commit"));
        if local.ahead > 0 {
            text = format!("**{name}** and **{upstream}** have gone apart: {} there, {} here.", count(local.behind, "commit"), count(local.ahead, "commit"));
        }
        let pull = Action::PullInto { remote, branch, no_ff: false, squash: false };
        let mut d = Dialog::new(text).note(if local.ahead > 0 { "Pulling merges the two." } else { "Pulling brings it up to date." });
        if current {
            d = d.does("Pull changes", move |_| vec![pull.clone()]);
        } else {
            let n = name.clone();
            d = d.does("Check out & pull changes", move |_| vec![Action::Checkout(n.clone()), pull.clone()]).or_does("Check out only", move |_| vec![Action::Checkout(name.clone())]);
        }
        self.show(d, window, cx);
    }

    /// Check out a remote branch (`origin/topic`): as a new local branch, or the one there is.
    pub fn check_out_remote(&mut self, full: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (remote, branch) = self.split_remote(full);
        if self.snap.local(&branch).is_some() {
            self.ask_existing(full, &remote, &branch, &branch, window, cx);
        } else {
            self.ask_new_local(full, &branch, window, cx);
        }
    }

    fn ask_new_local(&mut self, full: &str, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (from, (remote, branch)) = (full.to_string(), self.split_remote(full));
        let d = Dialog::new(format!("Check out **{full}** as a new local branch")).input("Name", name, "Branch name", Takes::Name, window, cx).answer("Check out branch", Look::Primary, move |t, v, window, cx| {
            let name = v.text(0);
            if t.snap.local(&name).is_some() {
                t.ask_existing(&from, &remote, &branch, &name, window, cx);
            } else {
                t.run(vec![Action::CheckoutRemote { name, from: from.clone() }], window, cx);
            }
        });
        self.show(d, window, cx);
    }

    /// The local branch for a remote one is there already.
    fn ask_existing(&mut self, full: &str, remote: &str, branch: &str, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.snap.branch.as_deref() == Some(name);
        let local = self.snap.local(name).cloned().unwrap_or_default();
        let note = match (local.upstream.as_deref() == Some(full), local.behind, local.ahead) {
            (false, ..) => format!("It doesn't track {full}."),
            (true, 0, 0) => format!("It is level with {full}, as of the last fetch."),
            (true, b, 0) => format!("It is {} behind.", count(b, "commit")),
            (true, 0, a) => format!("It is {} ahead.", count(a, "commit")),
            (true, b, a) => format!("They have gone apart: {} there, {} here. Pulling merges them.", count(b, "commit"), count(a, "commit")),
        };
        let pull = Action::PullInto { remote: remote.into(), branch: branch.into(), no_ff: false, squash: false };
        let text = if current { format!("**{name}** is checked out already.") } else { format!("There is a local branch **{name}** already.") };
        let mut d = Dialog::new(text).note(note);
        d = if current {
            d.does("Pull changes", move |_| vec![pull.clone()])
        } else {
            let n = name.to_string();
            let n2 = n.clone();
            d.does("Check out & pull changes", move |_| vec![Action::Checkout(n.clone()), pull.clone()]).or_does("Check out only", move |_| vec![Action::Checkout(n2.clone())])
        };
        let full = full.to_string();
        d = d.answer("Use another name…", Look::Plain, move |t, _, window, cx| t.ask_new_local(&full, "", window, cx));
        self.show(d, window, cx);
    }

    pub fn ask_rename(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let from = name.to_string();
        let d = Dialog::new(format!("Rename branch **{name}**"))
            .input("New name", name, "Branch name", Takes::Name, window, cx)
            .does("Rename branch", move |v| vec![Action::RenameBranch { from: from.clone(), to: v.text(0) }]);
        self.show(d, window, cx);
    }

    pub fn ask_delete_branch(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let remotes: Vec<String> = self.snap.remotes.iter().filter(|r| self.snap.branches.contains(&format!("{r}/{name}"))).cloned().collect();
        let mut d = Dialog::new(format!("Delete branch **{name}**?")).check("Force delete", false, Some("Even with commits that no other branch has."));
        if !remotes.is_empty() {
            d = d.check(format!("Delete it on {} too", remotes.join(" and ")), false, None);
        }
        let name = name.to_string();
        d = d.does_harm("Delete", move |v| {
            let mut all = vec![Action::DeleteBranch { name: name.clone(), force: v.on(0), remote: None }];
            if v.on(1) {
                all.extend(remotes.iter().map(|r| Action::DeleteRemoteBranch { remote: r.clone(), name: name.clone() }));
            }
            all
        });
        self.show(d, window, cx);
    }

    pub fn ask_delete_remote_branch(&mut self, full: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (remote, name) = self.split_remote(full);
        let d = Dialog::new(format!("Delete **{name}** on **{remote}**?"))
            .note("Everyone who uses the branch loses it.")
            .does_harm("Delete", move |_| vec![Action::DeleteRemoteBranch { remote: remote.clone(), name: name.clone() }]);
        self.show(d, window, cx);
    }

    pub fn ask_merge(&mut self, target: &str, what: What, window: &mut Window, cx: &mut Context<Self>) {
        let target = target.to_string();
        let d = Dialog::new(format!("Merge {} **{}** into **{}** (the current branch)?", what.name(), words::label(&target), here(&self.snap)))
            .check("Create a new commit even if fast-forward is possible", true, None)
            .check("Squash commits", false, Some("One ordinary commit with all the changes, instead of a merge."))
            .check("No commit", false, Some("Leave the result staged, to look over or change before committing."))
            .does("Merge", move |v| vec![Action::Merge { target: target.clone(), no_ff: v.on(0), squash: v.on(1), no_commit: v.on(2) }]);
        self.show(d, window, cx);
    }

    pub fn ask_rebase(&mut self, target: &str, what: What, window: &mut Window, cx: &mut Context<Self>) {
        let target = target.to_string();
        let mut d = Dialog::new(format!("Rebase **{}** (the current branch) on {} **{}**?", here(&self.snap), what.name(), words::label(&target)))
            .note("This rewrites the commits of the current branch.")
            .check("Ignore date", true, Some("The commits get the current time as their date. Not for an interactive rebase."));
        if self.panel {
            d = d.check("Launch interactive rebase in the terminal", false, None);
        }
        let d = d.answer("Rebase", Look::Primary, move |t, v, window, cx| {
            if v.on(1) {
                t.close_dialog(window, cx);
                // Names are checked, so there is nothing for the shell to trip over.
                if mothr_git::check_ref(&target).is_ok() {
                    cx.emit(GitGraphEvent::RunInTerminal(format!("git rebase --interactive '{}'", target.replace('\'', ""))));
                }
            } else {
                t.run(vec![if v.on(0) { Action::RebaseNow(target.clone()) } else { Action::Rebase(target.clone()) }], window, cx);
            }
        });
        self.show(d, window, cx);
    }

    pub fn ask_push(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let remotes = self.snap.remotes.clone();
        if remotes.is_empty() {
            return self.ask_no_remote(window, cx);
        }
        // Where it already goes, else origin.
        let tracked = self.snap.local(name).and_then(|b| b.upstream.as_deref()).map(|u| self.split_remote(u).0);
        let main = tracked.filter(|r| remotes.contains(r)).or_else(|| remotes.iter().find(|r| *r == "origin").cloned()).unwrap_or_else(|| remotes[0].clone());
        let mut d = Dialog::new(format!("Push branch **{name}**?"))
            .check("Set upstream", true, Some("The branch follows the one on the remote from now on."))
            .pick(
                "Push mode",
                vec![
                    ("Normal".into(), ""),
                    ("Force with lease".into(), "Overwrite the remote branch, unless someone else pushed to it."),
                    ("Force".into(), "Overwrite the remote branch, whatever is on it."),
                ],
                0,
            );
        if remotes.len() > 1 {
            for r in &remotes {
                d = d.check(format!("Push to {r}"), *r == main, None);
            }
        } else {
            d = d.note(format!("To {main}."));
        }
        let name = name.to_string();
        d = d.answer("Push", Look::Primary, move |t, v, window, cx| {
            let to: Vec<&String> = if remotes.len() > 1 { remotes.iter().enumerate().filter(|(i, _)| v.on(2 + i)).map(|(_, r)| r).collect() } else { remotes.iter().collect() };
            if to.is_empty() {
                return t.say("Choose a remote to push to".into(), cx);
            }
            let all = to.into_iter().map(|r| Action::PushBranch { branch: name.clone(), remote: r.clone(), force: v.pick(1) == 1, overwrite: v.pick(1) == 2, set_upstream: v.on(0) }).collect();
            t.run(all, window, cx);
        });
        self.show(d, window, cx);
    }

    fn ask_no_remote(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let d = Dialog::new("This repo has no remote to push to.").answer("Add a remote…", Look::Primary, |t, _, window, cx| t.ask_add_remote(window, cx));
        self.show(d, window, cx);
    }

    pub fn ask_pull(&mut self, full: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (remote, branch) = self.split_remote(full);
        let d = Dialog::new(format!("Pull remote branch **{full}** into **{}** (the current branch)?", here(&self.snap)))
            .check("Create a new commit even if fast-forward is possible", false, None)
            .check("Squash commits", false, Some("One ordinary commit with all the changes, instead of a merge."))
            .does("Pull", move |v| vec![Action::PullInto { remote: remote.clone(), branch: branch.clone(), no_ff: v.on(0), squash: v.on(1) }]);
        self.show(d, window, cx);
    }

    pub fn ask_fetch_into(&mut self, full: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (remote, branch) = self.split_remote(full);
        let d = Dialog::new(format!("Fetch **{full}** into the local branch **{branch}**?"))
            .check("Force fetch", false, Some("Reset the local branch to the remote one, whatever is on it."))
            .does("Fetch", move |v| vec![Action::FetchInto { remote: remote.clone(), branch: branch.clone(), local: branch.clone(), force: v.on(0) }]);
        self.show(d, window, cx);
    }

    // ------------------------------------------------------------------ commits

    pub fn ask_add_tag(&mut self, hash: &str, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let at = hash.to_string();
        let recent: Vec<&str> = self.snap.commits.iter().flat_map(|c| &c.refs).filter(|r| r.kind == mothr_git::RefKind::Tag).map(|r| r.name.as_str()).take(3).collect();
        let mut d = Dialog::new(format!("Add a tag to commit **{}**", short(hash)));
        if !recent.is_empty() {
            d = d.note(format!("The latest tags: {}", recent.join(", ")));
        }
        d = d
            .input("Name", name, "Tag name", Takes::Name, window, cx)
            .pick("Type", vec![("Annotated".into(), "With a message, your name and the date."), ("Lightweight".into(), "Just the name.")], 0)
            .input("Message", "", "Optional, for an annotated tag", Takes::Anything, window, cx);
        let remotes = self.snap.remotes.clone();
        if !remotes.is_empty() {
            d = d.pick("Push to remote", std::iter::once(("Don't push".to_string(), "")).chain(remotes.iter().map(|r| (r.clone(), ""))).collect(), 0);
        }
        d = d.answer("Add tag", Look::Primary, move |t, v, window, cx| {
            let name = v.text(0);
            let make = |replace| {
                let mut all = vec![Action::CreateTag { name: name.clone(), at: at.clone(), push: false, message: (v.pick(1) == 0).then(|| v.text(2)), replace }];
                if let Some(r) = v.pick(3).checked_sub(1).and_then(|i| remotes.get(i)) {
                    all.push(Action::PushTag { name: name.clone(), remote: r.clone() });
                }
                all
            };
            if t.snap.tags.contains(&name) {
                let (all, at) = (make(true), at.clone());
                let d = Dialog::new(format!("There is a tag **{name}** already. Replace it?"))
                    .does_harm("Replace the tag", move |_| all.clone())
                    .answer("Choose another name…", Look::Plain, move |t, _, window, cx| t.ask_add_tag(&at, "", window, cx));
                t.show(d, window, cx);
            } else {
                t.run(make(false), window, cx);
            }
        });
        self.show(d, window, cx);
    }

    pub fn ask_create_branch(&mut self, hash: &str, window: &mut Window, cx: &mut Context<Self>) {
        let at = hash.to_string();
        let d = Dialog::new(format!("Create a branch at commit **{}**", short(hash))).input("Name", "", "Branch name", Takes::Name, window, cx).check("Check out", false, None).answer(
            "Create branch",
            Look::Primary,
            move |t, v, window, cx| {
                let (name, checkout) = (v.text(0), v.on(1));
                let make = |replace| Action::CreateBranch { name: name.clone(), at: at.clone(), checkout, replace };
                if t.snap.local(&name).is_some() {
                    let (make, at) = (make(true), at.clone());
                    let d = Dialog::new(format!("There is a branch **{name}** already. Replace it?"))
                        .note("It moves here, away from where it is now.")
                        .does_harm("Replace the branch", move |_| vec![make.clone()])
                        .answer("Choose another name…", Look::Plain, move |t, _, window, cx| t.ask_create_branch(&at, window, cx));
                    t.show(d, window, cx);
                } else {
                    t.run(vec![make(false)], window, cx);
                }
            },
        );
        self.show(d, window, cx);
    }

    pub fn ask_check_out_commit(&mut self, hash: &str, window: &mut Window, cx: &mut Context<Self>) {
        let action = Action::Checkout(hash.to_string());
        if self.prefs.detach_without_asking {
            return self.run(vec![action], window, cx);
        }
        let d = Dialog::new(format!("Check out commit **{}**?", short(hash)))
            .note("You'll be on no branch (a detached HEAD): make one to keep what you commit there.")
            .check("Don't ask again", false, None)
            .answer("Check out", Look::Primary, move |t, v, window, cx| {
                if v.on(0) {
                    t.set_prefs(cx, |p| p.detach_without_asking = true);
                }
                t.run(vec![action.clone()], window, cx);
            });
        self.show(d, window, cx);
    }

    /// The parents of a merge to choose from.
    fn parents(&self, hash: &str) -> Vec<(String, &'static str)> {
        let Some(c) = self.commit(hash).filter(|c| c.parents.len() > 1) else { return vec![] };
        c.parents.iter().map(|p| (format!("{}{}", short(p), self.commit(p).map(|c| format!("  {}", c.subject)).unwrap_or_default()), "")).collect()
    }

    pub fn ask_cherry_pick(&mut self, hash: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (hash, parents) = (hash.to_string(), self.parents(hash));
        let merge = !parents.is_empty();
        let mut d = Dialog::new(format!("Cherry pick commit **{}** onto **{}**?", short(&hash), here(&self.snap)))
            .check("Record origin", false, Some("Add a line to the message that names the original commit."))
            .check("No commit", false, Some("Leave the changes staged, to pick from them."));
        if merge {
            d = d.pick("Its changes against which parent", parents, 0);
        }
        d = d.does("Cherry pick", move |v| vec![Action::CherryPick { hash: hash.clone(), record_origin: v.on(0), no_commit: v.on(1), mainline: merge.then(|| v.pick(2) as u8 + 1) }]);
        self.show(d, window, cx);
    }

    pub fn ask_revert(&mut self, hash: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (hash, parents) = (hash.to_string(), self.parents(hash));
        let merge = !parents.is_empty();
        let mut d = Dialog::new(format!("Revert {}commit **{}** with a new commit?", if merge { "merge " } else { "" }, short(&hash)));
        if merge {
            d = d.pick("Back to which parent", parents, 0);
        }
        d = d.does("Revert", move |v| vec![Action::Revert { hash: hash.clone(), mainline: merge.then(|| v.pick(0) as u8 + 1) }]);
        self.show(d, window, cx);
    }

    pub fn ask_drop(&mut self, hash: &str, window: &mut Window, cx: &mut Context<Self>) {
        let hash = hash.to_string();
        let d = Dialog::new(format!("Permanently drop commit **{}** from **{}**?", short(&hash), here(&self.snap)))
            .note("The commits after it are rewritten.")
            .does_harm("Drop", move |_| vec![Action::Drop(hash.clone())]);
        self.show(d, window, cx);
    }

    pub fn ask_reset(&mut self, hash: &str, window: &mut Window, cx: &mut Context<Self>) {
        let hash = hash.to_string();
        let d = Dialog::new(format!("Reset **{}** (the current branch) to commit **{}**?", here(&self.snap), short(&hash)))
            .pick(
                "",
                vec![
                    ("Soft".into(), "Keep all changes, staged."),
                    ("Mixed".into(), "Keep the working tree, but reset the index."),
                    ("Hard".into(), "Discard all changes."),
                ],
                1,
            )
            .does("Reset", move |v| vec![Action::Reset { to: hash.clone(), mode: [ResetMode::Soft, ResetMode::Mixed, ResetMode::Hard][v.pick(0).min(2)] }]);
        self.show(d, window, cx);
    }

    // ------------------------------------------------------------------ uncommitted changes, stashes

    pub fn ask_stash(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let d = Dialog::new("Stash the uncommitted changes?")
            .input("Message", "", "Optional", Takes::Anything, window, cx)
            .check("Include untracked", true, Some("New files go into the stash too."))
            .does("Stash", |v| vec![Action::StashPush { message: v.text(0), untracked: v.on(1) }]);
        self.show(d, window, cx);
    }

    pub fn ask_reset_changes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let d = Dialog::new("Reset the uncommitted changes to **HEAD**?")
            .pick("", vec![("Mixed".into(), "Keep the working tree, but reset the index."), ("Hard".into(), "Discard all changes to tracked files.")], 0)
            .does_harm("Reset", |v| vec![Action::Reset { to: "HEAD".into(), mode: if v.pick(0) == 1 { ResetMode::Hard } else { ResetMode::Mixed } }]);
        self.show(d, window, cx);
    }

    pub fn ask_clean(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let d = Dialog::new("Delete all untracked files?")
            .note("Git keeps no copy of them.")
            .check("Untracked folders too", true, None)
            .does_harm("Delete", |v| vec![Action::Clean { folders: v.on(0) }]);
        self.show(d, window, cx);
    }

    pub fn ask_stash_apply(&mut self, s: &mothr_git::Stash, pop: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (name, hash) = (s.name.clone(), s.hash.clone());
        let d = Dialog::new(format!("{} **{name}**?", if pop { "Pop" } else { "Apply" }))
            .note(if pop { "Its changes come back, and the stash goes." } else { "Its changes come back, and the stash stays." })
            .check("Reinstate index", false, Some("What was staged is staged again."))
            .does(if pop { "Pop stash" } else { "Apply stash" }, move |v| {
                let (name, hash, index) = (name.clone(), hash.clone(), v.on(0));
                vec![if pop { Action::StashPop { name, hash, index } } else { Action::StashApply { name, hash, index } }]
            });
        self.show(d, window, cx);
    }

    pub fn ask_stash_drop(&mut self, s: &mothr_git::Stash, window: &mut Window, cx: &mut Context<Self>) {
        let (name, hash) = (s.name.clone(), s.hash.clone());
        let d = Dialog::new(format!("Drop **{name}**?")).note("Its changes are lost.").does_harm("Drop", move |_| vec![Action::StashDrop { name: name.clone(), hash: hash.clone() }]);
        self.show(d, window, cx);
    }

    pub fn ask_stash_branch(&mut self, s: &mothr_git::Stash, window: &mut Window, cx: &mut Context<Self>) {
        let (name, hash) = (s.name.clone(), s.hash.clone());
        let d = Dialog::new(format!("Create a branch from **{name}**"))
            .note("It starts at the commit the stash was made on, with the stash's changes on top.")
            .input("Name", "", "Branch name", Takes::Name, window, cx)
            .does("Create branch", move |v| vec![Action::StashBranch { name: name.clone(), hash: hash.clone(), branch: v.text(0) }]);
        self.show(d, window, cx);
    }

    // ------------------------------------------------------------------ tags

    pub fn ask_delete_tag(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let remotes = self.snap.remotes.clone();
        let mut d = Dialog::new(format!("Delete tag **{name}**?"));
        if !remotes.is_empty() {
            d = d.pick("Delete it on a remote too", std::iter::once(("Only here".to_string(), "")).chain(remotes.iter().map(|r| (r.clone(), ""))).collect(), 0);
        }
        let name = name.to_string();
        d = d.does_harm("Delete", move |v| {
            let mut all = vec![Action::DeleteTag(name.clone())];
            if let Some(r) = v.pick(0).checked_sub(1).and_then(|i| remotes.get(i)) {
                all.push(Action::DeleteRemoteTag { remote: r.clone(), name: name.clone() });
            }
            all
        });
        self.show(d, window, cx);
    }

    pub fn ask_push_tag(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let remotes = self.snap.remotes.clone();
        if remotes.is_empty() {
            return self.ask_no_remote(window, cx);
        }
        let mut d = Dialog::new(format!("Push tag **{name}**{}?", if remotes.len() == 1 { format!(" to **{}**", remotes[0]) } else { String::new() }));
        if remotes.len() > 1 {
            for (i, r) in remotes.iter().enumerate() {
                d = d.check(r.clone(), r == "origin" || (i == 0 && !remotes.iter().any(|r| r == "origin")), None);
            }
        }
        let name = name.to_string();
        d = d.answer("Push", Look::Primary, move |t, v, window, cx| {
            let to = remotes.iter().enumerate().filter(|(i, _)| remotes.len() == 1 || v.on(*i));
            let all: Vec<Action> = to.map(|(_, r)| Action::PushTag { name: name.clone(), remote: r.clone() }).collect();
            if all.is_empty() { t.say("Choose a remote to push to".into(), cx) } else { t.run(all, window, cx) }
        });
        self.show(d, window, cx);
    }

    /// An annotated tag's message, tagger and date.
    pub fn show_tag(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (repo, git, name) = (self.repo.clone(), self.git.clone(), name.to_string());
        let task = cx.spawn_in(window, async move |this, cx| {
            let tag = cx.background_executor().spawn(async move { git.tag_details(&repo, &name) }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                let mut d = match tag {
                    Ok(t) => {
                        let mut d = Dialog::new(format!("Tag **{}** on commit **{}**", t.name, short(&t.commit))).note(format!("{} <{}> · {}", t.tagger, t.email, super::rows::full_time(t.time)));
                        d.output = Some(t.message).filter(|m| !m.is_empty());
                        d
                    }
                    Err(e) => Dialog::new("Couldn't read this tag").note(e.to_string()),
                };
                d.dismiss = "Close";
                this.show(d, window, cx);
            });
        });
        self.tasks.push(task);
    }

    // ------------------------------------------------------------------ remotes

    pub fn ask_add_remote(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = if self.snap.remotes.is_empty() { "origin" } else { "" };
        let d = Dialog::new("Add a remote")
            .input("Name", name, "origin", Takes::Name, window, cx)
            .input("Address", "", "https://… or git@…", Takes::Something, window, cx)
            .does("Add remote", |v| vec![Action::AddRemote { name: v.text(0), url: v.text(1) }]);
        self.show(d, window, cx);
    }

    pub fn ask_edit_remote(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let url = self.snap.remote_urls.iter().find(|(n, _)| n == name).map(|(_, u)| u.clone()).unwrap_or_default();
        let from = name.to_string();
        let d = Dialog::new(format!("Edit remote **{name}**"))
            .input("Name", name, "origin", Takes::Name, window, cx)
            .input("Address", &url, "https://… or git@…", Takes::Something, window, cx)
            .does("Save", move |v| vec![Action::EditRemote { name: from.clone(), to: v.text(0), url: v.text(1) }]);
        self.show(d, window, cx);
    }

    pub fn ask_delete_remote(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let n = name.to_string();
        let d = Dialog::new(format!("Remove remote **{name}** from this repo?"))
            .note("Its branches disappear here. Nothing changes on the remote.")
            .does_harm("Remove", move |_| vec![Action::DeleteRemote(n.clone())]);
        self.show(d, window, cx);
    }

    /// The branches the clean-up found: those that lose nothing are ticked.
    pub fn ask_cleanup(&mut self, found: Vec<mothr_git::Stale>, window: &mut Window, cx: &mut Context<Self>) {
        let (safe, risky): (Vec<_>, Vec<_>) = found.into_iter().partition(|s| s.unmerged == 0);
        let mut d = Dialog::new("Delete these local branches?").note(format!("They are merged into {}, or their remote branch is gone.", here(&self.snap)));
        for s in &safe {
            d = d.check(s.name.clone(), true, None);
        }
        for s in &risky {
            d = d.check(format!("{}: {} only here", s.name, count(s.unmerged, "commit")), false, Some("Its remote branch is gone. Deleting it can lose that work."));
        }
        let names: Vec<String> = safe.into_iter().chain(risky).map(|s| s.name).collect();
        d = d.answer("Delete branches", Look::Danger, move |t, v, window, cx| {
            let all: Vec<String> = names.iter().enumerate().filter(|(i, _)| v.on(*i)).map(|(_, n)| n.clone()).collect();
            if all.is_empty() { t.say("Tick the branches to delete".into(), cx) } else { t.run(vec![Action::DeleteBranches(all)], window, cx) }
        });
        self.show(d, window, cx);
    }

    pub fn ask_abort(&mut self, kind: OperationKind, window: &mut Window, cx: &mut Context<Self>) {
        let d = Dialog::new(format!("Abort the {}?", words::operation(kind).to_lowercase()))
            .note("The branch goes back to where it was, and conflicts you resolved are lost.")
            .does_harm("Abort", move |_| vec![Action::Abort(kind)]);
        self.show(d, window, cx);
    }

    // ------------------------------------------------------------------ what went wrong

    /// `actions` stopped at their first with `said`: say so, and offer the way on if there is an
    /// obvious one.
    pub fn show_failure(&mut self, actions: Vec<Action>, said: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(first) = actions.first().cloned() else { return };
        let mut d = Dialog::new(words::failed(&first, &self.snap));
        let has = |t: &str| said.contains(t);
        match &first {
            Action::DeleteBranch { name, force: false, remote } if has("not fully merged") => {
                let force = Action::DeleteBranch { name: name.clone(), force: true, remote: remote.clone() };
                let all: Vec<Action> = std::iter::once(force).chain(actions[1..].iter().cloned()).collect();
                d = Dialog::new(format!("**{name}** is not fully merged. Delete it anyway?")).note("Commits that are only on it can be lost.").does_harm("Force delete", move |_| all.clone());
                return self.show(d, window, cx);
            }
            Action::Carrying(inner) if has("Your changes don't fit") => {
                // The action itself went through; the changes that were set aside didn't come back.
                let mut at = (*self.snap).clone();
                d = Dialog::new(format!("{}, but your uncommitted changes don't fit on top.", words::done(&[(**inner).clone()], at.branch.as_deref(), false)));
                d = d.note("They are safe in the newest stash. The files in conflict are marked in the working tree.");
                words::moved(inner, &mut at);
                self.snap = std::rc::Rc::new(at);
            }
            Action::Carrying(_) => {}
            _ if has("would be overwritten by") || has("Please commit your changes or stash them") || has("cannot rebase: You have unstaged changes") || has("cannot pull with rebase") => {
                let all: Vec<Action> = std::iter::once(Action::Carrying(Box::new(first.clone()))).chain(actions[1..].iter().cloned()).collect();
                d = d.note("Your uncommitted changes are in the way. They can be stashed and put back on top afterwards.").does("Stash, then try again", move |_| all.clone());
            }
            Action::PushBranch { branch, remote, force: false, overwrite: false, set_upstream } if has("[rejected]") || has("non-fast-forward") => {
                let push = |force| Action::PushBranch { branch: branch.clone(), remote: remote.clone(), force, overwrite: false, set_upstream: *set_upstream };
                let (again, forced) = (push(false), push(true));
                d = d.note(format!("{remote} has commits on {branch} that you don't."));
                if self.snap.branch.as_ref() == Some(branch) {
                    let pull = Action::PullInto { remote: remote.clone(), branch: branch.clone(), no_ff: false, squash: false };
                    d = d.does("Pull, then push", move |_| vec![pull.clone(), again.clone()]);
                }
                d = d.answer("Force push (with lease)", Look::Danger, move |t, _, window, cx| t.run(vec![forced.clone()], window, cx));
            }
            _ if has("CONFLICT") || has("could not apply") => {
                d = d.note("It stopped on conflicts. Resolve them and continue, or abort from the bar above the graph.");
            }
            _ => {}
        }
        d.output = Some(said);
        d.dismiss = "Close";
        self.show(d, window, cx);
    }

    // ------------------------------------------------------------------ rendering

    pub fn render_dialog(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let d = self.dialog.as_ref()?;
        let pal = tokens::p(cx);
        let missing = d.missing(cx);
        let mut form = v_flex().id("gg-form").min_h_0().overflow_y_scroll().gap(sz(10.));
        for (i, f) in d.fields.iter().enumerate() {
            form = form.child(match &f.kind {
                Kind::Text { input, .. } => v_flex()
                    .gap(sz(4.))
                    .child(div().text_size(sz(tokens::text::SM)).text_color(pal.text_muted).child(f.label.clone()))
                    .child(Input::new(input).small().disabled(d.running))
                    .into_any_element(),
                Kind::Check(on) => v_flex()
                    .child(
                        Checkbox::new(("gg-check", i)).label(f.label.clone()).checked(*on).disabled(d.running).on_click(cx.listener(move |this, on: &bool, _, cx| {
                            if let Some(Field { kind: Kind::Check(c), .. }) = this.dialog.as_mut().and_then(|d| d.fields.get_mut(i)) {
                                *c = *on;
                            }
                            cx.notify();
                        })),
                    )
                    .when_some(f.hint, |x, h| x.child(div().pl(sz(24.)).text_size(sz(tokens::text::XS)).text_color(pal.text_faint).child(h)))
                    .into_any_element(),
                Kind::Pick { options, at } => {
                    let mut list = v_flex().gap(sz(6.));
                    if !f.label.is_empty() {
                        list = list.child(div().text_size(sz(tokens::text::SM)).text_color(pal.text_muted).child(f.label.clone()));
                    }
                    for (n, (label, hint)) in options.iter().enumerate() {
                        list = list.child(
                            v_flex()
                                .child(Radio::new(ElementId::Name(format!("gg-pick-{i}-{n}").into())).label(label.clone()).checked(n == *at).disabled(d.running).on_click(cx.listener(move |this, _: &bool, _, cx| {
                                    if let Some(Field { kind: Kind::Pick { at, .. }, .. }) = this.dialog.as_mut().and_then(|d| d.fields.get_mut(i)) {
                                        *at = n;
                                    }
                                    cx.notify();
                                })))
                                .when(!hint.is_empty(), |x| x.child(div().pl(sz(24.)).text_size(sz(tokens::text::XS)).text_color(pal.text_faint).child(*hint))),
                        );
                    }
                    list.into_any_element()
                }
            });
        }
        let mut buttons = h_flex().gap(sz(8.)).justify_end().flex_wrap();
        // The main answer sits last, where the eye ends up.
        buttons = buttons.child(Button::new("gg-dismiss").small().ghost().label(d.dismiss).disabled(d.running).on_click(cx.listener(|this, _, window, cx| this.close_dialog(window, cx))));
        for (i, a) in d.answers.iter().enumerate().rev() {
            let b = Button::new(("gg-answer", i)).small().label(a.label.clone()).disabled(d.running || missing.is_some()).loading(d.running && i == 0);
            let b = match a.look {
                Look::Primary => b.primary(),
                Look::Danger => b.danger(),
                Look::Plain => b.outline(),
            };
            buttons = buttons.child(b.on_click(cx.listener(move |this, _, window, cx| this.answer(i, window, cx))));
        }
        let output = d.output.clone();
        let card = v_flex()
            .id("gg-dialog")
            .occlude()
            .w(sz(440.))
            .max_w(relative(0.92))
            .max_h(relative(0.92))
            .p(sz(18.))
            .gap(sz(12.))
            .rounded(sz(tokens::radius::LG))
            .bg(pal.raised)
            .border_1()
            .border_color(pal.border_strong)
            .shadow(tokens::shadow_lg(&pal))
            .text_size(sz(tokens::text::BASE))
            .child(bold(&d.text, &pal))
            .when_some(d.note.clone(), |x, n| x.child(div().text_size(sz(tokens::text::SM)).text_color(pal.text_muted).child(n)))
            .when_some(output, |x, o| {
                let copy = o.clone();
                x.child(
                    div()
                        .relative()
                        .child(
                            div()
                                .id("gg-output")
                                .max_h(sz(220.))
                                .overflow_y_scroll()
                                .p(sz(10.))
                                .pr(sz(34.))
                                .rounded(sz(tokens::radius::SM))
                                .bg(pal.code_bg)
                                .border_1()
                                .border_color(pal.border)
                                .font_family(tokens::FONT_MONO)
                                .text_size(sz(tokens::text::XS))
                                .text_color(pal.text_muted)
                                .children(o.lines().map(|l| div().min_h(sz(8.)).child(l.to_string())).collect::<Vec<_>>()),
                        )
                        .child(div().absolute().top(sz(4.)).right(sz(4.)).child(
                            Button::new("gg-output-copy").ghost().xsmall().icon(icon("copy")).tooltip("Copy").on_click(move |_, window, cx| super::super::menus::copy_text(copy.clone(), window, cx)),
                        )),
                )
            })
            .when(!d.fields.is_empty(), |x| x.child(form))
            .when_some(missing.filter(|m| !m.is_empty()), |x, m| x.child(div().text_size(sz(tokens::text::XS)).text_color(pal.danger).child(m)))
            .child(buttons);
        Some(
            div()
                .id("gg-scrim")
                .occlude()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(pal.scrim)
                .on_click(cx.listener(|this, _, window, cx| this.close_dialog(window, cx)))
                .child(card.on_click(|_, _, cx| cx.stop_propagation()))
                .into_any_element(),
        )
    }
}

/// `**names**` in bold.
fn bold(text: &str, pal: &tokens::Palette) -> Div {
    let r = text::rich(text, None, &|_| None);
    let marks = r.marks.into_iter().filter(|m| m.1 == Mark::Bold).map(|(range, _)| (range, HighlightStyle { font_weight: Some(FontWeight::SEMIBOLD), color: Some(pal.text), ..Default::default() }));
    div().text_color(pal.text).child(StyledText::new(r.text).with_highlights(marks.collect::<Vec<_>>()))
}

#[cfg(test)]
mod tests {
    use super::valid_name;

    #[test]
    fn names_git_takes() {
        for ok in ["main", "feat/a-b", "v1.2.3", "ünï", "a@b"] {
            assert!(valid_name(ok), "{ok}");
        }
        for bad in ["", "a b", "-x", "a..b", "a/", "/a", "a//b", "x.lock", ".a", "a/.b", "@", "a@{1}", "a.", "a:b"] {
            assert!(!valid_name(bad), "{bad}");
        }
    }
}
