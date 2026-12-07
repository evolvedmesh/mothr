//! One hub per `MOTHR_HOME`: a lock on `hub.lock`, held for as long as the hub lives.
//!
//! The operating system drops the lock when the process ends, however it ends, so there is no
//! stale lock to clean up and no process id to check for being alive.

use mothr_core::HubState;
use std::fs::{File, OpenOptions, TryLockError};
use std::time::{Duration, Instant};

/// Holds the lock; dropping it (or exiting) lets the next hub start.
#[derive(Debug)]
pub struct InstanceLock {
    _file: File,
}

#[derive(Debug, PartialEq, Eq)]
pub enum LockError {
    /// Another hub holds it.
    Taken,
    Io(String),
}

impl std::fmt::Display for LockError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LockError::Taken => f.write_str("another hub is running for this MOTHR_HOME"),
            LockError::Io(e) => write!(f, "couldn't lock {}: {e}", HubState::lock_path().display()),
        }
    }
}

impl InstanceLock {
    /// Take the lock now, or say another hub has it.
    pub fn try_acquire() -> Result<Self, LockError> {
        let path = HubState::lock_path();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| LockError::Io(e.to_string()))?;
        }
        let file = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&path).map_err(|e| LockError::Io(e.to_string()))?;
        match file.try_lock() {
            Ok(()) => Ok(Self { _file: file }),
            Err(TryLockError::WouldBlock) => Err(LockError::Taken),
            Err(TryLockError::Error(e)) => Err(LockError::Io(e.to_string())),
        }
    }

    /// Like [`Self::try_acquire`], but waits up to `wait` for a hub that is on its way out (one
    /// being replaced gets a moment to let go).
    pub fn acquire(wait: Duration) -> Result<Self, LockError> {
        let deadline = Instant::now() + wait;
        loop {
            match Self::try_acquire() {
                Err(LockError::Taken) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(100)),
                other => return other,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_hub_runs_per_home_and_the_next_can_start_when_it_ends() {
        let home = tempfile::tempdir().unwrap();
        // SAFETY: the only test in this binary; nothing else reads the environment.
        unsafe { std::env::set_var("MOTHR_HOME", home.path()) };
        let first = InstanceLock::try_acquire().unwrap();
        assert_eq!(InstanceLock::try_acquire().unwrap_err(), LockError::Taken);
        // Waiting for a hub that never leaves gives up.
        assert_eq!(InstanceLock::acquire(Duration::from_millis(250)).unwrap_err(), LockError::Taken);
        drop(first);
        assert!(InstanceLock::try_acquire().is_ok());
    }
}
