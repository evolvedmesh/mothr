//! A hub on another computer, reached over SSH.
//!
//! The system's `ssh` does the work, with the user's keys, agent and `~/.ssh/config` and never a
//! prompt (`BatchMode`): Mothr checks that `mothr-hubd` is on the other computer and puts this
//! version there when it isn't (uploaded over the same connection), asks it to start
//! (`mothr-hubd start`, which answers with the hub's `hub.json`), and forwards the hub's loopback
//! port to a free one here with `ssh -N -L`. The forward lives as long as the [`Forward`].
//!
//! Only Linux and macOS computers can run a hub this way; `ssh.exe` of Windows 10 and later is
//! the client on a Windows desktop.

use anyhow::{Context as _, bail};
use mothr_core::{HubState, SshTarget};
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::process::{Child, Command};

/// Where the hub program goes on the other computer, below its home folder. Same place
/// `install.sh --hub` puts it.
pub const REMOTE_DIR: &str = ".local/lib/mothr-hubd";
/// The line `mothr-hubd start` prints before the hub's state, so a shell that greets with a
/// banner can't be mistaken for it.
pub const STATE_MARK: &str = "MOTHR_HUB ";

const CONNECT_TIMEOUT_SECS: u32 = 10;
const SCRIPT_TIMEOUT: Duration = Duration::from_secs(40);
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(300);
const FORWARD_WAIT: Duration = Duration::from_secs(15);

/// What the other computer has.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RemoteProbe {
    /// The path of an installed `mothr-hubd`.
    pub bin: Option<String>,
    /// Its version.
    pub version: Option<String>,
    /// `uname -s`.
    pub os: String,
    /// `uname -m`.
    pub arch: String,
}

impl RemoteProbe {
    /// The names release assets use for this system: (`linux` | `macos`, `x64` | `arm64`).
    pub fn platform(&self) -> Option<(&'static str, &'static str)> {
        match (self.os.as_str(), self.arch.as_str()) {
            ("Linux", "x86_64" | "amd64") => Some(("linux", "x64")),
            ("Darwin", "arm64" | "aarch64") => Some(("macos", "arm64")),
            _ => None,
        }
    }

    /// Whether this system is the one this desktop runs on (so its own `mothr-hubd` fits).
    pub fn is_this_system(&self) -> bool {
        let ours = match (std::env::consts::OS, std::env::consts::ARCH) {
            ("linux", "x86_64") => ("Linux", "x86_64"),
            ("linux", "aarch64") => ("Linux", "aarch64"),
            ("macos", "aarch64") => ("Darwin", "arm64"),
            _ => return false,
        };
        self.os == ours.0 && (self.arch == ours.1 || (ours.0 == "Linux" && ours.1 == "aarch64" && self.arch == "arm64"))
    }
}

/// What to run on the other computer to find out what it has (the script goes to `sh -s`).
pub const PROBE_SCRIPT: &str = r#"for c in "$HOME/.local/lib/mothr-hubd/mothr-hubd" "$(command -v mothr-hubd 2>/dev/null)"; do
  if [ -n "$c" ] && [ -x "$c" ]; then
    echo "bin=$c"
    echo "version=$("$c" --version 2>/dev/null | sed 's/^mothr-hubd //')"
    break
  fi
done
echo "os=$(uname -s)"
echo "arch=$(uname -m)"
"#;

/// Read what [`PROBE_SCRIPT`] printed (anything else it prints, such as a login banner, is
/// skipped).
pub fn parse_probe(out: &str) -> RemoteProbe {
    let mut probe = RemoteProbe::default();
    for line in out.lines() {
        let Some((key, value)) = line.trim().split_once('=') else { continue };
        let value = value.trim();
        match key {
            "bin" if !value.is_empty() => probe.bin = Some(value.to_string()),
            "version" if !value.is_empty() => probe.version = Some(value.to_string()),
            "os" => probe.os = value.to_string(),
            "arch" => probe.arch = value.to_string(),
            _ => {}
        }
    }
    probe
}

/// The hub's state out of what `mothr-hubd start` printed.
pub fn parse_state(out: &str) -> anyhow::Result<HubState> {
    let json = out.lines().rev().find_map(|l| l.trim().strip_prefix(STATE_MARK)).context("the hub didn't say where it listens")?;
    serde_json::from_str(json).context("the hub's state wasn't readable")
}

