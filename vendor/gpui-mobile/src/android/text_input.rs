//! The on-screen keyboard's side of the focused text input.
//!
//! A keyboard can only correct, suggest, capitalize or delete a word when it can read the text
//! around the caret, and it reads that from a view on the UI thread. So `GpuiInputActivity` keeps
//! a hidden `EditText` holding the *same text and selection* as GPUI's focused input:
//!
//! - What the keyboard does to that view comes here as an edit of the text (kind 6), is queued on
//!   the UI thread and applied on GPUI's thread ([`drain`]).
//! - What GPUI does to its input (a tap that moves the caret, a sent message that empties it) is
//!   noticed after each frame ([`sync`]) and pushed to the view under a new session. Edits still
//!   on their way from the session before were made to text that is gone, and are dropped.
//!
//! An input without a document of its own, such as a terminal, answers `None` to
//! `text_for_range`. It gets the keys as they come (*raw*): the view is emptied after each.

use gpui::{
    Autocapitalize, DispatchEventResult, FocusId, KeyDownEvent, Keystroke, Modifiers,
    PlatformInput, PlatformInputHandler, TextInputAction, TextInputConfiguration,
};
use parking_lot::Mutex;
use std::{
    cell::RefCell,
    collections::VecDeque,
    ops::Range,
    rc::Rc,
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
};

static SESSION: AtomicU64 = AtomicU64::new(0);
static COMPOSING: AtomicBool = AtomicBool::new(false);
static EVENTS: Mutex<VecDeque<ImeEvent>> = Mutex::new(VecDeque::new());
static FIELD: Mutex<Field> = Mutex::new(Field::new());

/// What the keyboard did. `kind`: 0 composing text and 1 text (raw inputs), 2 and 3 delete around
/// the caret in UTF-16 units or code points (raw inputs), 4 escape, 5 the user closed the
/// keyboard, 6 `start..end` of the document became `text`, 7 the action key.
pub(super) struct ImeEvent {
    pub session: u64,
    pub kind: i32,
    pub text: String,
    pub start: usize,
    pub end: usize,
    /// The selection after an edit.
    pub selection: Range<usize>,
}

/// The focused input as the keyboard's view holds it.
struct Field {
    /// The keyboard was asked for and has not been shown yet.
    wanted: bool,
    shown: bool,
    /// GPUI drew: its input may have changed.
    drawn: bool,
    raw: bool,
    focus: Option<FocusId>,
    keyboard: crate::KeyboardType,
    configuration: Option<TextInputConfiguration>,
    /// The configuration the view was set up with.
    applied: Option<TextInputConfiguration>,
    text: Vec<u16>,
    selection: Range<usize>,
}

impl Field {
    const fn new() -> Self {
        Self {
            wanted: false,
            shown: false,
            drawn: false,
            raw: false,
            focus: None,
            keyboard: crate::KeyboardType::Default,
            configuration: None,
            applied: None,
            text: Vec::new(),
            selection: 0..0,
        }
    }

    /// Repeat on the copy what the keyboard did to its view.
    fn edit(&mut self, range: Range<usize>, text: &str, selection: Range<usize>) {
        let end = range.end.min(self.text.len());
        let start = range.start.min(end);
        self.text.splice(start..end, text.encode_utf16());
        self.selection = selection;
    }
}

/// Ask for the keyboard. It is shown after the next frame, with the text of the focused input.
pub(super) fn show(keyboard: crate::KeyboardType) {
    let mut field = FIELD.lock();
    field.wanted = true;
    field.keyboard = keyboard;
    drop(field);
    crate::mark_text_input_dirty();
}

pub(super) fn hidden() {
    let mut field = FIELD.lock();
    field.wanted = false;
    field.shown = false;
    field.focus = None;
    field.text = Vec::new();
}

pub(super) fn configure(configuration: TextInputConfiguration) {
    FIELD.lock().configuration = Some(configuration);
}

/// GPUI drew a frame and registered its input for it.
pub(super) fn drawn() {
    FIELD.lock().drawn = true;
}

pub(super) fn new_session() -> u64 {
    let session = SESSION.fetch_add(1, Ordering::AcqRel) + 1;
    EVENTS.lock().clear();
    COMPOSING.store(false, Ordering::Release);
    session
}

pub(super) fn enqueue(event: ImeEvent) {
    if event.session == SESSION.load(Ordering::Acquire) {
        EVENTS.lock().push_back(event);
        crate::mark_text_input_dirty();
    }
}

