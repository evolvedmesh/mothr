//! Every file a chat made for the user: what the agent showed as an artifact, and the documents,
//! pages and pictures it wrote without showing them. Worked out from the transcript, so chats from
//! before this existed list theirs too.

use crate::{ArtifactKind, ArtifactVersion, ChangeState, Entry, EntryId, SessionEvent, SessionId, SessionState, ToolKind, ToolStatus, artifact_id, artifacts_dir, showable};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};

/// How a file came to be in a chat's list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileOrigin {
    /// The agent showed it: it has a card in the chat.
    Shown,
    /// The agent created it with its edit tool and didn't show it.
    #[serde(other)]
    Written,
}

/// A file (or a page on the web) a chat made.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatFile {
    /// The chat it was made in: the one asked about, or one of its subagents.
    pub session: SessionId,
    /// What names it within `session`: the id of its card, or the one it would have.
    pub entry: EntryId,
    pub title: String,
    pub kind: ArtifactKind,
    /// Empty for a page on the web.
    #[serde(default)]
    pub path: PathBuf,
    /// Set for a page on the web (kind `link`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    pub origin: FileOrigin,
    /// When the agent last showed it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<DateTime<Utc>>,
    /// Copies of its earlier states.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub versions: Vec<ArtifactVersion>,
    /// What the file on disk is like now (see [`ChatFile::look`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified: Option<DateTime<Utc>>,
    /// It was moved or deleted since.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub missing: bool,
}

impl ChatFile {
    pub fn is_link(&self) -> bool {
        self.url.is_some()
    }

    /// The file's name, or a link's address without the scheme.
    pub fn name(&self) -> String {
        match &self.url {
            Some(url) => url.split_once("://").map_or(url.as_str(), |(_, rest)| rest).to_string(),
            None => self.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| self.path.display().to_string()),
        }
    }

    /// When it last changed, as far as is known.
    pub fn changed(&self) -> Option<DateTime<Utc>> {
        self.modified.max(self.at)
    }

    /// Read what the file is like on disk: its size, when it changed, whether it is still there.
    pub fn look(&mut self) {
        if self.is_link() {
            return;
        }
        match std::fs::metadata(&self.path).ok().filter(|m| m.is_file()) {
            Some(meta) => {
                self.missing = false;
                self.size = Some(meta.len());
                self.modified = meta.modified().ok().map(DateTime::<Utc>::from);
            }
            None => (self.missing, self.size, self.modified) = (true, None, None),
        }
    }

    /// Whether `words` (lowercase) appear in its title, name or kind.
    pub fn matches(&self, words: &str) -> bool {
        let text = format!("{} {} {}", self.title, self.name(), self.kind.label()).to_lowercase();
        words.split_whitespace().all(|w| text.contains(w))
    }
}

impl Entry {
    /// It may add to (or change) the files its chat made.
    pub fn makes_files(&self) -> bool {
        match self {
            Entry::Artifact { .. } => true,
            Entry::Tool(t) => t.kind == ToolKind::Edit && t.status == ToolStatus::Completed,
            _ => false,
        }
    }
}

impl SessionEvent {
    /// The chat's files may be others than before it, or have changed on disk.
    pub fn may_change_files(&self) -> bool {
        match self {
            SessionEvent::Upsert { entry } => entry.makes_files(),
            SessionEvent::Truncate { .. } => true,
            // What a script or a shell command wrote is there by the end of the turn.
            SessionEvent::Status { status } => !status.is_live(),
            _ => false,
        }
    }
}

impl SessionState {
    /// The files this chat made, in the order it made them: shown ones first, then those it only
    /// wrote. Reads nothing from disk.
    pub fn files(&self) -> Vec<ChatFile> {
        let mut out: Vec<ChatFile> = vec![];
        for e in &self.entries {
            if let Entry::Artifact { id, title, kind, path, versions, at, url } = e {
                out.push(ChatFile {
                    session: self.meta.id,
                    entry: id.clone(),
                    title: title.clone(),
                    kind: *kind,
                    path: path.clone(),
                    url: url.clone(),
                    origin: FileOrigin::Shown,
                    at: Some(*at),
                    versions: versions.clone(),
                    size: None,
                    modified: None,
                    missing: false,
                });
            }
        }
        for change in self.file_changes().into_iter().filter(|c| c.state == ChangeState::Applied) {
            for diff in change.diffs.iter().filter(|d| d.old_text.is_none()) {
                let path = if diff.path.is_absolute() { diff.path.clone() } else { self.meta.cwd().join(&diff.path) };
                if !is_deliverable(&path, self.meta.cwd()) || out.iter().any(|f| f.path == path) {
                    continue;
                }
                let head: String = diff.new_text.chars().take(4096).collect();
                let kind = ArtifactKind::infer(&path, &head);
                out.push(ChatFile {
                    session: self.meta.id,
                    entry: artifact_id(&path),
                    title: written_title(&path, kind, &head),
                    kind,
                    path,
                    url: None,
                    origin: FileOrigin::Written,
                    at: None,
                    versions: vec![],
                    size: None,
                    modified: None,
                    missing: false,
                });
            }
        }
        out
    }

