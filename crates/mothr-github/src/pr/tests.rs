use super::*;
use mothr_core::{ChecksState, ThreadComment};

const VIEW: &str = r#"{
  "number": 12, "title": "feat: ship it", "url": "https://github.com/a/b/pull/12",
  "state": "OPEN", "isDraft": true, "headRefName": "mothr/ship", "baseRefName": "dev",
  "reviewDecision": "CHANGES_REQUESTED", "mergeable": "CONFLICTING",
  "statusCheckRollup": [
    {"__typename":"CheckRun","name":"build","workflowName":"CI","status":"COMPLETED","conclusion":"SUCCESS","detailsUrl":"https://github.com/a/b/actions/runs/9/job/31"},
    {"__typename":"CheckRun","name":"test","workflowName":"CI","status":"COMPLETED","conclusion":"FAILURE","detailsUrl":"https://github.com/a/b/actions/runs/9/job/32"},
    {"__typename":"CheckRun","name":"lint","workflowName":"CI","status":"IN_PROGRESS","conclusion":"","detailsUrl":"u"},
    {"__typename":"CheckRun","name":"docs","workflowName":"Docs","status":"COMPLETED","conclusion":"SKIPPED","detailsUrl":"u"},
    {"__typename":"StatusContext","context":"ci/other","state":"PENDING","targetUrl":"https://ci.example/1"},
    {"__typename":"StatusContext","context":"ci/bad","state":"ERROR","targetUrl":"https://ci.example/2"}
  ]
}"#;

#[test]
fn a_pull_request_view_parses() {
    let pr = parse_view(VIEW).unwrap();
    assert_eq!((pr.number, pr.state, pr.review, pr.mergeable), (12, PrState::Draft, ReviewDecision::ChangesRequested, Mergeable::Conflicting));
    assert_eq!((pr.head.as_str(), pr.base.as_str()), ("mothr/ship", "dev"));
    let states: Vec<_> = pr.checks.iter().map(|c| (c.name.as_str(), c.state)).collect();
    assert_eq!(
        states,
        vec![
            ("build", CheckState::Passing),
            ("test", CheckState::Failing),
            ("lint", CheckState::Pending),
            ("docs", CheckState::Skipped),
            ("ci/other", CheckState::Pending),
            ("ci/bad", CheckState::Failing)
        ]
    );
    assert_eq!(pr.checks[1].workflow, "CI");
    assert_eq!(pr.checks_state(), ChecksState::Failing);
    assert_eq!(pr.failing().count(), 2);
    assert_eq!(pr.summary().number, 12);
}