/// Run `f` with the focused input. No borrow spans it: a GPUI update may replace the handler.
fn with_handler<R>(
    slot: &Rc<RefCell<Option<PlatformInputHandler>>>,
    f: impl FnOnce(&mut PlatformInputHandler) -> R,
) -> Option<R> {
    let mut handler = slot.borrow_mut().take()?;
    let result = f(&mut handler);
    let mut current = slot.borrow_mut();
    if current.is_none() {
        *current = Some(handler);
    }
    Some(result)
}

/// The whole text of an input, or `None` when it holds no document.
fn document(handler: &mut PlatformInputHandler) -> Option<String> {
    let end = handler.text_length_utf16().unwrap_or(usize::MAX);
    handler.text_for_range(0..end, &mut None)
}

/// Bring the keyboard's view to the state of GPUI's input, once a frame was drawn.
pub(super) fn sync(slot: &Rc<RefCell<Option<PlatformInputHandler>>>) {
    {
        let mut field = FIELD.lock();
        if !std::mem::take(&mut field.drawn) && !field.wanted {
            return;
        }
        if !field.wanted && !field.shown {
            return;
        }
    }
    // Edits on their way are applied first, or they would be dropped with their session.
    if !EVENTS.lock().is_empty() {
        FIELD.lock().drawn = true;
        return;
    }
    let Some((focus, text, selection)) = with_handler(slot, |handler| {
        let text = document(handler);
        let selection = handler.selected_text_range(false).map(|s| s.range);
        (handler.focus_id(), text, selection.unwrap_or_default())
    }) else {
        // Text goes to the callback of `set_text_input_callback`, or nowhere yet.
        let mut field = FIELD.lock();
        if std::mem::take(&mut field.wanted) {
            (field.shown, field.raw) = (true, true);
            let keyboard = field.keyboard;
            drop(field);
            super::jni::show_input("", 0..0, input_type(keyboard, None), ime_options(None), true);
        }
        return;
    };
    let raw = text.is_none();
    let text = text.unwrap_or_default();

    let mut field = FIELD.lock();
    let same_text = text.encode_utf16().eq(field.text.iter().copied());
    // Another field took the focus without the first one losing it to nothing.
    let moved = field.shown && field.focus != focus;
    let changed = field.shown && field.applied != field.configuration;
    if field.wanted || moved || changed {
        field.wanted = false;
        field.shown = true;
        field.raw = raw;
        field.focus = focus;
        field.applied = field.configuration.clone();
        field.text = text.encode_utf16().collect();
        field.selection = selection.clone();
        let configuration = field.configuration.clone().filter(|_| !raw);
        let kind = input_type(field.keyboard, configuration.as_ref());
        let options = ime_options(configuration.as_ref());
        drop(field);
        super::jni::show_input(&text, selection, kind, options, raw);
    } else if !raw && (!same_text || field.selection != selection) {
        field.text = text.encode_utf16().collect();
        field.selection = selection.clone();
        drop(field);
        super::jni::update_input(&text, selection);
    }
}

/// Android's `InputType` for an input.
fn input_type(keyboard: crate::KeyboardType, configuration: Option<&TextInputConfiguration>) -> i32 {
    const TEXT: i32 = 0x1;
    const NUMBER: i32 = 0x2;
    const PHONE: i32 = 0x3;
    const EMAIL: i32 = 0x20;
    const URI: i32 = 0x10;
    const DECIMAL: i32 = 0x2000;
    const CAP_CHARACTERS: i32 = 0x1000;
    const CAP_WORDS: i32 = 0x2000;
    const CAP_SENTENCES: i32 = 0x4000;
    const AUTO_CORRECT: i32 = 0x8000;
    const MULTI_LINE: i32 = 0x20000;
    const NO_SUGGESTIONS: i32 = 0x80000;
    match keyboard {
        crate::KeyboardType::EmailAddress => return TEXT | EMAIL,
        crate::KeyboardType::Phone => return PHONE,
        crate::KeyboardType::NumberPad => return NUMBER,
        crate::KeyboardType::URL => return TEXT | URI,
        crate::KeyboardType::Decimal => return NUMBER | DECIMAL,
        crate::KeyboardType::Default => {}
    }
    let Some(c) = configuration else {
        return TEXT | MULTI_LINE | NO_SUGGESTIONS;
    };
    let mut kind = TEXT;
    if starts_new_line(c) {
        kind |= MULTI_LINE;
    }
    kind |= match c.autocapitalize {
        Autocapitalize::None => 0,
        Autocapitalize::Words => CAP_WORDS,
        Autocapitalize::Sentences => CAP_SENTENCES,
        Autocapitalize::Characters => CAP_CHARACTERS,
    };
    if c.autocorrect {
        kind |= AUTO_CORRECT;
    }
    if !c.suggestions {
        kind |= NO_SUGGESTIONS;
    }
    kind
}

