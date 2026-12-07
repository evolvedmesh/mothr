//! A checkout's real changes: every file that differs from where the chat's work started, as git
//! sees them (committed on the branch, staged, unstaged, untracked), whatever made them.
//!
//! Everything here blocks (it starts `git` and reads files); call it off the UI thread.

use crate::run::git;
use crate::{check_ref, ship};
use anyhow::{Result, bail};
use mothr_core::{GitChanges, GitFile, GitFileStatus};
use std::path::{Component, Path};

/// Files listed; the rest are only counted.
pub const MAX_FILES: usize = 300;
/// Changed lines past which a file's patch isn't read at all.
const MAX_PATCH_LINES: usize = 20_000;
/// A file's patch is cut at this many bytes.
const MAX_PATCH_BYTES: usize = 256 * 1024;
/// All the patches together.
const MAX_TOTAL_BYTES: usize = 4 * 1024 * 1024;
/// An untracked file bigger than this isn't read.
const MAX_UNTRACKED_BYTES: u64 = 1024 * 1024;
/// `git`'s empty tree, for a repo without commits.
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

/// What to read.
#[derive(Debug, Clone, Copy, Default)]
pub struct Options<'a> {
    /// Include each file's patch (otherwise only the list with counts).
    pub patches: bool,
    /// Only this file (relative path), with its patch.
    pub only: Option<&'a str>,
}

/// The commit a chat's work is compared with: where its branch left `base` (so commits made on
/// `base` since don't show up as changes), else HEAD. The second value says what to call it.
fn start_point(repo: &Path, base: Option<&str>) -> (String, String) {
    if let Some(base) = base.filter(|b| check_ref(b).is_ok()) {
        let candidates = [base.to_string(), format!("{}/{base}", ship::REMOTE)];
        for c in candidates {
            if git(repo, &["rev-parse", "--verify", "--quiet", &format!("{c}^{{commit}}")]).is_err() {
                continue;
            }
            if let Ok(out) = git(repo, &["merge-base", "HEAD", &c])
                && !out.trim().is_empty()
            {
                return (out.trim().to_string(), base.to_string());
            }
        }
    }
    match git(repo, &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"]) {
        Ok(h) if !h.trim().is_empty() => (h.trim().to_string(), "HEAD".to_string()),
        _ => (EMPTY_TREE.to_string(), "HEAD".to_string()),
    }
}

/// The checkout's changes. `base` is the branch a worktree started from (changes since the
/// branch left it, plus everything uncommitted); None compares with the last commit.
pub fn changes(repo: &Path, base: Option<&str>, opts: Options<'_>) -> Result<GitChanges> {
    if let Some(only) = opts.only {
        check_path(only)?;
    }
    let (start, against) = start_point(repo, base);
    let raw = git(repo, &["diff", "-z", "-M", "--raw", "--no-color", &start])?;
    let numstat = git(repo, &["diff", "-z", "-M", "--numstat", "--no-color", &start])?;
    let mut files = parse(&raw, &numstat);

    let untracked = git(repo, &["ls-files", "-z", "--others", "--exclude-standard"])?;
    let mut untracked: Vec<&str> = untracked.split('\0').filter(|p| !p.is_empty() && !p.ends_with('/')).collect();
    untracked.sort_unstable();
    let total = files.len() + untracked.len();
    let room = MAX_FILES.saturating_sub(files.len());
    untracked.truncate(room);
    let listed_untracked: Vec<GitFile> = untracked.iter().map(|p| untracked_file(repo, p, opts.patches || opts.only.is_some())).collect();

    if let Some(only) = opts.only {
        files.retain(|f| f.path == only || f.old_path.as_deref() == Some(only));
        let mut out = GitChanges { against, worktree: base.is_some(), files, omitted: 0 };
        out.files.extend(listed_untracked.into_iter().filter(|f| f.path == only));
        add_patches(repo, &start, &mut out.files)?;
        enforce_budget(&mut out.files);
        return Ok(out);
    }

    files.truncate(MAX_FILES);
    if opts.patches {
        add_patches(repo, &start, &mut files)?;
    }
    files.extend(listed_untracked);
    files.truncate(MAX_FILES);
    let omitted = total.saturating_sub(files.len());
    enforce_budget(&mut files);
    Ok(GitChanges { against, worktree: base.is_some(), files, omitted })
}