#[test]
fn a_bare_or_odd_view_still_parses() {
    let pr = parse_view(r#"{"number":3,"state":"MERGED","statusCheckRollup":null}"#).unwrap();
    assert_eq!((pr.state, pr.review, pr.mergeable), (PrState::Merged, ReviewDecision::None, Mergeable::Unknown));
    assert!(pr.checks.is_empty());
    assert!(parse_view("nope").is_none());
    assert!(parse_view(r#"{"title":"no number"}"#).is_none());
}

#[test]
fn threads_and_reviews_parse() {
    let json = r#"{"data":{"repository":{"pullRequest":{
      "reviewThreads":{"nodes":[
        {"id":"T1","isResolved":false,"isOutdated":false,"path":"src/lib.rs","line":42,"originalLine":40,
         "comments":{"nodes":[{"author":{"login":"alice"},"body":"Use a map here","url":"u1"},{"author":null,"body":"+1","url":"u2"}]}},
        {"id":"T2","isResolved":true,"isOutdated":true,"path":"a.rs","line":null,"originalLine":7,
         "comments":{"nodes":[{"author":{"login":"bob"},"body":"nit","url":"u3"}]}},
        {"id":"T3","isResolved":false,"isOutdated":false,"path":"x.rs","line":1,"comments":{"nodes":[]}}
      ]},
      "reviews":{"nodes":[
        {"id":"R1","state":"CHANGES_REQUESTED","body":"Please add tests","url":"u4","author":{"login":"alice"}},
        {"id":"R2","state":"COMMENTED","body":"","url":"u5","author":{"login":"bob"}}
      ]},
      "comments":{"nodes":[{"id":"C1","body":"Looks good overall","url":"u6","author":{"login":"carol"}}]}
    }}}}"#;
    let t = parse_threads(json).unwrap();
    assert_eq!(t.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), vec!["T1", "T2", "R1", "C1"]);
    assert_eq!(t[0].place(), "src/lib.rs:42");
    assert_eq!(t[0].comments[1].author, "ghost");
    assert!(!t[0].resolved && t[1].resolved && t[1].outdated);
    // A thread whose line is gone falls back to the line it was made on.
    assert_eq!(t[1].place(), "a.rs:7");
    assert_eq!(t[2].place(), "Pull request");
    assert!(parse_threads(r#"{"data":{"repository":null}}"#).is_none());
}

#[test]
fn repo_settings_list_what_merges_are_allowed() {
    let info = parse_repo_info(r#"{"defaultBranchRef":{"name":"main"},"squashMergeAllowed":true,"mergeCommitAllowed":false,"rebaseMergeAllowed":true}"#).unwrap();
    assert_eq!(info.default_branch, "main");
    assert_eq!(info.merge_methods, vec![MergeMethod::Squash, MergeMethod::Rebase]);
    assert!(parse_repo_info("{}").unwrap().merge_methods.is_empty());
    assert!(parse_repo_info("x").is_none());
}

#[test]
fn a_check_url_names_its_run_and_job() {
    assert_eq!(run_and_job("https://github.com/a/b/actions/runs/9/job/32"), Some((9, Some(32))));
    assert_eq!(run_and_job("https://github.com/a/b/actions/runs/9/job/32?pr=12"), Some((9, Some(32))));
    assert_eq!(run_and_job("https://github.com/a/b/actions/runs/9"), Some((9, None)));
    assert_eq!(run_and_job("https://ci.example/1"), None);
}

#[test]
fn a_log_is_trimmed_to_its_tail_without_noise() {
    let raw = "test\tRun tests\t2026-12-01T10:00:00.1234567Z \u{1b}[31merror\u{1b}[0m: boom\ntest\tRun tests\t2026-12-01T10:00:01.0000000Z \ntest\tRun tests\t2026-12-01T10:00:02.0000000Z last line\n";
    assert_eq!(trim_log(raw), "error: boom\nlast line");
    let long: String = (0..200).map(|i| format!("job\tstep\t2026-12-01T10:00:00.0000000Z line {i}\n")).collect();
    let t = trim_log(&long);
    assert!(t.starts_with("[…]\nline 130") && t.ends_with("line 199"), "{t}");
    let wide: String = (0..40).map(|i| format!("job\tstep\t2026-12-01T10:00:00.0000000Z {i} {}\n", "x".repeat(400))).collect();
    let t = trim_log(&wide);
    assert!(t.len() <= LOG_BYTES + 8 && t.starts_with("[…]\n") && t.contains("39 xxx"));
}

#[test]
fn the_template_comes_from_github_dir_first() {
    let t = tempfile::tempdir().unwrap();
    assert_eq!(template(t.path()), None);
    std::fs::write(t.path().join("PULL_REQUEST_TEMPLATE.md"), "root\n").unwrap();
    assert_eq!(template(t.path()).as_deref(), Some("root"));
    std::fs::create_dir(t.path().join(".github")).unwrap();
    std::fs::write(t.path().join(".github/pull_request_template.md"), "## Summary\n\n## Checks\n").unwrap();
    assert_eq!(template(t.path()).as_deref(), Some("## Summary\n\n## Checks"));
    std::fs::write(t.path().join(".github/pull_request_template.md"), "  \n").unwrap();
    assert_eq!(template(t.path()).as_deref(), Some("root"));
}

fn pr() -> PrDetails {
    parse_view(VIEW).unwrap()
}

#[test]
fn the_fix_prompt_names_each_failing_check_and_its_log() {
    let pr = pr();
    let failing: Vec<&PrCheck> = pr.failing().collect();
    let text = fix_checks_prompt(&pr, &[(failing[0], Some("error: boom".into())), (failing[1], None)]);
    assert!(text.starts_with("The checks on pull request #12 (\"feat: ship it\", branch mothr/ship) are failing."));
    assert!(text.contains("### CI / test\nhttps://github.com/a/b/actions/runs/9/job/32"));
    assert!(text.contains("```\nerror: boom\n```"));
    assert!(text.contains("### ci/bad\n") && text.contains("GitHub has no log for it"));
    assert!(text.contains("Don't push unless I ask"));
}

#[test]
fn the_review_prompt_quotes_each_comment_with_its_place() {
    let pr = pr();
    let thread = ReviewThread {
        id: "T1".into(),
        path: Some("src/lib.rs".into()),
        line: Some(42),
        resolved: false,
        outdated: true,
        comments: vec![ThreadComment { author: "alice".into(), body: "Use a map\nhere".into(), url: String::new() }, ThreadComment { author: "bob".into(), body: "agreed".into(), url: String::new() }],
    };
    let general = ReviewThread { id: "R1".into(), path: None, line: None, resolved: false, outdated: false, comments: vec![ThreadComment { author: "carol".into(), body: "Add tests".into(), url: String::new() }] };
    let text = review_prompt(&pr, &[&thread, &general]);
    assert!(text.contains("Reviewers left comments on pull request #12"));
    assert!(text.contains("### src/lib.rs:42 (the code has changed since)\nalice:\n> Use a map\n> here\nbob:\n> agreed"));
    assert!(text.contains("### Pull request\ncarol:\n> Add tests"));
    assert!(review_prompt(&pr, &[&general]).contains("left a comment on"));
}
