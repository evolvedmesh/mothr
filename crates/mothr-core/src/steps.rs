//! Compact chats: runs of finished tool calls fold into one summary line ("Ran 3 commands ·
//! Edited 2 files"), the way Claude Code keeps its transcript quiet. It works on [`Entry`]s, so
//! every agent gets it. The web client has a hand-written JS port, `foldSteps` in
//! `crates/mothr-remote/assets/index.html`; change both together.

use crate::session::{Entry, ToolCall, ToolKind, ToolStatus};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::ops::Range;

/// How much of the agent's work a chat shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ChatDetail {
    /// Finished tool calls fold into one line per run; click it to see them.
    #[default]
    Compact,
    /// Every tool call on its own line.
    Full,
}

impl ChatDetail {
    pub const ALL: [ChatDetail; 2] = [ChatDetail::Compact, ChatDetail::Full];

    pub fn label(self) -> &'static str {
        match self {
            ChatDetail::Compact => "Compact",
            ChatDetail::Full => "Full",
        }
    }
}

/// What a run of folded tool calls did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StepCounts {
    pub commands: usize,
    pub edited: usize,
    pub deleted: usize,
    pub moved: usize,
    pub read: usize,
    pub searches: usize,
    pub fetches: usize,
    pub other: usize,
}

impl StepCounts {
    /// "Ran 3 commands · Edited 2 files · Read 4 files".
    pub fn label(&self) -> String {
        let n = |count: usize, one: &str, many: &str| if count == 1 { one.replace('#', "1") } else { many.replace('#', &count.to_string()) };
        let mut parts = Vec::new();
        let mut add = |count: usize, one: &str, many: &str| {
            if count > 0 {
                parts.push(n(count, one, many));
            }
        };
        add(self.commands, "Ran # command", "Ran # commands");
        add(self.edited, "Edited # file", "Edited # files");
        add(self.deleted, "Deleted # file", "Deleted # files");
        add(self.moved, "Moved # file", "Moved # files");
        add(self.read, "Read # file", "Read # files");
        add(self.searches, "Ran # search", "Ran # searches");
        add(self.fetches, "Fetched # page", "Fetched # pages");
        add(self.other, "Used # tool", "Used # tools");
        parts.join(" · ")
    }
}

/// A run of finished tool calls (and the reasoning between them) shown as one line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Steps {
    /// Stable while the run grows: `steps-` and the id of its first entry.
    pub id: String,
    /// The entries folded, in order.
    pub entries: Range<usize>,
    pub counts: StepCounts,
}

/// One row of a compact transcript.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fold {
    /// The entry at this index, shown as usual.
    Entry(usize),
    Steps(Steps),
}

/// A tool call that can fold: finished and not a subagent (whose card opens its chat).
/// Running calls show what the agent is doing now, failed ones may explain what it does next,
/// and calls waiting on you are pending, so none of those fold.
fn folds(t: &ToolCall) -> bool {
    t.status == ToolStatus::Completed && t.kind != ToolKind::Task
}

/// Fold the runs of two or more finished tool calls in `entries`. Reasoning between and around
/// them folds with them; anything else (text, plans, questions, a running or failed call)
/// ends a run.
pub fn fold_steps(entries: &[Entry]) -> Vec<Fold> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < entries.len() {
        let mut end = i;
        let mut tools = 0;
        while let Some(e) = entries.get(end) {
            match e {
                Entry::Tool(t) if folds(t) => tools += 1,
                Entry::Thinking { streaming: false, .. } => {}
                _ => break,
            }
            end += 1;
        }
        if tools >= 2 {
            out.push(Fold::Steps(Steps { id: format!("steps-{}", entries[i].id()), entries: i..end, counts: count(&entries[i..end]) }));
            i = end;
        } else {
            // Nothing to fold here: show this entry and look again from the next.
            out.push(Fold::Entry(i));
            i += 1;
        }
    }
    out
}