/// A path inside the checkout.
pub(crate) fn check_path(path: &str) -> Result<()> {
    let p = Path::new(path);
    if path.is_empty() || p.is_absolute() || p.components().any(|c| !matches!(c, Component::Normal(_))) {
        bail!("not a path in the checkout: {path:?}");
    }
    Ok(())
}

/// Files from `git diff -z --raw` and `--numstat` of the same diff.
fn parse(raw: &str, numstat: &str) -> Vec<GitFile> {
    // `--numstat -z`: "added\tremoved\tpath\0", and for a rename "added\tremoved\t\0old\0new\0".
    let mut stats: Vec<(usize, usize, bool)> = vec![];
    let mut tokens = numstat.split('\0');
    while let Some(t) = tokens.next() {
        let mut p = t.splitn(3, '\t');
        let (Some(a), Some(r), Some(path)) = (p.next(), p.next(), p.next()) else { continue };
        if path.is_empty() {
            tokens.next();
            tokens.next();
        }
        stats.push((a.parse().unwrap_or(0), r.parse().unwrap_or(0), a == "-"));
    }
    // `--raw -z`: ":oldmode newmode oldsha newsha S\0path\0", and for R/C "S075\0old\0new\0".
    let mut files = vec![];
    let mut tokens = raw.split('\0');
    while let Some(t) = tokens.next() {
        let Some(head) = t.strip_prefix(':') else { continue };
        let f: Vec<&str> = head.split(' ').collect();
        let (Some(old_mode), Some(new_mode), Some(code)) = (f.first(), f.get(1), f.get(4)) else { continue };
        let Some(first) = tokens.next() else { break };
        let (status, path, old_path) = match code.chars().next() {
            Some('A') => (GitFileStatus::Added, first.to_string(), None),
            Some('D') => (GitFileStatus::Deleted, first.to_string(), None),
            Some('R' | 'C') => match tokens.next() {
                Some(new) => (GitFileStatus::Renamed, new.to_string(), Some(first.to_string())),
                None => break,
            },
            _ => (GitFileStatus::Modified, first.to_string(), None),
        };
        let mode_changed = status != GitFileStatus::Added && status != GitFileStatus::Deleted && old_mode != new_mode;
        let (added, removed, binary) = stats.get(files.len()).copied().unwrap_or((0, 0, false));
        files.push(GitFile {
            path,
            old_path,
            status,
            added,
            removed,
            binary,
            untracked: false,
            mode: mode_changed.then(|| (old_mode.to_string(), new_mode.to_string())),
            clipped: false,
            patch: String::new(),
        });
    }
    files
}

/// Read the patches of the tracked `files` with one `git diff`, within the size limits.
fn add_patches(repo: &Path, start: &str, files: &mut [GitFile]) -> Result<()> {
    let mut want: Vec<usize> = vec![];
    for (i, f) in files.iter_mut().enumerate() {
        if f.untracked {
            continue;
        }
        if f.added + f.removed > MAX_PATCH_LINES {
            f.clipped = true;
        } else {
            want.push(i);
        }
    }
    if want.is_empty() {
        return Ok(());
    }
    let mut args: Vec<&str> = vec!["--literal-pathspecs", "diff", "-M", "--no-color", "--unified=3", start, "--"];
    for &i in &want {
        args.extend(files[i].old_path.as_deref());
        args.push(&files[i].path);
    }
    let out = git(repo, &args)?;
    let chunks = split_patch(&out);
    if chunks.len() != want.len() {
        // Git grouped them differently than the list did: ask file by file.
        for &i in &want {
            let f = &files[i];
            let mut one: Vec<&str> = vec!["--literal-pathspecs", "diff", "-M", "--no-color", "--unified=3", start, "--"];
            one.extend(f.old_path.as_deref());
            one.push(&f.path);
            let patch = git(repo, &one)?;
            files[i].patch = patch;
        }
    } else {
        for (&i, chunk) in want.iter().zip(chunks) {
            files[i].patch = chunk.to_string();
        }
    }
    for f in files.iter_mut() {
        let (patch, clipped) = clip_patch(std::mem::take(&mut f.patch), MAX_PATCH_BYTES);
        f.patch = patch;
        f.clipped |= clipped;
    }
    Ok(())
}