/// `s` as one word for a POSIX shell.
pub fn shell_quote(s: &str) -> String {
    if !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "/._-+=:@%".contains(c)) {
        return s.to_string();
    }
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// What puts the program arriving on stdin where [`PROBE_SCRIPT`] looks for it: next to its
/// siblings, written under another name first and moved in (a running hub keeps its old file),
/// checked to run, and linked from `~/.local/bin` unless something else is there already.
pub fn install_script() -> String {
    format!(
        r#"set -e
d="$HOME/{REMOTE_DIR}"
mkdir -p "$d" "$HOME/.local/bin"
cat > "$d/.mothr-hubd.new"
chmod 755 "$d/.mothr-hubd.new"
"$d/.mothr-hubd.new" --version >/dev/null
mv -f "$d/.mothr-hubd.new" "$d/mothr-hubd"
if [ ! -e "$HOME/.local/bin/mothr-hubd" ] && [ ! -L "$HOME/.local/bin/mothr-hubd" ]; then ln -s "$d/mothr-hubd" "$HOME/.local/bin/mothr-hubd"; fi
"#
    )
}

/// Make ssh's complaint something to act on.
pub fn explain(host: &str, stderr: &str) -> String {
    let err = stderr.trim();
    let lower = err.to_ascii_lowercase();
    if lower.contains("permission denied") || lower.contains("no more authentication methods") {
        format!("{host} didn't accept your SSH keys. Mothr never asks for a password: add a key (ssh-add, or IdentityFile in ~/.ssh/config) and check that `ssh {host}` logs in")
    } else if lower.contains("host key verification failed") || lower.contains("remote host identification has changed") {
        format!("{host}'s host key isn't trusted yet. Run `ssh {host}` once in a terminal and accept it, then try again")
    } else if lower.contains("could not resolve hostname") || lower.contains("name or service not known") || lower.contains("nodename nor servname") {
        format!("Can't find {host}. Check the name (or the Host entry in ~/.ssh/config)")
    } else if lower.contains("connection refused") {
        format!("{host} refused the connection. Is its SSH server running, and is the port right?")
    } else if lower.contains("timed out") || lower.contains("no route to host") || lower.contains("network is unreachable") {
        format!("Can't reach {host}. Check the network or VPN")
    } else if err.is_empty() {
        format!("ssh to {host} failed")
    } else {
        err.lines().last().unwrap_or(err).to_string()
    }
}

/// A forwarded port; the forward ends when this is dropped.
pub struct Forward {
    child: Child,
    local_port: u16,
    remote_port: u16,
}

impl Forward {
    pub fn local_port(&self) -> u16 {
        self.local_port
    }

    pub fn remote_port(&self) -> u16 {
        self.remote_port
    }

    /// Whether `ssh` is still running.
    pub fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }
}

/// ssh to one computer.
#[derive(Debug, Clone)]
pub struct Ssh {
    target: SshTarget,
}

impl Ssh {
    pub fn new(target: SshTarget) -> Self {
        Self { target }
    }

    pub fn host(&self) -> &str {
        &self.target.host
    }

    /// The options and the host: everything before what to run (or to forward).
    pub fn args(&self) -> Vec<String> {
        let mut args: Vec<String> = ["-o", "BatchMode=yes", "-o", &format!("ConnectTimeout={CONNECT_TIMEOUT_SECS}"), "-o", "ServerAliveInterval=15", "-o", "ServerAliveCountMax=3"].map(String::from).to_vec();
        if let Some(port) = self.target.port {
            args.extend(["-p".into(), port.to_string()]);
        }
        if let Some(key) = &self.target.identity {
            args.extend(["-i".into(), key.display().to_string()]);
        }
        // A host starting with "-" would be taken for an option.
        args.extend(["--".into(), self.target.host.clone()]);
        args
    }

    /// `ssh -N -L 127.0.0.1:<local>:127.0.0.1:<remote> host`.
    pub fn forward_args(&self, local: u16, remote: u16) -> Vec<String> {
        let mut args: Vec<String> = ["-N", "-o", "ExitOnForwardFailure=yes", "-L", &format!("127.0.0.1:{local}:127.0.0.1:{remote}")].map(String::from).to_vec();
        args.extend(self.args());
        args
    }

    fn command(&self, args: Vec<String>) -> Command {
        let mut cmd = Command::new("ssh");
        cmd.args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
        mothr_core::process::no_window(cmd.as_std_mut());
        cmd
    }

