//! Pull requests through the `gh` CLI: find, read, create and merge them, read what failed, and
//! write what is sent to an agent about it.
//!
//! Everything here blocks (it starts `gh`); call it off the UI thread.

use crate::{Output, gh, gh_path, run, run_for};
use mothr_core::{CheckState, MergeMethod, Mergeable, PrCheck, PrDetails, PrState, ReviewDecision, ReviewThread, ThreadComment};
use serde_json::Value;
use std::path::Path;
use std::time::Duration;

/// The fields of `gh pr view --json` that [`parse_view`] reads.
const VIEW_FIELDS: &str = "number,title,url,state,isDraft,headRefName,baseRefName,reviewDecision,mergeable,statusCheckRollup";

/// Logs can be big, and slow to download.
const LOG_TIMEOUT: Duration = Duration::from_secs(90);
/// Creating and merging wait for GitHub (and a repo's hooks).
const WRITE_TIMEOUT: Duration = Duration::from_secs(120);

/// What the repo itself says: its main branch and how it lets pull requests be merged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoInfo {
    pub default_branch: String,
    pub merge_methods: Vec<MergeMethod>,
}

fn program() -> Result<std::path::PathBuf, String> {
    gh_path().ok_or_else(|| "GitHub CLI isn't installed".to_string())
}

/// Plain words for a `gh` failure.
fn explain(out: Option<Output>) -> String {
    let Some(out) = out else { return "GitHub didn't answer".into() };
    let e = out.stderr.to_lowercase();
    if e.contains("gh auth login") || e.contains("http 401") || e.contains("bad credentials") {
        "Not signed in to GitHub".into()
    } else if e.contains("rate limit") {
        "GitHub rate limit reached; trying again later".into()
    } else if e.contains("could not resolve to a repository") || e.contains("http 404") {
        "This sign-in can't see that repo or pull request".into()
    } else {
        let text = if out.stderr.trim().is_empty() { &out.stdout } else { &out.stderr };
        let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).take(3).collect();
        if lines.is_empty() { "GitHub request failed".into() } else { lines.join(" ") }
    }
}

fn ok(out: Option<Output>) -> Result<String, String> {
    match out {
        Some(o) if o.ok => Ok(o.stdout),
        other => Err(explain(other)),
    }
}

/// The main branch and the merge methods of `repo` ("owner/name").
pub fn repo_info(repo: &str) -> Result<RepoInfo, String> {
    let mut cmd = gh(&program()?);
    cmd.args(["repo", "view", repo, "--json", "defaultBranchRef,squashMergeAllowed,mergeCommitAllowed,rebaseMergeAllowed"]);
    parse_repo_info(&ok(run(cmd))?).ok_or_else(|| "GitHub sent something Mothr didn't understand".to_string())
}

/// The repo settings in `gh repo view --json` output.
pub fn parse_repo_info(json: &str) -> Option<RepoInfo> {
    let v: Value = serde_json::from_str(json).ok()?;
    let allowed = |k: &str| v.get(k).and_then(Value::as_bool).unwrap_or(false);
    let merge_methods = [(MergeMethod::Squash, "squashMergeAllowed"), (MergeMethod::Merge, "mergeCommitAllowed"), (MergeMethod::Rebase, "rebaseMergeAllowed")]
        .into_iter()
        .filter(|(_, k)| allowed(k))
        .map(|(m, _)| m)
        .collect();
    let default_branch = v.pointer("/defaultBranchRef/name").and_then(Value::as_str).unwrap_or_default().to_string();
    Some(RepoInfo { default_branch, merge_methods })
}

/// The pull request of `branch` in `repo`, with its checks and review threads. `None`: the
/// branch has none.
pub fn find(repo: &str, branch: &str) -> Result<Option<PrDetails>, String> {
    view(repo, branch)
}

/// The pull request `number` in `repo`, with its checks and review threads.
pub fn details(repo: &str, number: u64) -> Result<PrDetails, String> {
    view(repo, &number.to_string())?.ok_or_else(|| format!("Pull request #{number} wasn't found"))
}