/// The action key of an input adds a line to it.
fn starts_new_line(c: &TextInputConfiguration) -> bool {
    matches!(c.input_action, TextInputAction::Enter | TextInputAction::Unspecified)
}

/// Android's `EditorInfo.imeOptions` for an input: what its action key says and does.
fn ime_options(configuration: Option<&TextInputConfiguration>) -> i32 {
    const NO_FULLSCREEN: i32 = 0x0200_0000;
    const NO_EXTRACT_UI: i32 = 0x1000_0000;
    const NO_ENTER_ACTION: i32 = 0x4000_0000;
    let base = NO_FULLSCREEN | NO_EXTRACT_UI;
    match configuration.map(|c| c.input_action).unwrap_or_default() {
        TextInputAction::Unspecified | TextInputAction::Enter => base | NO_ENTER_ACTION,
        TextInputAction::Go => base | 2,
        TextInputAction::Search => base | 3,
        TextInputAction::Send => base | 4,
        TextInputAction::Next => base | 5,
        TextInputAction::Done => base | 6,
        TextInputAction::Previous => base | 7,
    }
}

fn press(key: &str, input: &mut dyn FnMut(PlatformInput) -> DispatchEventResult) {
    input(PlatformInput::KeyDown(KeyDownEvent {
        keystroke: Keystroke {
            key: key.into(),
            key_char: None,
            modifiers: Modifiers::default(),
        },
        is_held: false,
        prefer_character_input: false,
    }));
}

pub(super) fn drain(
    slot: &Rc<RefCell<Option<PlatformInputHandler>>>,
    input: &mut dyn FnMut(PlatformInput) -> DispatchEventResult,
) {
    let events = std::mem::take(&mut *EVENTS.lock());
    for event in events {
        if event.session != SESSION.load(Ordering::Acquire) {
            continue;
        }
        match event.kind {
            // The user hid the keyboard (back) but the input keeps focus: unlike 4 this
            // is not an Escape, which would close whatever owns the field (a search
            // overlay, with its query). See `jni::keyboard_hidden_by_user`.
            5 => {
                finish_composition(slot);
                super::jni::keyboard_hidden_by_user();
                continue;
            }
            4 => {
                finish_composition(slot);
                press("escape", input);
                continue;
            }
            7 => {
                press("enter", input);
                continue;
            }
            _ => {}
        }
        let applied = with_handler(slot, |handler| apply(&event, handler));
        if applied.is_none() {
            forward_legacy_text(event.kind, &event.text, event.start, |text| {
                crate::dispatch_text_input(text);
            });
        }
    }
}

fn apply(event: &ImeEvent, handler: &mut PlatformInputHandler) {
    match event.kind {
        0 => {
            COMPOSING.store(true, Ordering::Release);
            handler.replace_and_mark_text_in_range(None, &event.text, Some(event.start..event.end));
        }
        1 => {
            COMPOSING.store(false, Ordering::Release);
            handler.replace_text_in_range(None, &event.text);
            handler.unmark_text();
        }
        2 | 3 => {
            let Some(selection) = handler.selected_text_range(false) else {
                return;
            };
            let range = match document(handler) {
                Some(text) => deletion_range(
                    &text,
                    selection.range,
                    event.start,
                    event.end,
                    event.kind == 3,
                ),
                // Only the input knows what is there; it gets how much of it goes.
                None => 0..event.start,
            };
            handler.replace_text_in_range(Some(range), "");
        }
        6 => {
            FIELD.lock().edit(event.start..event.end, &event.text, event.selection.clone());
            if event.start != event.end || !event.text.is_empty() {
                handler.replace_text_in_range(Some(event.start..event.end), &event.text);
            }
            let selection = handler.selected_text_range(false).map(|s| s.range);
            if selection != Some(event.selection.clone()) {
                handler.set_selected_text_range(event.selection.clone());
            }
            // Whatever else the input made of it is pushed back after the frame.
        }
        _ => {}
    }
}

/// End what a raw input is composing, before something else happens to it.
pub(super) fn finish_composition(slot: &Rc<RefCell<Option<PlatformInputHandler>>>) {
    if !COMPOSING.swap(false, Ordering::AcqRel) {
        return;
    }
    if with_handler(slot, |handler| handler.unmark_text()).is_some() {
        super::jni::reset_keyboard_composition();
    }
}

