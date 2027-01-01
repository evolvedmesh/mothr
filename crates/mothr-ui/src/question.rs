//! The agent's question, in place of the composer: one at a time, with a free-text answer under
//! the choices.

use super::host::HostRef;
use super::kit::*;
use super::tokens::{self, sz};
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use mothr_core::*;
use std::collections::HashMap;

/// Placeholder of the free-text answer under every question.
const OTHER_HINT: &str = "None of these? Type your own answer";

pub struct QuestionDock {
    id: SessionId,
    host: HostRef,
    /// Selected answers per question entry: one list per question.
    answers: HashMap<EntryId, Vec<Vec<String>>>,
    other_inputs: HashMap<(EntryId, usize), Entity<InputState>>,
    /// Which question of a multi-question card is showing.
    question_step: HashMap<EntryId, usize>,
}

/// The question a chat waits on, if it does.
pub fn pending(s: &SessionState) -> Option<&QuestionRequest> {
    s.entries.iter().find_map(|e| match e {
        Entry::Question(q) if q.answers.is_none() => Some(q),
        _ => None,
    })
}

impl QuestionDock {
    pub fn new(id: SessionId, host: HostRef) -> Self {
        Self { id, host, answers: HashMap::new(), other_inputs: HashMap::new(), question_step: HashMap::new() }
    }

    /// The question of `q` on screen, and what is picked for it so far.
    pub fn step(&self, q: &QuestionRequest) -> (usize, Vec<String>) {
        let step = self.question_step.get(&q.id).copied().unwrap_or(0).min(q.questions.len().max(1) - 1);
        (step, self.answers.get(&q.id).and_then(|a| a.get(step)).cloned().unwrap_or_default())
    }

    /// Pick an answer to question `qi`, or take it back. Only a question with `multi` keeps several.
    pub fn pick_answer(&mut self, entry: &EntryId, qi: usize, label: &str, multi: bool, cx: &mut Context<Self>) {
        let picked = self.picked(entry, qi);
        if picked.iter().any(|x| x == label) {
            picked.retain(|x| x != label);
        } else {
            if !multi {
                picked.clear();
            }
            picked.push(label.to_string());
        }
        cx.notify();
    }

    /// Answer question `qi` of `n` with `label` and go on, whatever was picked before.
    pub fn answer(&mut self, entry: &EntryId, qi: usize, n: usize, label: &str, window: &mut Window, cx: &mut Context<Self>) {
        *self.picked(entry, qi) = vec![label.to_string()];
        self.next_question(entry, qi, n, window, cx);
    }

    /// Go on from question `qi` of `n`: to the next one, or send the answers after the last.
    pub fn next_question(&mut self, entry: &EntryId, qi: usize, n: usize, window: &mut Window, cx: &mut Context<Self>) {
        // Fold the typed answer into this question's selection.
        if let Some(input) = self.other_inputs.get(&(entry.clone(), qi)).cloned() {
            let typed = input.read(cx).value().trim().to_string();
            if !typed.is_empty() {
                self.picked(entry, qi).push(typed);
                input.update(cx, |i, cx| i.set_value("", window, cx));
            }
        }
        if qi + 1 == n {
            let mut answers = self.answers.get(entry).cloned().unwrap_or_default();
            answers.resize(n, vec![]);
            self.host.session_command(self.id, SessionCommand::AnswerQuestion { entry_id: entry.clone(), answers }, window, cx);
        } else {
            self.question_step.insert(entry.clone(), qi + 1);
            cx.notify();
        }
    }

    pub fn previous_question(&mut self, entry: &EntryId, cx: &mut Context<Self>) {
        let step = self.question_step.entry(entry.clone()).or_insert(0);
        *step = step.saturating_sub(1);
        cx.notify();
    }

    fn picked(&mut self, entry: &EntryId, qi: usize) -> &mut Vec<String> {
        let answers = self.answers.entry(entry.clone()).or_default();
        if answers.len() <= qi {
            answers.resize(qi + 1, vec![]);
        }
        &mut answers[qi]
    }
}

impl Render for QuestionDock {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(q) = self.host.session(self.id, cx).and_then(pending).cloned() else { return div().into_any_element() };
        // Every question gets its own free-text answer.
        for i in 0..q.questions.len() {
            self.other_inputs.entry((q.id.clone(), i)).or_insert_with(|| cx.new(|cx| InputState::new(window, cx).placeholder(OTHER_HINT).autocorrect(true).autocapitalize(Autocapitalize::Sentences)));
        }
        let theme = cx.theme().clone();
        let pal = tokens::p(cx);
        let eid = q.id.clone();
        let n = q.questions.len().max(1);
        let step = (*self.question_step.get(&eid).unwrap_or(&0)).min(n - 1);
        let Some(qq) = q.questions.get(step) else { return div().into_any_element() };
        let qi = step;
        let last = step + 1 == n;
        let selections = self.answers.entry(eid.clone()).or_insert_with(|| vec![vec![]; n]).clone();
        let picked = selections.get(qi).cloned().unwrap_or_default();
        let other = self.other_inputs.get(&(eid.clone(), qi)).cloned();
        let typed = other.as_ref().is_some_and(|i| !i.read(cx).value().trim().is_empty());
        let can_go = !picked.is_empty() || typed;