    fn spawn_error(e: std::io::Error) -> anyhow::Error {
        if e.kind() == std::io::ErrorKind::NotFound {
            anyhow::anyhow!("Mothr needs the `ssh` program (OpenSSH), and it isn't installed")
        } else {
            anyhow::anyhow!("couldn't run ssh: {e}")
        }
    }

    /// Run `remote` (a command line for the other computer's `sh`) with `input` on its stdin;
    /// its stdout.
    async fn run(&self, remote: &str, input: &[u8], limit: Duration) -> anyhow::Result<String> {
        let mut args = self.args();
        args.push(remote.to_string());
        let mut child = self.command(args).spawn().map_err(Self::spawn_error)?;
        let mut stdin = child.stdin.take().context("no stdin")?;
        let mut stdout = child.stdout.take().context("no stdout")?;
        let mut stderr = child.stderr.take().context("no stderr")?;
        let input = input.to_vec();
        let job = async move {
            // The other side may stop reading before the end (an error); its stderr says why.
            let _ = stdin.write_all(&input).await;
            drop(stdin);
            let (mut out, mut err) = (vec![], vec![]);
            let _ = tokio::join!(stdout.read_to_end(&mut out), stderr.read_to_end(&mut err));
            let status = child.wait().await;
            (status, out, err)
        };
        let (status, out, err) = tokio::time::timeout(limit, job).await.map_err(|_| anyhow::anyhow!("{} didn't answer in time", self.host()))?;
        let status = status.context("ssh ended unexpectedly")?;
        if !status.success() {
            bail!(explain(self.host(), &String::from_utf8_lossy(&err)));
        }
        Ok(String::from_utf8_lossy(&out).into_owned())
    }

    /// Run a script with the other computer's `sh`.
    async fn script(&self, script: &str, limit: Duration) -> anyhow::Result<String> {
        self.run("sh -s", script.as_bytes(), limit).await
    }

    /// What the other computer has.
    pub async fn probe(&self) -> anyhow::Result<RemoteProbe> {
        Ok(parse_probe(&self.script(PROBE_SCRIPT, SCRIPT_TIMEOUT).await?))
    }

    /// Put the program at `binary` on the other computer.
    pub async fn upload_hubd(&self, binary: &Path) -> anyhow::Result<()> {
        let bytes = tokio::fs::read(binary).await.with_context(|| format!("couldn't read {}", binary.display()))?;
        // The script is the command; the program arrives on stdin for its `cat`.
        let script = install_script();
        let remote = format!("sh -c {}", shell_quote(&script));
        self.run(&remote, &bytes, UPLOAD_TIMEOUT).await.map(|_| ())
    }

    /// Start the hub there (or find the one running) and read its state.
    pub async fn start_hub(&self, bin: &str) -> anyhow::Result<HubState> {
        let out = self.script(&format!("exec {} start\n", shell_quote(bin)), SCRIPT_TIMEOUT).await?;
        parse_state(&out)
    }