/// Keep the original TextInput callback contract for clients without a platform
/// input handler. Its backspace sentinel deletes one character per callback;
/// exact UTF-16 ranges and forward deletion require PlatformInputHandler.
fn forward_legacy_text(kind: i32, text: &str, before: usize, mut dispatch: impl FnMut(&str)) {
    match kind {
        1 | 6 => dispatch(text),
        2 | 3 => {
            for _ in 0..before {
                dispatch("\x08");
            }
        }
        _ => {}
    }
}

/// Android offers deletion in either UTF-16 units or Unicode code points.
/// Round UTF-16 endpoints outwards so a surrogate pair is never split.
fn deletion_range(
    text: &str,
    selection: std::ops::Range<usize>,
    before: usize,
    after: usize,
    code_points: bool,
) -> std::ops::Range<usize> {
    let mut boundaries = vec![0];
    for ch in text.chars() {
        boundaries.push(boundaries.last().unwrap() + ch.len_utf16());
    }
    let length = *boundaries.last().unwrap();
    if code_points {
        let start_index = boundaries.partition_point(|offset| *offset < selection.start);
        let end_index = boundaries.partition_point(|offset| *offset < selection.end);
        boundaries[start_index.saturating_sub(before)]
            ..boundaries[end_index.saturating_add(after).min(boundaries.len() - 1)]
    } else {
        let start = selection.start.saturating_sub(before);
        let end = selection.end.saturating_add(after).min(length);
        let start_index = boundaries
            .partition_point(|offset| *offset <= start)
            .saturating_sub(1);
        let end_index = boundaries.partition_point(|offset| *offset < end);
        boundaries[start_index]..boundaries[end_index]
    }
}

#[cfg(test)]
mod tests {
    use super::{deletion_range, forward_legacy_text, ime_options, input_type, Field};
    use gpui::{Autocapitalize, TextInputAction, TextInputConfiguration};

    #[test]
    fn prose_gets_correction_and_capitals_and_a_plain_field_gets_neither() {
        let prose = TextInputConfiguration {
            autocorrect: true,
            autocapitalize: Autocapitalize::Sentences,
            suggestions: true,
            input_action: TextInputAction::Enter,
        };
        // TEXT | CAP_SENTENCES | AUTO_CORRECT | MULTI_LINE
        assert_eq!(input_type(crate::KeyboardType::Default, Some(&prose)), 0x2C001);
        assert_eq!(ime_options(Some(&prose)) & 0xff, 0);
        let search = TextInputConfiguration {
            input_action: TextInputAction::Search,
            ..Default::default()
        };
        // TEXT | NO_SUGGESTIONS
        assert_eq!(input_type(crate::KeyboardType::Default, Some(&search)), 0x80001);
        assert_eq!(ime_options(Some(&search)) & 0xff, 3);
    }

    #[test]
    fn the_copy_follows_the_keyboards_edits() {
        let mut field = Field::new();
        field.edit(0..0, "teh", 3..3);
        field.edit(1..3, "he ", 4..4);
        assert_eq!(String::from_utf16_lossy(&field.text), "the ");
        assert_eq!(field.selection, 4..4);
        field.edit(4..4, "😀", 6..6);
        field.edit(4..6, "", 4..4);
        assert_eq!(String::from_utf16_lossy(&field.text), "the ");
        // A range past the end is no reason to fail.
        field.edit(90..99, "x", 5..5);
        assert_eq!(String::from_utf16_lossy(&field.text), "the x");
    }

    #[test]
    fn legacy_inputs_receive_commits_and_backspace_sentinels() {
        let mut received = Vec::new();
        for (kind, text, before) in [(0, "ni", 0), (1, "你", 0), (2, "", 1), (3, "", 2)] {
            forward_legacy_text(kind, text, before, |text| received.push(text.to_owned()));
        }
        assert_eq!(received, vec!["你", "\x08", "\x08", "\x08"]);
    }

    #[test]
    fn deletion_preserves_surrogate_pairs() {
        assert_eq!(deletion_range("你😀好", 3..3, 1, 0, false), 1..3);
        assert_eq!(deletion_range("你😀好", 1..1, 0, 1, false), 1..3);
        assert_eq!(deletion_range("你😀好", 3..3, 2, 0, true), 0..3);
        assert_eq!(deletion_range("你😀好", 1..1, 0, 2, true), 1..4);
        assert_eq!(deletion_range("你😀好", 0..0, 99, 99, true), 0..4);
    }
}