fn count(entries: &[Entry]) -> StepCounts {
    let mut c = StepCounts::default();
    // Files are counted once however many calls touched them.
    let (mut edited, mut read) = (BTreeSet::new(), BTreeSet::new());
    let files = |t: &ToolCall| -> Vec<String> {
        let mut paths: Vec<String> = t.diffs.iter().map(|d| d.path.display().to_string()).collect();
        if paths.is_empty() {
            paths = t.locations.iter().map(|p| p.display().to_string()).collect();
        }
        if paths.is_empty() {
            paths.push(format!("call:{}", t.id));
        }
        paths
    };
    for e in entries {
        let Entry::Tool(t) = e else { continue };
        match t.kind {
            ToolKind::Execute => c.commands += 1,
            ToolKind::Edit => edited.extend(files(t)),
            ToolKind::Delete => c.deleted += 1,
            ToolKind::Move => c.moved += 1,
            ToolKind::Read => read.extend(files(t)),
            ToolKind::Search => c.searches += 1,
            ToolKind::Fetch => c.fetches += 1,
            ToolKind::Think | ToolKind::Task | ToolKind::Other => c.other += 1,
        }
    }
    c.edited = edited.len();
    c.read = read.len();
    c
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::FileDiff;
    use std::path::PathBuf;

    fn tool(id: &str, kind: ToolKind, status: ToolStatus, path: Option<&str>) -> Entry {
        Entry::Tool(ToolCall {
            id: id.into(),
            name: "x".into(),
            title: "x".into(),
            kind,
            status,
            input: None,
            output: None,
            diffs: path.filter(|_| kind == ToolKind::Edit).map(|p| FileDiff { path: p.into(), old_text: Some("a".into()), new_text: "b".into(), start_line: None }).into_iter().collect(),
            locations: path.map(PathBuf::from).into_iter().collect(),
            declined: false,
        })
    }
    fn done(id: &str, kind: ToolKind) -> Entry {
        tool(id, kind, ToolStatus::Completed, None)
    }
    fn say(id: &str) -> Entry {
        Entry::Assistant { id: id.into(), text: id.into(), streaming: false }
    }
    fn think(id: &str) -> Entry {
        Entry::Thinking { id: id.into(), text: id.into(), streaming: false }
    }
    fn steps(f: &Fold) -> &Steps {
        match f {
            Fold::Steps(s) => s,
            Fold::Entry(i) => panic!("entry {i} didn't fold"),
        }
    }

    #[test]
    fn runs_of_finished_calls_fold_into_one_line() {
        let e = [say("a1"), think("t1"), done("c1", ToolKind::Execute), think("t2"), done("c2", ToolKind::Execute), done("r1", ToolKind::Read), say("a2")];
        let f = fold_steps(&e);
        assert_eq!(f.len(), 3);
        assert_eq!(f[0], Fold::Entry(0));
        let s = steps(&f[1]);
        assert_eq!(s.id, "steps-t1");
        assert_eq!(s.entries, 1..6);
        assert_eq!(s.counts.label(), "Ran 2 commands · Read 1 file");
        assert_eq!(f[2], Fold::Entry(6));
    }

    #[test]
    fn a_lone_call_and_live_or_failed_calls_stay_on_their_own() {
        let e = [
            done("c1", ToolKind::Execute),
            say("a1"),
            done("c2", ToolKind::Execute),
            tool("bad", ToolKind::Execute, ToolStatus::Failed, None),
            done("c3", ToolKind::Execute),
            done("c4", ToolKind::Execute),
            tool("now", ToolKind::Execute, ToolStatus::Running, None),
            done("sub", ToolKind::Task),
        ];
        let f = fold_steps(&e);
        assert_eq!(f[..4], [Fold::Entry(0), Fold::Entry(1), Fold::Entry(2), Fold::Entry(3)]);
        assert_eq!(steps(&f[4]).entries, 4..6);
        assert_eq!(f[5..], [Fold::Entry(6), Fold::Entry(7)]);
        // Reasoning alone never folds, nor does a single call beside it.
        assert_eq!(fold_steps(&[think("t1"), done("c1", ToolKind::Execute), think("t2")]).len(), 3);
    }

    #[test]
    fn files_count_once() {
        let e = [
            tool("e1", ToolKind::Edit, ToolStatus::Completed, Some("a.rs")),
            tool("e2", ToolKind::Edit, ToolStatus::Completed, Some("a.rs")),
            tool("e3", ToolKind::Edit, ToolStatus::Completed, Some("b.rs")),
            tool("r1", ToolKind::Read, ToolStatus::Completed, Some("a.rs")),
            done("s1", ToolKind::Search),
            done("f1", ToolKind::Fetch),
            done("o1", ToolKind::Other),
            done("o2", ToolKind::Think),
        ];
        assert_eq!(steps(&fold_steps(&e)[0]).counts.label(), "Edited 2 files · Read 1 file · Ran 1 search · Fetched 1 page · Used 2 tools");
    }
}
