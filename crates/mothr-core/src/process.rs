//! Starting child processes from the desktop app.

use std::path::Path;
use std::process::Command;

/// Keep a console program from opening a console window. Mothr is a GUI app on Windows (no
/// console of its own), so every agent, `git` or `--version` probe it starts would otherwise
/// flash up a window. The child still gets a hidden console, which its own children share.
/// Does nothing elsewhere.
pub fn no_window(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Have the system end `cmd` when this process goes, however it goes: a tunnel must not go on
/// pointing at a port that is no longer ours. Only Linux can; elsewhere it does nothing.
pub fn ends_with_us(cmd: &mut Command) -> &mut Command {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt as _;
        let us = std::process::id();
        // SAFETY: only async-signal-safe calls between fork and exec.
        unsafe {
            cmd.pre_exec(move || {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                // It may have gone in the meantime.
                if libc::getppid() as u32 != us {
                    return Err(std::io::Error::other("the parent is gone"));
                }
                Ok(())
            })
        };
    }
    cmd
}

/// Start `program` as a background service that outlives this process, with its output appended
/// to `log`. `key` tells services apart (the hub of one profile from another's).
///
/// On Linux with a systemd user manager it becomes a transient user unit (`mothr-hubd-<hash>`,
/// like `systemd-run --user --collect`). A plain child, even in a session of its own, stays in the
/// control group of whatever launched this process, usually the app's `app-*.scope`, and a
/// session manager or a reaper that stops that scope or sweeps the group takes it along. A unit
/// of its own is left alone when the app quits. Everywhere else, and when there is no user
/// manager or it refuses, it is a child in a session of its own (see [`detached`]).
pub fn spawn_background(program: &Path, log: &Path, key: &str) -> std::io::Result<()> {
    #[cfg(target_os = "linux")]
    if systemd_run(program, log, key) {
        return Ok(());
    }
    #[cfg(not(target_os = "linux"))]
    let _ = key;
    let log =std::fs::OpenOptions::new().create(true).append(true).open(log)?;
    let mut cmd = Command::new(program);
    cmd.stdin(std::process::Stdio::null()).stdout(log.try_clone().map(std::process::Stdio::from).unwrap_or_else(|_| std::process::Stdio::null())).stderr(std::process::Stdio::from(log));
    no_window(&mut cmd);
    detached(&mut cmd);
    let mut child = cmd.spawn()?;
    // So it doesn't linger as a zombie when it exits while this process runs.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

/// The name of the unit for service `key`: stable for one key, different between keys.
#[cfg(target_os = "linux")]
fn unit_name(key: &str) -> String {
    // FNV-1a: the same on every run and every Rust version.
    let hash = key.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    format!("mothr-hubd-{:08x}", hash & 0xffff_ffff)
}

/// Whether the environment variable can be handed to a unit.
#[cfg(target_os = "linux")]
fn passable(name: &str) -> bool {
    !name.is_empty() && !name.starts_with(|c: char| c.is_ascii_digit()) && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Run `program` as a transient user unit. False when there is no systemd user manager to ask,
/// or it didn't start the unit (a unit of that name is still there, say).
#[cfg(target_os = "linux")]
fn systemd_run(program: &Path, log: &Path, key: &str) -> bool {
    use std::time::{Duration, Instant};
    // The user manager's private socket is there when it runs; without it there is nothing to ask.
    if !std::env::var_os("XDG_RUNTIME_DIR").is_some_and(|d| Path::new(&d).join("systemd").is_dir()) {
        return false;
    }
    if let Some(dir) = log.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let mut cmd = Command::new("systemd-run");
    cmd.args(["--user", "--quiet", "--collect", "--description=Mothr background hub"]).arg(format!("--unit={}", unit_name(key)));
    // The hub works as this process would: its PATH finds the agents, and it has their logins.
    // Without a value, systemd-run takes the variable's value from its own environment, so
    // secrets don't show up in a command line.
    for name in std::env::vars_os().filter_map(|(name, _)| name.into_string().ok()).filter(|name| passable(name)) {
        cmd.arg(format!("--setenv={name}"));
    }
    cmd.arg(format!("--property=StandardOutput=append:{}", log.display())).arg(format!("--property=StandardError=append:{}", log.display()));
    cmd.arg("--").arg(program);
    cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    let Ok(mut child) = cmd.spawn() else { return false };
    // It returns once the unit has started; a manager that doesn't answer isn't waited for long.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

/// Start a child that outlives this process: its own session (Unix, so a closing terminal or a
/// logout of the launcher doesn't reach it) or its own detached, console-less process group
/// (Windows). Pair it with redirected standard streams.
pub fn detached(cmd: &mut Command) -> &mut Command {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        // SAFETY: `setsid` is async-signal-safe, and nothing else runs between fork and exec.
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }
    cmd
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn every_profile_gets_a_unit_of_its_own() {
        let a = unit_name("/home/me/.local/share/mothr");
        assert_eq!(a, unit_name("/home/me/.local/share/mothr"));
        assert_ne!(a, unit_name("/tmp/another-profile/data"));
        assert!(a.starts_with("mothr-hubd-") && a.len() == "mothr-hubd-".len() + 8 && a.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'), "{a}");
    }

    #[test]
    fn only_variables_a_unit_can_take_are_passed() {
        for ok in ["PATH", "MOTHR_HOME", "_x1"] {
            assert!(passable(ok), "{ok}");
        }
        for bad in ["", "1X", "A-B", "A=B", "A B"] {
            assert!(!passable(bad), "{bad}");
        }
    }
}
