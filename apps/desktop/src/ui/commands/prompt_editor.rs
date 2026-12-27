//! What the prompt editor's title bar does, for the command palette.

use crate::ui::palette::Commands;
use gpui_kit::*;
use mothr_ui::prompt_editor::{Layout, PromptEditor, PromptEditorEvent};

pub fn commands(this: &Entity<PromptEditor>, out: &mut Commands, cx: &App) {
    let e = this.read(cx);
    let info = e.info();
    for (layout, title) in [(Layout::Write, "Write"), (Layout::Split, "Write Beside the Preview"), (Layout::Preview, "Preview")] {
        if e.layout() != layout {
            out.on(this, "Editor", title, move |e, window, cx| e.set_layout(layout, window, cx)).id(format!("editor.layout.{title}")).about("layout split markdown");
        }
    }
    if info.running && info.steer {
        out.on(this, "Editor", "Queue Message", |_, _, cx| cx.emit(PromptEditorEvent::Queue)).keys("secondary-shift-enter");
    }
    if info.running {
        out.on(this, "Editor", "Send Message Now", |_, _, cx| cx.emit(PromptEditorEvent::SendNow)).keys("alt-enter").detail("Stops the current turn");
    }
    let send = match (info.save.is_some(), info.running, info.steer) {
        (true, ..) => "Start the Chat",
        (_, true, true) => "Steer the Agent",
        (_, true, false) => "Queue Message",
        _ => "Send Message",
    };
    out.on(this, "Editor", send, |_, _, cx| cx.emit(PromptEditorEvent::Send)).id("editor.send").keys("secondary-enter");
    out.on(this, "Editor", "Close Editor", |_, _, cx| cx.emit(PromptEditorEvent::Close)).keys("escape").alias("Leave Full Screen Editor");
}