/// Keep the patches of all the files within one total size: the later ones are left out.
fn enforce_budget(files: &mut [GitFile]) {
    let mut budget = MAX_TOTAL_BYTES;
    for f in files.iter_mut().filter(|f| !f.patch.is_empty()) {
        if f.patch.len() > budget {
            f.patch.clear();
            f.clipped = true;
            budget = 0;
        } else {
            budget -= f.patch.len();
        }
    }
}

/// One chunk per file of a multi-file git patch.
fn split_patch(patch: &str) -> Vec<&str> {
    let mut starts: Vec<usize> = vec![];
    let mut at = 0;
    for line in patch.split_inclusive('\n') {
        if line.starts_with("diff --git ") {
            starts.push(at);
        }
        at += line.len();
    }
    starts.push(patch.len());
    starts.windows(2).map(|w| &patch[w[0]..w[1]]).collect()
}

/// `patch` cut at a line end within `max` bytes, and whether it was cut.
fn clip_patch(patch: String, max: usize) -> (String, bool) {
    if patch.len() <= max {
        return (patch, false);
    }
    let mut end = max;
    while !patch.is_char_boundary(end) {
        end -= 1;
    }
    let cut = patch[..end].rfind('\n').map_or(0, |i| i + 1);
    (patch[..cut].to_string(), true)
}

/// An untracked file as an added one: its lines counted, and the whole file as the patch.
fn untracked_file(repo: &Path, path: &str, patch: bool) -> GitFile {
    let mut file = GitFile {
        path: path.to_string(),
        old_path: None,
        status: GitFileStatus::Added,
        added: 0,
        removed: 0,
        binary: false,
        untracked: true,
        mode: None,
        clipped: false,
        patch: String::new(),
    };
    let full = repo.join(path);
    let Ok(meta) = std::fs::symlink_metadata(&full) else { return file };
    let (mode, bytes) = if meta.file_type().is_symlink() {
        let target = std::fs::read_link(&full).map(|t| t.to_string_lossy().into_owned()).unwrap_or_default();
        ("120000", Some(target.into_bytes()))
    } else if meta.is_file() {
        (file_mode(&meta), (meta.len() <= MAX_UNTRACKED_BYTES).then(|| std::fs::read(&full).ok()).flatten())
    } else {
        ("100644", None)
    };
    let Some(bytes) = bytes else {
        file.clipped = true;
        return file;
    };
    if bytes[..bytes.len().min(8000)].contains(&0) {
        file.binary = true;
        if patch {
            file.patch = format!("diff --git a/{path} b/{path}\nnew file mode {mode}\nBinary files /dev/null and b/{path} differ\n");
        }
        return file;
    }
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<&str> = text.lines().collect();
    file.added = lines.len();
    if patch && !lines.is_empty() {
        let mut out = format!("diff --git a/{path} b/{path}\nnew file mode {mode}\n--- /dev/null\n+++ b/{path}\n@@ -0,0 +1,{} @@\n", lines.len());
        for l in &lines {
            out.push('+');
            out.push_str(l);
            out.push('\n');
        }
        if !text.ends_with('\n') {
            out.push_str("\\ No newline at end of file\n");
        }
        let (cut, clipped) = clip_patch(out, MAX_PATCH_BYTES);
        file.patch = cut;
        file.clipped = clipped;
    } else if patch {
        // An empty file: git shows only its header.
        file.patch = format!("diff --git a/{path} b/{path}\nnew file mode {mode}\n");
    }
    file
}

#[cfg(unix)]
fn file_mode(meta: &std::fs::Metadata) -> &'static str {
    use std::os::unix::fs::PermissionsExt as _;
    if meta.permissions().mode() & 0o111 != 0 { "100755" } else { "100644" }
}

#[cfg(not(unix))]
fn file_mode(_: &std::fs::Metadata) -> &'static str {
    "100644"
}

#[cfg(test)]
mod tests;