/// `what` is a number, a URL or a branch name.
fn view(repo: &str, what: &str) -> Result<Option<PrDetails>, String> {
    let mut cmd = gh(&program()?);
    cmd.args(["pr", "view", what, "-R", repo, "--json", VIEW_FIELDS]);
    let out = run(cmd);
    if let Some(o) = &out
        && !o.ok
        && o.stderr.to_lowercase().contains("no pull requests found")
    {
        return Ok(None);
    }
    let mut pr = parse_view(&ok(out)?).ok_or_else(|| "GitHub sent something Mothr didn't understand".to_string())?;
    // Threads are a nicety: a failed read leaves the checks and state usable.
    if let Ok(threads) = threads(repo, pr.number) {
        pr.threads = threads;
    }
    Ok(Some(pr))
}

/// The pull request in `gh pr view --json` output (without its threads).
pub fn parse_view(json: &str) -> Option<PrDetails> {
    let v: Value = serde_json::from_str(json).ok()?;
    let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
    let checks = v.get("statusCheckRollup").and_then(Value::as_array).map(|a| a.iter().filter_map(parse_check).collect()).unwrap_or_default();
    Some(PrDetails {
        number: v.get("number")?.as_u64()?,
        title: s("title"),
        url: s("url"),
        state: PrState::from_github(&s("state"), v.get("isDraft").and_then(Value::as_bool).unwrap_or(false)),
        head: s("headRefName"),
        base: s("baseRefName"),
        checks,
        review: ReviewDecision::from_github(&s("reviewDecision")),
        threads: vec![],
        mergeable: match s("mergeable").as_str() {
            "MERGEABLE" => Mergeable::Clean,
            "CONFLICTING" => Mergeable::Conflicting,
            _ => Mergeable::Unknown,
        },
        merge_methods: vec![],
    })
}

/// One entry of `statusCheckRollup`: a check run or a commit status.
fn parse_check(c: &Value) -> Option<PrCheck> {
    let s = |k: &str| c.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
    if c.get("__typename").and_then(Value::as_str) == Some("StatusContext") || c.get("context").is_some() {
        let state = match s("state").as_str() {
            "SUCCESS" => CheckState::Passing,
            "FAILURE" | "ERROR" => CheckState::Failing,
            _ => CheckState::Pending,
        };
        return Some(PrCheck { name: s("context"), state, workflow: String::new(), url: s("targetUrl") });
    }
    let name = s("name");
    if name.is_empty() {
        return None;
    }
    let state = if s("status") != "COMPLETED" {
        CheckState::Pending
    } else {
        match s("conclusion").as_str() {
            "SUCCESS" => CheckState::Passing,
            "FAILURE" | "TIMED_OUT" | "STARTUP_FAILURE" | "ACTION_REQUIRED" => CheckState::Failing,
            _ => CheckState::Skipped,
        }
    };
    Some(PrCheck { name, state, workflow: s("workflowName"), url: s("detailsUrl") })
}

const THREADS_QUERY: &str = "query($owner:String!,$name:String!,$number:Int!){repository(owner:$owner,name:$name){pullRequest(number:$number){\
reviewThreads(first:60){nodes{id isResolved isOutdated path line originalLine comments(first:20){nodes{author{login} body url}}}}\
reviews(last:30){nodes{id state body url author{login}}}\
comments(last:30){nodes{id body url author{login}}}}}}";

/// The review threads, and the reviews and comments on the pull request as a whole.
pub fn threads(repo: &str, number: u64) -> Result<Vec<ReviewThread>, String> {
    let (owner, name) = repo.split_once('/').ok_or("not a GitHub repo")?;
    let mut cmd = gh(&program()?);
    cmd.args(["api", "graphql", "-f", &format!("query={THREADS_QUERY}"), "-f", &format!("owner={owner}"), "-f", &format!("name={name}"), "-F", &format!("number={number}")]);
    parse_threads(&ok(run(cmd))?).ok_or_else(|| "GitHub sent something Mothr didn't understand".to_string())
}

