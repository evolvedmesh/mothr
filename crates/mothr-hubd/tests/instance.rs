//! One hub per `MOTHR_HOME`, and a hub with nothing to do leaves by itself.

use mothr_core::HubState;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn hubd(home: &std::path::Path) -> Child {
    Command::new(env!("CARGO_BIN_EXE_mothr-hubd"))
        .env("MOTHR_HOME", home)
        .env("MOTHR_HUB_LOG", "stderr")
        .env("MOTHR_HUB_IDLE_SECS", "4")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

fn wait_exit(child: &mut Child, secs: u64) -> Option<std::process::ExitStatus> {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < deadline {
        if let Some(status) = child.try_wait().unwrap() {
            return Some(status);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    None
}

#[test]
fn a_second_hub_gives_way_and_an_idle_one_exits() {
    let home = std::env::temp_dir().join(format!("mothr-hubd-instance-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    // SAFETY: this test binary runs this one test, so nothing else reads the environment.
    unsafe { std::env::set_var("MOTHR_HOME", &home) };

    let mut first = hubd(&home);
    let deadline = Instant::now() + Duration::from_secs(20);
    while HubState::read().is_none() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(HubState::read().expect("the first hub writes its state").pid, first.id());

    // The second one finds the lock taken and goes at once; the first is untouched.
    let mut second = hubd(&home);
    let status = wait_exit(&mut second, 3).expect("the second hub leaves at once");
    assert!(status.success());
    assert_eq!(HubState::read().map(|s| s.pid), Some(first.id()));

    // Nobody connected, no chat working, no phone server: the first leaves by itself.
    let status = wait_exit(&mut first, 30).expect("an idle hub exits by itself");
    assert!(status.success());
    assert!(HubState::read().is_none(), "and takes its state file with it");
    let _ = std::fs::remove_dir_all(&home);
}
