//! Starting child processes from the desktop app.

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