/// Threads in the GraphQL answer of [`threads`]: inline ones first, then reviews that said
/// something, then comments on the pull request.
pub fn parse_threads(json: &str) -> Option<Vec<ReviewThread>> {
    let v: Value = serde_json::from_str(json).ok()?;
    let pr = v.pointer("/data/repository/pullRequest")?;
    let nodes = |p: &str| pr.pointer(p).and_then(Value::as_array).cloned().unwrap_or_default();
    let text = |n: &Value, k: &str| n.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
    let comment = |c: &Value| ThreadComment { author: c.pointer("/author/login").and_then(Value::as_str).unwrap_or("ghost").to_string(), body: text(c, "body"), url: text(c, "url") };
    let mut out = vec![];
    for t in nodes("/reviewThreads/nodes") {
        let comments: Vec<ThreadComment> = t.pointer("/comments/nodes").and_then(Value::as_array).map(|a| a.iter().map(comment).collect()).unwrap_or_default();
        if comments.is_empty() {
            continue;
        }
        let line = t.get("line").and_then(Value::as_u64).or_else(|| t.get("originalLine").and_then(Value::as_u64));
        out.push(ReviewThread {
            id: text(&t, "id"),
            path: t.get("path").and_then(Value::as_str).map(str::to_string),
            line: line.and_then(|l| u32::try_from(l).ok()),
            resolved: t.get("isResolved").and_then(Value::as_bool).unwrap_or(false),
            outdated: t.get("isOutdated").and_then(Value::as_bool).unwrap_or(false),
            comments,
        });
    }
    for r in nodes("/reviews/nodes") {
        // A review without words is just its inline threads, shown above.
        if text(&r, "body").trim().is_empty() {
            continue;
        }
        out.push(ReviewThread { id: text(&r, "id"), path: None, line: None, resolved: false, outdated: false, comments: vec![comment(&r)] });
    }
    for c in nodes("/comments/nodes") {
        out.push(ReviewThread { id: text(&c, "id"), path: None, line: None, resolved: false, outdated: false, comments: vec![comment(&c)] });
    }
    Some(out)
}

/// Open a pull request from `head` into `base` in `repo`; its URL.
pub fn create(repo: &str, head: &str, base: &str, title: &str, body: &str, draft: bool) -> Result<String, String> {
    let mut cmd = gh(&program()?);
    cmd.args(["pr", "create", "-R", repo, "--head", head, "--base", base, "--title", title, "--body", body]);
    if draft {
        cmd.arg("--draft");
    }
    let out = ok(run_for(cmd, WRITE_TIMEOUT))?;
    out.lines().rev().map(str::trim).find(|l| l.starts_with("https://")).map(str::to_string).ok_or_else(|| "GitHub didn't say where the pull request is".to_string())
}

/// Merge pull request `number` of `repo` with `method`. The branch is left alone: removing it
/// (and a chat's worktree) is a separate choice.
pub fn merge(repo: &str, number: u64, method: MergeMethod) -> Result<(), String> {
    let mut cmd = gh(&program()?);
    cmd.args(["pr", "merge", &number.to_string(), "-R", repo, method.flag()]);
    ok(run_for(cmd, WRITE_TIMEOUT)).map(|_| ())
}

/// The `.github` pull request template of the repo at `root`, if it has one.
pub fn template(root: &Path) -> Option<String> {
    ["pull_request_template.md", "PULL_REQUEST_TEMPLATE.md"]
        .iter()
        .flat_map(|f| [root.join(".github").join(f), root.join(f), root.join("docs").join(f)])
        .find_map(|p| Some(std::fs::read_to_string(p).ok()?.trim().to_string()).filter(|t| !t.is_empty()))
}

/// The ids in the URL of a check: `.../actions/runs/<run>/job/<job>`.
pub fn run_and_job(url: &str) -> Option<(u64, Option<u64>)> {
    let rest = url.split("/actions/runs/").nth(1)?;
    let mut parts = rest.split('/');
    let run = parts.next()?.parse().ok()?;
    let job = (parts.next() == Some("job")).then(|| parts.next().and_then(|j| j.split(['?', '#']).next()?.parse().ok())).flatten();
    Some((run, job))
}