        let mut opts = v_flex().gap(sz(6.)).w_full().min_w_0();
        for o in &qq.options {
            let selected = picked.contains(&o.label);
            let label = o.label.clone();
            let eid2 = eid.clone();
            let multi = qq.multi_select;
            opts = opts.child(
                h_flex()
                    .id(ElementId::Name(format!("q-{}-{}-{}", q.id, qi, o.label).into()))
                    .w_full()
                    .min_w_0()
                    .gap_3()
                    .items_start()
                    .px_3()
                    .py(sz(if tokens::touch() { 12. } else { 8. }))
                    .rounded(sz(tokens::radius::MD))
                    .border_1()
                    .cursor_pointer()
                    .border_color(if selected { theme.primary } else { theme.border })
                    .when(selected, |d| d.bg(theme.primary.opacity(0.1)))
                    .hover(|d| d.bg(theme.list_hover))
                    .on_click(cx.listener(move |this, _, _, cx| this.pick_answer(&eid2, qi, &label, multi, cx)))
                    .child(
                        div()
                            .flex_none()
                            .mt(sz(2.))
                            .size(sz(14.))
                            .rounded(sz(if multi { 4. } else { 7. }))
                            .border_1()
                            .border_color(if selected { theme.primary } else { pal.text_faint })
                            .when(selected, |d| d.bg(theme.primary)),
                    )
                    .child(
                        v_flex()
                            .min_w_0()
                            .flex_1()
                            .child(div().text_size(tokens::plain()).font_weight(FontWeight::MEDIUM).child(o.label.clone()))
                            .when_some(o.description.clone(), |d, desc| d.child(div().text_size(tokens::fine()).text_color(theme.muted_foreground).child(desc))),
                    ),
            );
        }

        let eid_next = eid.clone();
        let eid_back = eid.clone();
        let eid_skip = eid.clone();
        let step_label = if n > 1 { Some(format!("{} of {}", step + 1, n)) } else { None };
        appear(
            ElementId::Name(format!("q-in-{}-{}", q.id, step).into()),
            v_flex()
                .gap_3()
                .w_full()
                .min_w_0()
                .p_4()
                .rounded(sz(tokens::radius::LG))
                .border_1()
                .border_color(theme.primary.opacity(0.45))
                .bg(pal.surface)
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(icon("circle-question-mark").size(sz(15.)).text_color(theme.primary))
                        .child(div().text_size(tokens::fine()).font_weight(FontWeight::SEMIBOLD).text_color(theme.primary).child(qq.header.clone().unwrap_or_else(|| "Question".into())))
                        .child(div().flex_1())
                        .when(qq.multi_select, |d| d.child(div().text_size(tokens::fine()).text_color(theme.muted_foreground).child("choose any")))
                        .when_some(step_label, |d, l| d.child(div().text_size(tokens::fine()).text_color(theme.muted_foreground).child(l))),
                )
                .child(div().w_full().min_w_0().text_size(tokens::plain()).font_weight(FontWeight::SEMIBOLD).child(qq.question.clone()))
                .child(div().id("q-opts").w_full().max_h(relative(0.5)).when(tokens::touch(), |d| d.max_h(sz(320.))).overflow_y_scroll().child(opts))
                .when_some(other, |d, input| d.child(div().w_full().min_w_0().child(Input::new(&input).map(|i| if tokens::touch() { i.tappable() } else { i.small() }))))
                .child(
                    h_flex()
                        .gap_2()
                        .justify_end()
                        .child(
                            Button::new(ElementId::Name(format!("q-dismiss-{}", q.id).into()))
                                .ghost()
                                .small().tappable()
                                .label("Skip")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.host.session_command(this.id, SessionCommand::AnswerQuestion { entry_id: eid_skip.clone(), answers: vec![] }, window, cx);
                                })),
                        )
                        .when(step > 0, |d| {
                            d.child(
                                Button::new(ElementId::Name(format!("q-back-{}", q.id).into()))
                                    .outline()
                                    .small().tappable()
                                    .label("Back")
                                    .on_click(cx.listener(move |this, _, _, cx| this.previous_question(&eid_back, cx))),
                            )
                        })
                        .child(div().when(!can_go, |d| d.opacity(0.45)).child(
                            Button::new(ElementId::Name(format!("q-next-{}", q.id).into()))
                                .primary()
                                .small().tappable()
                                .icon(icon(if last { "send" } else { "arrow-right" }))
                                .label(if last { "Answer" } else { "Next" })
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    if !can_go {
                                        return;
                                    }
                                    this.next_question(&eid_next, qi, n, window, cx);
                                })),
                        )),
                ),
        )
        .into_any_element()
    }
}
