//! A hub reached over real SSH: the desktop's `HubClient` with `Target::Ssh` against an `sshd` this
//! test starts for itself (user mode, loopback, a throwaway key and host key, a home folder of its
//! own: nothing of the system's SSH setup is touched). The client finds no `mothr-hubd` there,
//! uploads its own, starts it, forwards its port and connects. A second client finds the same hub.
//! Skipped where there is no `sshd` or `ssh` to run.

#![cfg(unix)]

use mothr_client::local::{Feed, HubClient, Options, Target};
use mothr_core::SshTarget;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn program(name: &str) -> Option<PathBuf> {
    let extra = ["/usr/sbin", "/usr/bin", "/usr/local/sbin", "/usr/local/bin"];
    std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect::<Vec<_>>())
        .unwrap_or_default()
        .into_iter()
        .chain(extra.iter().map(PathBuf::from))
        .map(|d| d.join(name))
        .find(|p| p.is_file())
}

struct Kill(std::process::Child);

impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn free_port() -> u16 {
    std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port()
}

#[test]
fn a_hub_is_installed_started_and_reached_over_ssh() {
    let (Some(sshd), Some(ssh), Some(keygen)) = (program("sshd"), program("ssh"), program("ssh-keygen")) else {
        eprintln!("skipped: no sshd/ssh here");
        return;
    };
    let root = std::env::temp_dir().join(format!("mothr-ssh-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let home = root.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let key = |name: &str| {
        let path = root.join(name);
        assert!(Command::new(&keygen).args(["-q", "-t", "ed25519", "-N", ""]).arg("-f").arg(&path).status().unwrap().success());
        path
    };
    let (host_key, client_key) = (key("host_key"), key("client_key"));
    std::fs::copy(root.join("client_key.pub"), root.join("authorized_keys")).unwrap();
    let port = free_port();
    // The session runs as this user but in a home of its own, with its own Mothr data.
    let config = format!(
        "Port {port}\nListenAddress 127.0.0.1\nHostKey {}\nPidFile {}\nAuthorizedKeysFile {}\nPasswordAuthentication no\nKbdInteractiveAuthentication no\nUsePAM no\nStrictModes no\nAllowTcpForwarding yes\nLogLevel ERROR\nForceCommand env HOME={} MOTHR_HOME={} /bin/sh -c \"$SSH_ORIGINAL_COMMAND\"\n",
        host_key.display(),
        root.join("sshd.pid").display(),
        root.join("authorized_keys").display(),
        home.display(),
        home.join("mothr").display(),
    );
    std::fs::write(root.join("sshd_config"), config).unwrap();
    let daemon = match Command::new(&sshd).arg("-D").arg("-f").arg(root.join("sshd_config")).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
        Ok(child) => Kill(child),
        Err(e) => {
            eprintln!("skipped: sshd won't start here: {e}");
            return;
        }
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
        if Instant::now() > deadline {
            eprintln!("skipped: sshd didn't listen (a user can't run it here?)");
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    // The client is the system's `ssh`, told to trust this throwaway host and ignore the user's config.
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let shim = bin.join("ssh");
    std::fs::write(&shim, format!("#!/bin/sh\nexec {} -F /dev/null -o UserKnownHostsFile={} -o StrictHostKeyChecking=no -o LogLevel=ERROR \"$@\"\n", ssh.display(), root.join("known_hosts").display())).unwrap();
    std::fs::set_permissions(&shim, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    // SAFETY: this test binary runs this one test, so nothing else reads the environment.
    unsafe { std::env::set_var("PATH", format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default())) };

    let options = Options {
        version: env!("CARGO_PKG_VERSION").into(),
        binary: None,
        target: Target::Ssh { target: SshTarget { host: "127.0.0.1".into(), port: Some(port), identity: Some(client_key) }, hubd: Some(PathBuf::from(env!("CARGO_BIN_EXE_mothr-hubd"))) },
    };
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let (hub, mut feed) = rt.block_on(HubClient::start(rt.handle().clone(), options.clone())).expect("the hub is installed, started and reached");
    assert!(!hub.is_local());
    let on_demand = rt.block_on(async {
        loop {
            if let Feed::Snapshot(_, on_demand) = tokio::time::timeout(Duration::from_secs(20), feed.recv()).await.expect("a snapshot").expect("the feed") {
                break on_demand;
            }
        }
    });
    assert!(on_demand, "a hub over SSH sends outlines");
    // It is the hub of that computer: its data lives in the home the session had.
    assert!(hub.info().data_dir.starts_with(&home), "{:?}", hub.info().data_dir);
    let installed = home.join(".local/lib/mothr-hubd/mothr-hubd");
    assert!(installed.is_file(), "the hub program was put there");
    assert!(std::fs::symlink_metadata(home.join(".local/bin/mothr-hubd")).is_ok(), "and linked from ~/.local/bin");
    let pid = hub.info().pid;

    // Another desktop (or this one again) finds the hub that runs, and installs nothing new.
    let modified = std::fs::metadata(&installed).unwrap().modified().unwrap();
    let (again, _feed) = rt.block_on(HubClient::start(rt.handle().clone(), options)).expect("it is found again");
    assert_eq!(again.info().pid, pid);
    assert_eq!(std::fs::metadata(&installed).unwrap().modified().unwrap(), modified);
    again.close();

    // Asking it to stop ends it (it is this test's, on its own home).
    hub.close();
    hub.post::<serde_json::Value>("/api/hub/shutdown", &serde_json::json!({})).expect("the hub stops");
    let deadline = Instant::now() + Duration::from_secs(15);
    while Path::new(&format!("/proc/{pid}")).exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
    }
    drop(daemon);
    rt.shutdown_background();
    let _ = std::fs::remove_dir_all(&root);
}