    /// Forward a free port of this computer to the hub's `remote_port` there, and wait until
    /// it carries.
    pub async fn forward(&self, remote_port: u16) -> anyhow::Result<Forward> {
        let local_port = {
            let probe = std::net::TcpListener::bind(("127.0.0.1", 0)).context("no free port to forward to")?;
            probe.local_addr()?.port()
        };
        let mut child = self.command(self.forward_args(local_port, remote_port)).spawn().map_err(Self::spawn_error)?;
        drop(child.stdin.take());
        let deadline = tokio::time::Instant::now() + FORWARD_WAIT;
        loop {
            if let Ok(Some(_)) = child.try_wait() {
                let mut err = String::new();
                if let Some(mut stderr) = child.stderr.take() {
                    let _ = stderr.read_to_string(&mut err).await;
                }
                bail!(explain(self.host(), &err));
            }
            if tokio::net::TcpStream::connect(("127.0.0.1", local_port)).await.is_ok() {
                break;
            }
            if tokio::time::Instant::now() >= deadline {
                bail!("{} didn't open the forwarded port in time", self.host());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        // Nobody reads its output: don't let a full pipe stop it.
        if let Some(mut stderr) = child.stderr.take() {
            tokio::spawn(async move {
                let mut sink = vec![];
                let _ = stderr.read_to_end(&mut sink).await;
            });
        }
        Ok(Forward { child, local_port, remote_port })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target() -> SshTarget {
        SshTarget { host: "me@devbox".into(), port: Some(2222), identity: Some("/home/me/.ssh/id_work".into()) }
    }

    #[test]
    fn the_command_line_never_prompts_and_ends_with_the_host() {
        let args = Ssh::new(target()).args();
        assert_eq!(
            args.join(" "),
            "-o BatchMode=yes -o ConnectTimeout=10 -o ServerAliveInterval=15 -o ServerAliveCountMax=3 -p 2222 -i /home/me/.ssh/id_work -- me@devbox"
        );
        let plain = Ssh::new(SshTarget { host: "devbox".into(), ..Default::default() }).args();
        assert!(!plain.contains(&"-p".to_string()) && !plain.contains(&"-i".to_string()));
        assert_eq!(plain.last().map(String::as_str), Some("devbox"));
    }

    #[test]
    fn a_forward_binds_loopback_only() {
        let args = Ssh::new(target()).forward_args(50123, 41000);
        assert_eq!(&args[..5], ["-N", "-o", "ExitOnForwardFailure=yes", "-L", "127.0.0.1:50123:127.0.0.1:41000"]);
        assert_eq!(args.last().map(String::as_str), Some("me@devbox"));
    }

    #[test]
    fn a_host_cannot_pass_as_an_option() {
        let args = Ssh::new(SshTarget { host: "-oProxyCommand=evil".into(), ..Default::default() }).args();
        let dashes = args.iter().position(|a| a == "--").unwrap();
        assert_eq!(args[dashes + 1], "-oProxyCommand=evil");
        assert_eq!(args.len(), dashes + 2);
    }

    #[test]
    fn words_are_quoted_for_the_remote_shell() {
        assert_eq!(shell_quote("/home/me/.local/lib/mothr-hubd/mothr-hubd"), "/home/me/.local/lib/mothr-hubd/mothr-hubd");
        assert_eq!(shell_quote("a b"), "'a b'");
        assert_eq!(shell_quote("it's"), "'it'\\''s'");
        assert_eq!(shell_quote(""), "''");
        // The upload script travels as one argument and has to survive that.
        let quoted = shell_quote(&install_script());
        assert!(quoted.starts_with('\'') && quoted.ends_with('\''));
        assert!(!install_script().contains('\''));
    }

    #[test]
    fn what_the_other_computer_has_is_read_from_its_answer() {
        let out = "Welcome to devbox!\nbin=/home/me/.local/lib/mothr-hubd/mothr-hubd\nversion=0.4.1\nos=Linux\narch=x86_64\n";
        let probe = parse_probe(out);
        assert_eq!(probe.bin.as_deref(), Some("/home/me/.local/lib/mothr-hubd/mothr-hubd"));
        assert_eq!(probe.version.as_deref(), Some("0.4.1"));
        assert_eq!(probe.platform(), Some(("linux", "x64")));
        let bare = parse_probe("os=Darwin\narch=arm64\n");
        assert_eq!(bare.bin, None);
        assert_eq!(bare.platform(), Some(("macos", "arm64")));
        assert_eq!(parse_probe("os=FreeBSD\narch=amd64\n").platform(), None);
        assert_eq!(parse_probe("os=Linux\narch=aarch64\n").platform(), None);
    }

    #[test]
    fn the_hubs_state_is_found_among_banners() {
        let state = r#"{"pid":42,"port":40123,"token":"abcdefghijklmnopqrstuvwxyz0123456789","protocol":1,"version":"0.4.1","started_at":"2026-12-06T10:00:00Z"}"#;
        let out = format!("Last login: Fri\nwelcome!\n{STATE_MARK}{state}\n");
        let parsed = parse_state(&out).unwrap();
        assert_eq!((parsed.pid, parsed.port, parsed.version.as_str()), (42, 40123, "0.4.1"));
        assert!(parse_state("welcome!\n").is_err());
        assert!(parse_state(&format!("{STATE_MARK}not json\n")).is_err());
    }

    #[test]
    fn ssh_errors_say_what_to_do() {
        assert!(explain("devbox", "me@devbox: Permission denied (publickey).").contains("SSH keys"));
        assert!(explain("devbox", "Host key verification failed.").contains("Run `ssh devbox` once"));
        assert!(explain("devbox", "ssh: Could not resolve hostname devbox: Name or service not known").contains("Can't find devbox"));
        assert!(explain("devbox", "ssh: connect to host devbox port 22: Connection refused").contains("refused"));
        assert!(explain("devbox", "ssh: connect to host devbox port 22: Connection timed out").contains("network"));
        assert_eq!(explain("devbox", "something odd\nthe last line"), "the last line");
        assert_eq!(explain("devbox", ""), "ssh to devbox failed");
    }
}