/// The end of the log of a failed check, or None when GitHub keeps none (a commit status from
/// another service, or a run that's still going).
pub fn failed_log(repo: &str, check: &PrCheck) -> Option<String> {
    let (run_id, job) = run_and_job(&check.url)?;
    let mut cmd = gh(&gh_path()?);
    cmd.args(["run", "view", &run_id.to_string(), "-R", repo, "--log-failed"]);
    if let Some(job) = job {
        cmd.args(["--job", &job.to_string()]);
    }
    let out = run_for(cmd, LOG_TIMEOUT)?;
    out.ok.then(|| trim_log(&out.stdout)).filter(|l| !l.is_empty())
}

/// Lines of a log kept, and the bytes they may take.
const LOG_LINES: usize = 70;
const LOG_BYTES: usize = 6000;

/// The tail of a `gh run view --log-failed` log: without the job and step columns, the
/// timestamps or the colors, at most [`LOG_LINES`] lines.
pub fn trim_log(log: &str) -> String {
    let lines: Vec<String> = log
        .lines()
        .map(|l| {
            // "<job>\t<step>\t<timestamp> <text>"
            let text = l.splitn(3, '\t').nth(2).unwrap_or(l);
            let text = match text.split_once(' ') {
                Some((ts, rest)) if ts.len() > 19 && ts.ends_with('Z') && ts.as_bytes()[0].is_ascii_digit() => rest,
                _ => text,
            };
            strip_ansi(text).trim_end().to_string()
        })
        .filter(|l| !l.trim().is_empty())
        .collect();
    let start = lines.len().saturating_sub(LOG_LINES);
    let mut cut = start > 0;
    let mut tail = lines[start..].join("\n");
    if tail.len() > LOG_BYTES {
        let mut from = tail.len() - LOG_BYTES;
        while !tail.is_char_boundary(from) {
            from += 1;
        }
        // Start at a line, not in the middle of one.
        from = tail[from..].find('\n').map_or(from, |i| from + i + 1);
        tail = tail[from..].to_string();
        cut = true;
    }
    if cut { format!("[…]\n{tail}") } else { tail }
}

fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' && chars.peek() == Some(&'[') {
            for n in chars.by_ref() {
                if n.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// The message that asks an agent to fix failing checks. `logs` pairs each failing check with
/// the end of its log, where there is one.
pub fn fix_checks_prompt(pr: &PrDetails, logs: &[(&PrCheck, Option<String>)]) -> String {
    let mut out = format!(
        "The checks on pull request #{} (\"{}\", branch {}) are failing. Find out why from the logs below, fix it in this checkout, and run the project's own checks if you can. Don't push unless I ask.\n",
        pr.number, pr.title, pr.head
    );
    for (check, log) in logs {
        let name = if check.workflow.is_empty() || check.workflow == check.name { check.name.clone() } else { format!("{} / {}", check.workflow, check.name) };
        out.push_str(&format!("\n### {name}\n"));
        if !check.url.is_empty() {
            out.push_str(&format!("{}\n", check.url));
        }
        match log {
            Some(l) => out.push_str(&format!("\nEnd of the log:\n```\n{l}\n```\n")),
            None => out.push_str("\nGitHub has no log for it; open the link to see what it says.\n"),
        }
    }
    out
}

/// The message that sends an agent review threads to deal with.
pub fn review_prompt(pr: &PrDetails, threads: &[&ReviewThread]) -> String {
    let mut out = format!("Reviewers left {} on pull request #{} (\"{}\"). Go through each, change the code where it's right, and tell me where you disagree. Don't push unless I ask.\n", if threads.len() == 1 { "a comment" } else { "comments" }, pr.number, pr.title);
    for t in threads {
        out.push_str(&format!("\n### {}{}\n", t.place(), if t.outdated { " (the code has changed since)" } else { "" }));
        for c in &t.comments {
            let quoted: String = c.body.trim().lines().map(|l| format!("> {l}")).collect::<Vec<_>>().join("\n");
            out.push_str(&format!("{}:\n{quoted}\n", c.author));
        }
    }
    out
}

#[cfg(test)]
mod tests;
