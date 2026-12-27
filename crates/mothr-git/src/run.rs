//! Starting `git`.

use anyhow::{Context as _, Result, bail};
use mothr_core::process::no_window;
use std::io::Read as _;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const READ_TIMEOUT: Duration = Duration::from_secs(30);
const WRITE_TIMEOUT: Duration = Duration::from_secs(120);

fn command(repo: &Path, args: &[&str], write: bool) -> Command {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(repo);
    if !write {
        cmd.arg("--no-optional-locks");
    }
    cmd.args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_PAGER", "cat")
        .env("LC_ALL", "C")
        .stdin(Stdio::null());
    // A fetch over ssh must fail, not wait for a passphrase nobody can type.
    if write && std::env::var_os("GIT_SSH_COMMAND").is_none() {
        cmd.env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes");
    }
    no_window(&mut cmd);
    cmd
}

fn run(mut cmd: Command, timeout: Duration) -> Result<(bool, String, String)> {
    let mut child = cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().context("couldn't start git")?;
    let mut out = child.stdout.take().context("no stdout")?;
    let mut err = child.stderr.take().context("no stderr")?;
    let read_out = std::thread::spawn(move || {
        let mut b = vec![];
        out.read_to_end(&mut b).ok();
        b
    });
    let read_err = std::thread::spawn(move || {
        let mut b = vec![];
        err.read_to_end(&mut b).ok();
        b
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait()? {
            Some(s) => break s,
            None if start.elapsed() > timeout => {
                let _ = child.kill();
                let _ = child.wait();
                bail!("git took too long");
            }
            None => std::thread::sleep(Duration::from_millis(5)),
        }
    };
    let out = String::from_utf8_lossy(&read_out.join().unwrap_or_default()).into_owned();
    let err = String::from_utf8_lossy(&read_err.join().unwrap_or_default()).into_owned();
    Ok((status.success(), out, err))
}

/// Read: stdout, or git's error.
pub fn git(repo: &Path, args: &[&str]) -> Result<String> {
    let (ok, out, err) = run(command(repo, args, false), READ_TIMEOUT)?;
    if ok { Ok(out) } else { bail!("{}", first_line(&err, &out)) }
}

/// Change something: git's output, or its error.
pub fn git_write(repo: &Path, args: &[&str]) -> Result<String> {
    let (ok, out, err) = run(command(repo, args, true), WRITE_TIMEOUT)?;
    if ok { Ok(format!("{}{}", out.trim(), err.trim()).trim().to_string()) } else { bail!("{}", first_line(&err, &out)) }
}

/// [`git_write`] for an action someone asked for: when it fails, all git said, line by line.
pub fn git_act(repo: &Path, args: &[&str]) -> Result<String> {
    let mut cmd = command(repo, args, true);
    // Merge commits and a continued rebase keep the message they have.
    cmd.env("GIT_EDITOR", "true").env("GIT_SEQUENCE_EDITOR", "true");
    let (ok, out, err) = run(cmd, WRITE_TIMEOUT)?;
    let said = [out.trim(), err.trim()].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n");
    if ok { Ok(said) } else { bail!("{}", if said.is_empty() { "git failed without saying why" } else { &said }) }
}

fn first_line(err: &str, out: &str) -> String {
    let text = if err.trim().is_empty() { out } else { err };
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    // Conflicts and hints put the reason first; keep a few lines of it.
    lines.iter().take(4).copied().collect::<Vec<_>>().join(" · ")
}
