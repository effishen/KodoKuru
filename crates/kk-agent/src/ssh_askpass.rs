//! One local OpenSSH prompt per hop. Only the socket address goes in the
//! child environment. A session owns the task and its private directory.
use anyhow::Result;
use std::{
    env, fs,
    io::{self, Write},
    os::unix::{fs::MetadataExt, net::UnixStream},
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixListener,
    process::Command,
    task::JoinHandle,
};
use zeroize::Zeroizing;

pub(super) const SOCKET: &str = "KODOKURU_ASKPASS_SOCKET";
const KEY: u8 = b'k';
const PASSWORD: u8 = b'p';

fn prompt_kind(text: &str) -> Option<u8> {
    if text.starts_with("Enter passphrase for ") || text.trim_end() == "Enter passphrase:" {
        Some(KEY)
    } else if text.trim_end().ends_with("'s password:") {
        Some(PASSWORD)
    } else {
        None
    }
}

// Run before normal CLI parsing or logging. Never echo the prompt on failure.
pub fn run_askpass() {
    let Some(path) = env::var_os(SOCKET) else {
        return;
    };
    let reply = || -> Option<()> {
        if env::var_os("SSH_ASKPASS_PROMPT").is_some() {
            return None;
        }
        let prompt = env::args_os().nth(1)?;
        let kind = prompt_kind(prompt.to_str()?)?;
        let mut socket = UnixStream::connect(path).ok()?;
        socket.set_read_timeout(Some(Duration::from_secs(3))).ok()?;
        socket.write_all(&[kind]).ok()?;
        let mut stdout = io::stdout().lock();
        let count = io::copy(&mut socket, &mut stdout).ok()?;
        stdout.flush().ok()?;
        (count > 0).then_some(())
    };
    std::process::exit(if reply().is_some() { 0 } else { 1 });
}

pub(super) fn configure(cmd: &mut Command, socket: &Path) -> Result<()> {
    cmd.env("SSH_ASKPASS", env::current_exe()?)
        .env("SSH_ASKPASS_REQUIRE", "force")
        .env(SOCKET, socket);
    Ok(())
}

// Check the peer from the kernel. An unrelated invocation of the binary
// must not be able to collect a secret from a pending socket.
fn child_helper(pid: i32) -> bool {
    fn verify(mut pid: i32) -> Option<()> {
        let me = fs::metadata("/proc/self/exe").ok()?;
        let peer = fs::metadata(format!("/proc/{pid}/exe")).ok()?;
        if (me.dev(), me.ino()) != (peer.dev(), peer.ino()) {
            return None;
        }
        // The helper is a child of ssh-keygen or ssh. A jump adds another ssh.
        for depth in 0..3 {
            let status = fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
            pid = status
                .lines()
                .find_map(|s| s.strip_prefix("PPid:"))?
                .trim()
                .parse()
                .ok()?;
            if pid == std::process::id() as i32 {
                return (depth > 0).then_some(());
            }
            let exe = fs::read_link(format!("/proc/{pid}/exe")).ok()?;
            if exe != Path::new("/usr/bin/ssh")
                && !(depth == 0 && exe == Path::new("/usr/bin/ssh-keygen"))
            {
                return None;
            }
        }
        None
    }
    verify(pid).is_some()
}

pub(super) struct Prompt {
    task: JoinHandle<()>,
    used: Arc<AtomicBool>,
}

impl Prompt {
    pub fn new(path: &Path, secret: &str, password: bool) -> Result<Self> {
        let listener = UnixListener::bind(path)?;
        let secret = Zeroizing::new(secret.to_owned());
        let used = Arc::new(AtomicBool::new(false));
        let served = used.clone();
        let task = tokio::spawn(async move {
            let _ = tokio::time::timeout(Duration::from_secs(35), async {
                let (mut client, _) = listener.accept().await?;
                let peer = client.peer_cred()?;
                if peer.uid() != unsafe { libc::geteuid() } || !peer.pid().is_some_and(child_helper)
                {
                    return Ok::<_, io::Error>(());
                }
                let expected = if password { PASSWORD } else { KEY };
                if client.read_u8().await? == expected {
                    served.store(true, Ordering::Release);
                    client.write_all(secret.as_bytes()).await?;
                }
                Ok(())
            })
            .await;
        });
        Ok(Self { task, used })
    }

    pub fn used(&self) -> bool {
        self.used.load(Ordering::Acquire)
    }
}

impl Drop for Prompt {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answer_only_supported_prompts() {
        assert_eq!(
            prompt_kind("Enter passphrase for key '/tmp/key': "),
            Some(KEY)
        );
        assert_eq!(prompt_kind("Enter passphrase: "), Some(KEY));
        assert_eq!(prompt_kind("me@example.org's password: "), Some(PASSWORD));
        for s in [
            "Confirm key",
            "New password: ",
            "Enter passphrase again: ",
            "One-time code: ",
            "",
        ] {
            assert_eq!(prompt_kind(s), None);
        }
    }
}