    /// One of [`Self::files`], by its id.
    pub fn file(&self, entry: &str) -> Option<ChatFile> {
        self.files().into_iter().find(|f| f.entry == entry)
    }
}

/// The files of a chat and its subagents as they are on disk now (see [`look_at_files`]).
pub fn read_chat_files<'a>(sessions: impl IntoIterator<Item = &'a SessionState>) -> Vec<ChatFile> {
    look_at_files(sessions.into_iter().flat_map(SessionState::files).collect())
}

/// `all` as they are on disk now: each once (two names of the same file count as one), the most
/// recently changed first within what was shown and what was written.
pub fn look_at_files(mut all: Vec<ChatFile>) -> Vec<ChatFile> {
    let mut out: Vec<ChatFile> = vec![];
    let mut seen = std::collections::HashSet::new();
    // A card wins over a mention of the same file.
    all.sort_by_key(|f| f.origin == FileOrigin::Written);
    for mut f in all {
        let same = match &f.url {
            Some(_) => PathBuf::from(&f.entry),
            None => std::fs::canonicalize(&f.path).unwrap_or_else(|_| f.path.clone()),
        };
        // A link in the repo may point at a file that isn't for showing.
        if f.url.is_none() && f.origin == FileOrigin::Written && !showable(&same) {
            continue;
        }
        if seen.insert(same) {
            f.look();
            out.push(f);
        }
    }
    // A file it only wrote and that is gone was a temporary one.
    out.retain(|f| f.origin == FileOrigin::Shown || !f.missing);
    out.sort_by_key(|f| (f.origin == FileOrigin::Written, std::cmp::Reverse(f.changed())));
    out
}

/// Whether a new file is something for the user rather than the agent's or a tool's own: a
/// document, page, picture or office file outside hidden folders.
fn is_deliverable(path: &Path, cwd: &Path) -> bool {
    if !showable(path) {
        return false;
    }
    if path.starts_with(artifacts_dir()) {
        return true;
    }
    // A worktree may itself be in a hidden folder.
    let within = path.strip_prefix(cwd).unwrap_or(path);
    !within.components().any(|c| matches!(c, Component::Normal(n) if n.to_string_lossy().starts_with('.')))
}

