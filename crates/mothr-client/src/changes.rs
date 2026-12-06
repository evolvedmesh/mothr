//! A chat's changes as the phone shows them: the files git says differ in its checkout, and the
//! patch of one of them. Fetched on demand, never part of the chat's own state.

use mothr_core::{GitChanges, GitFile, GitFileStatus, file_name, parent_path};

/// What happened to a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ChangeKindView {
    Added,
    Modified,
    Deleted,
    Renamed,
}

impl From<GitFileStatus> for ChangeKindView {
    fn from(s: GitFileStatus) -> Self {
        match s {
            GitFileStatus::Added => Self::Added,
            GitFileStatus::Modified => Self::Modified,
            GitFileStatus::Deleted => Self::Deleted,
            GitFileStatus::Renamed => Self::Renamed,
        }
    }
}

/// One changed file in the list.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ChangedFileView {
    /// Relative to the checkout; what `MothrClient::chat_change_patch` and a commit take.
    pub path: String,
    pub name: String,
    /// The folder it's in (`""` for the root).
    pub folder: String,
    /// Where a renamed file came from.
    pub old_path: Option<String>,
    pub kind: ChangeKindView,
    pub added: u32,
    pub removed: u32,
    pub binary: bool,
    /// Git doesn't track it yet.
    pub untracked: bool,
    /// "100644 → 100755" when the permissions changed.
    pub mode_change: Option<String>,
    /// Too large to show in full.
    pub clipped: bool,
}

/// What a chat's checkout holds.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ChangesView {
    /// What the files are compared with: the branch a worktree started from, or "HEAD".
    pub against: String,
    /// The checkout is the chat's own worktree.
    pub worktree: bool,
    pub files: Vec<ChangedFileView>,
    /// More files changed than are listed.
    pub omitted: u32,
    pub added: u32,
    pub removed: u32,
}

/// One file's patch, without git's header lines.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PatchView {
    pub file: ChangedFileView,
    /// Hunks, one line per line: " context", "+added", "-removed", "@@ … @@". Empty for a binary
    /// file, a mode change, a plain rename or a file too large to show.
    pub patch: String,
}

pub fn changed_file_view(f: &GitFile) -> ChangedFileView {
    ChangedFileView {
        name: file_name(&f.path).to_string(),
        folder: parent_path(&f.path).to_string(),
        path: f.path.clone(),
        old_path: f.old_path.clone(),
        kind: f.status.into(),
        added: f.added as u32,
        removed: f.removed as u32,
        binary: f.binary,
        untracked: f.untracked,
        mode_change: f.mode.as_ref().map(|(a, b)| format!("{a} → {b}")),
        clipped: f.clipped,
    }
}

pub fn changes_view(c: GitChanges) -> ChangesView {
    let total = GitFile::total(&c.files);
    ChangesView {
        against: c.against,
        worktree: c.worktree,
        files: c.files.iter().map(changed_file_view).collect(),
        omitted: c.omitted as u32,
        added: total.added as u32,
        removed: total.removed as u32,
    }
}

pub fn patch_view(f: GitFile) -> PatchView {
    // Git's own header (names, modes, hashes) is what the list already says.
    let patch = f.patch.find("\n@@ ").map(|i| f.patch[i + 1..].trim_end().to_string()).unwrap_or_default();
    PatchView { file: changed_file_view(&f), patch }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(patch: &str) -> GitFile {
        GitFile {
            path: "src/a.rs".into(),
            old_path: None,
            status: GitFileStatus::Modified,
            added: 1,
            removed: 1,
            binary: false,
            untracked: false,
            mode: Some(("100644".into(), "100755".into())),
            clipped: false,
            patch: patch.into(),
        }
    }

    #[test]
    fn a_patch_is_shown_from_its_first_hunk() {
        let v = patch_view(file("diff --git a/src/a.rs b/src/a.rs\nindex 1..2 100644\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1 +1 @@\n-a\n+b\n"));
        assert_eq!(v.patch, "@@ -1 +1 @@\n-a\n+b");
        assert_eq!((v.file.name.as_str(), v.file.folder.as_str()), ("a.rs", "src"));
        assert_eq!(v.file.mode_change.as_deref(), Some("100644 → 100755"));
        // Nothing to show for a change without hunks.
        assert_eq!(patch_view(file("diff --git a/x b/x\nold mode 100644\nnew mode 100755\n")).patch, "");
    }

    #[test]
    fn totals_add_up() {
        let c = GitChanges { against: "main".into(), worktree: true, files: vec![file(""), file("")], omitted: 3 };
        let v = changes_view(c);
        assert_eq!((v.added, v.removed, v.omitted, v.files.len()), (2, 2, 3, 2));
    }
}