/// What to call a file the agent gave no title: a document's first heading, else its name.
fn written_title(path: &Path, kind: ArtifactKind, head: &str) -> String {
    let heading = matches!(kind, ArtifactKind::Document | ArtifactKind::Slides).then(|| crate::artifact::heading_title(head)).flatten();
    heading.unwrap_or_else(|| path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Untitled".into()))
}

/// "12 KB", "3.4 MB".
pub fn size_label(bytes: u64) -> String {
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..1_048_576 => format!("{} KB", bytes.div_ceil(1024)),
        _ => format!("{:.1} MB", bytes as f64 / 1_048_576.),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AgentKind, FileDiff, PermissionMode, SessionKind, SessionMeta, ToolCall};

    fn chat(cwd: &Path, entries: Vec<Entry>) -> SessionState {
        let mut s = SessionState::new(SessionMeta::new(AgentKind::ClaudeCode, SessionKind::Chat, cwd.to_path_buf(), PermissionMode::Ask));
        s.entries = entries;
        s
    }

    fn wrote(path: &Path, old: Option<&str>, text: &str, status: ToolStatus) -> Entry {
        Entry::Tool(ToolCall {
            id: format!("t-{}-{status:?}", path.display()),
            name: "Write".into(),
            title: "Write".into(),
            kind: ToolKind::Edit,
            status,
            input: None,
            output: None,
            diffs: vec![FileDiff { path: path.to_path_buf(), old_text: old.map(str::to_string), new_text: text.into(), start_line: None }],
            locations: vec![],
            declined: false,
        })
    }

    fn shown(path: &Path, title: &str) -> Entry {
        Entry::Artifact { id: artifact_id(path), title: title.into(), kind: ArtifactKind::Document, path: path.to_path_buf(), versions: vec![], at: Utc::now(), url: None }
    }

    #[test]
    fn lists_what_was_shown_and_what_was_only_written() {
        let cwd = Path::new("/w");
        let s = chat(
            cwd,
            vec![
                wrote(Path::new("/w/report.md"), None, "# The report\n", ToolStatus::Completed),
                shown(Path::new("/w/report.md"), "Report"),
                wrote(Path::new("/w/deck.md"), None, "---\nslides: true\n---\n# Pitch\n", ToolStatus::Completed),
                wrote(Path::new("page.html"), None, "<h1>", ToolStatus::Completed),
                // Source, an edit of a file that was there, a hidden folder, one that failed.
                wrote(Path::new("/w/main.rs"), None, "fn main() {}", ToolStatus::Completed),
                wrote(Path::new("/w/README.md"), Some("a"), "b", ToolStatus::Completed),
                wrote(Path::new("/w/.agents/skills/x/SKILL.md"), None, "x", ToolStatus::Completed),
                wrote(Path::new("/w/failed.md"), None, "x", ToolStatus::Failed),
                crate::link_entry(&crate::claude_links("[Card](https://claude.ai/artifact/abc)")[0]),
            ],
        );
        let got: Vec<(String, FileOrigin, ArtifactKind)> = s.files().into_iter().map(|f| (f.title, f.origin, f.kind)).collect();
        assert_eq!(
            got,
            [
                ("Report".to_string(), FileOrigin::Shown, ArtifactKind::Document),
                ("Card".to_string(), FileOrigin::Shown, ArtifactKind::Link),
                ("Pitch".to_string(), FileOrigin::Written, ArtifactKind::Slides),
                ("page.html".to_string(), FileOrigin::Written, ArtifactKind::Html),
            ]
        );
        let page = s.files().pop().unwrap();
        assert_eq!(page.path, Path::new("/w/page.html"));
        assert_eq!(s.file(&page.entry), Some(page));
        assert_eq!(s.file("art-nope"), None);
    }

    #[test]
    fn a_chat_in_a_hidden_worktree_lists_its_files() {
        let s = chat(Path::new("/r/.worktrees/a"), vec![wrote(Path::new("/r/.worktrees/a/notes.md"), None, "x", ToolStatus::Completed)]);
        assert_eq!(s.files().len(), 1);
    }

    #[test]
    fn reading_marks_missing_files_and_lists_each_once() {
        let dir = tempfile::tempdir().unwrap();
        let (kept, gone, temp) = (dir.path().join("kept.md"), dir.path().join("gone.md"), dir.path().join("temp.md"));
        std::fs::write(&kept, "12345").unwrap();
        let lead = chat(dir.path(), vec![shown(&gone, "Gone"), wrote(&temp, None, "x", ToolStatus::Completed), wrote(&dir.path().join("./kept.md"), None, "x", ToolStatus::Completed)]);
        let helper = chat(dir.path(), vec![shown(&kept, "Kept")]);
        let files = read_chat_files([&lead, &helper]);
        let got: Vec<(&str, bool, Option<u64>)> = files.iter().map(|f| (f.title.as_str(), f.missing, f.size)).collect();
        assert_eq!(got.len(), 2, "{got:?}");
        assert!(got.contains(&("Kept", false, Some(5))));
        assert!(got.contains(&("Gone", true, None)));
        assert_eq!(files.iter().find(|f| f.title == "Kept").unwrap().session, helper.meta.id);
    }

    #[test]
    fn files_are_found_by_words_and_sizes_read_well() {
        let s = chat(Path::new("/w"), vec![shown(Path::new("/w/q3-plan.md"), "Launch plan")]);
        let f = &s.files()[0];
        assert!(f.matches("plan q3") && f.matches("document") && f.matches("") && !f.matches("invoice"));
        assert_eq!([size_label(12), size_label(1025), size_label(3_565_158)], ["12 B", "2 KB", "3.4 MB"]);
    }
}
