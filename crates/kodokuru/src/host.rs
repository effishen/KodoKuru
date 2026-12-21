//! Host service and local approval command. Only the approval command can
//! modify the host. A request is never itself authority to make a change.
mod host_actions;
use anyhow::{bail, ensure, Context, Result};
use kk_core::host::{
    Action, Counts, Phase, Reply, Request, Status, Ticket, APPROVAL_WINDOW, HEARTBEAT_LIMIT,
    MAX_PACKET,
};
use kk_server::host_link::{account, exchange, LOCAL, SOCKET};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{UnixListener, UnixStream},
    sync::{Mutex, Semaphore},
    time::timeout,
};

fn log(message: &str) {
    eprintln!("[{}] {message}", chrono::Utc::now().timestamp());
}

#[derive(Default)]
struct State {
    last: Option<Instant>,
    missed: bool,
    job: Option<(Instant, Ticket)>,
}

impl State {
    fn check(&mut self) {
        if self
            .last
            .is_some_and(|t| t.elapsed().as_secs() >= HEARTBEAT_LIMIT)
            && !self.missed
        {
            log("WARNING KodoKuru has missed its heartbeat for 90 seconds");
            self.missed = true;
        }
        if let Some((started, t)) = &mut self.job {
            let age = started.elapsed().as_secs();
            if t.state == Phase::Pending {
                t.expires_in = APPROVAL_WINDOW.saturating_sub(age);
                if t.expires_in == 0 {
                    t.state = Phase::Expired;
                    log(&format!("EXPIRE {} {}", t.id, t.action.key()));
                }
            } else if t.state == Phase::Running && age >= 7200 {
                t.state = Phase::Unknown;
                log(&format!(
                    "WARNING {} Check the host before repeating this action",
                    t.id
                ));
            }
        }
    }

    fn reply(&self) -> Reply {
        Reply::Status(Status {
            last_heartbeat_seconds: self.last.map(|v| v.elapsed().as_secs()),
            ticket: self.job.as_ref().map(|(_, t)| t.clone()),
        })
    }

    fn handle(&mut self, req: Request, admin: bool) -> Reply {
        self.check();
        match req {
            Request::Pulse {} => {
                if self.last.is_none() || self.missed {
                    log("VERIFY KodoKuru is sending heartbeats");
                }
                self.last = Some(Instant::now());
                self.missed = false;
                Reply::Ok
            }
            Request::Disable {} => {
                self.last = None;
                self.missed = false;
                if let Some((_, t)) = &mut self.job {
                    if t.state == Phase::Pending {
                        t.state = Phase::Rejected;
                        t.expires_in = 0;
                        log(&format!("CANCEL {} Host monitoring is off", t.id));
                    }
                }
                log("STOP Host heartbeat checks");
                Reply::Ok
            }
            Request::Status {} => self.reply(),
            Request::Request { action } => {
                if let Some((_, t)) = &self.job {
                    if t.state == Phase::Pending && t.action == action {
                        return self.reply();
                    }
                    if matches!(t.state, Phase::Pending | Phase::Running) {
                        return Reply::Busy;
                    }
                }
                let id = hex::encode(rand::random::<[u8; 12]>());
                self.job = Some((
                    Instant::now(),
                    Ticket {
                        id: id.clone(),
                        action,
                        state: Phase::Pending,
                        expires_in: APPROVAL_WINDOW,
                    },
                ));
                log(&format!(
                    "ACTION REQUIRED Review {id} {} in the administrator terminal",
                    action.key()
                ));
                self.reply()
            }
            Request::Claim { id, action } if admin => {
                let Some((at, t)) = &mut self.job else {
                    return Reply::Obsolete;
                };
                if t.state != Phase::Pending || t.id != id || t.action != action {
                    return Reply::Obsolete;
                }
                *at = Instant::now();
                t.state = Phase::Running;
                t.expires_in = 0;
                log(&format!("APPROVE {} {}", t.id, t.action.key()));
                self.reply()
            }
            Request::Finish { id, success } if admin => {
                let Some((_, t)) = &mut self.job else {
                    return Reply::Obsolete;
                };
                if t.id != id || t.state != Phase::Running {
                    return Reply::Obsolete;
                }
                t.state = if success {
                    Phase::Succeeded
                } else {
                    Phase::Failed
                };
                log(&format!("RESULT {} {} {:?}", t.id, t.action.key(), t.state));
                self.reply()
            }
            Request::Reject { id } if admin => {
                let Some((_, t)) = &mut self.job else {
                    return Reply::Obsolete;
                };
                if t.id != id || t.state != Phase::Pending {
                    return Reply::Obsolete;
                }
                t.state = Phase::Rejected;
                t.expires_in = 0;
                log(&format!("REJECT {} {}", t.id, t.action.key()));
                self.reply()
            }
            _ => Reply::Denied,
        }
    }
}

async fn count(filter: &str, patterns: &[&str]) -> Option<u32> {
    let mut cmd = tokio::process::Command::new("/usr/bin/journalctl");
    cmd.env_clear()
        .env("LANG", "C")
        .env("PATH", "/usr/bin:/bin")
        .current_dir("/")
        .args([
            "--no-pager",
            "--quiet",
            "--since=-5min",
            "--lines=500",
            "--output=cat",
            filter,
        ])
        .kill_on_drop(true)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped());
    let mut child = cmd.spawn().ok()?;
    let mut buf = Vec::new();
    child
        .stdout
        .take()?
        .take(512 * 1024 + 1)
        .read_to_end(&mut buf)
        .await
        .ok()?;
    if buf.len() > 512 * 1024 || !child.wait().await.ok()?.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&buf);
    Some(
        text.lines()
            .filter(|s| patterns.iter().any(|p| s.contains(p)))
            .count() as u32,
    )
}

async fn statistics() -> Counts {
    log("READ /usr/bin/journalctl SSH and sudo failure counts for the last five minutes");
    let (failed_ssh, failed_sudo) = tokio::join!(
        count(
            "--unit=ssh.service",
            &["Failed password", "Failed publickey"]
        ),
        count(
            "_COMM=sudo",
            &[
                "authentication failure",
                "incorrect password",
                "NOT in sudoers",
                "not in the sudoers"
            ]
        )
    );
    Counts {
        failed_ssh,
        failed_sudo,
    }
}

#[derive(Default)]
struct Broker {
    state: Mutex<State>,
    counts: Mutex<Option<(Instant, Counts)>>,
}

async fn serve_one(mut stream: UnixStream, app_uid: u32, broker: Arc<Broker>) -> Result<()> {
    let uid = stream.peer_cred()?.uid();
    if uid != 0 && uid != app_uid {
        return Ok(());
    }
    let mut bytes = Vec::new();
    (&mut stream)
        .take(MAX_PACKET + 1)
        .read_to_end(&mut bytes)
        .await?;
    if bytes.len() as u64 > MAX_PACKET {
        return Ok(());
    }
    let req = serde_json::from_slice::<Request>(&bytes)?;
    let reply = match req {
        Request::Counts {} => {
            if !broker
                .state
                .lock()
                .await
                .last
                .is_some_and(|t| t.elapsed().as_secs() < HEARTBEAT_LIMIT)
            {
                Reply::Denied
            } else {
                let mut cache = broker.counts.lock().await;
                if cache
                    .as_ref()
                    .is_none_or(|(t, _)| t.elapsed().as_secs() >= 45)
                {
                    *cache = Some((Instant::now(), statistics().await));
                }
                Reply::Counts(cache.as_ref().unwrap().1.clone())
            }
        }
        other => broker.state.lock().await.handle(other, uid == 0),
    };
    stream.write_all(&serde_json::to_vec(&reply)?).await?;
    stream.shutdown().await?;
    Ok(())
}

fn listener() -> Result<UnixListener> {
    use std::{
        env,
        os::{fd::FromRawFd, unix::net::UnixListener as StdListener},
    };
    if env::var_os("LISTEN_FDS").is_none() {
        return Ok(UnixListener::bind(LOCAL)?);
    }
    ensure!(
        env::var("LISTEN_PID")? == std::process::id().to_string() && env::var("LISTEN_FDS")? == "1",
        "Expected a single socket from systemd"
    );
    // systemd passes its first listening descriptor as fd 3. Check that
    // it exists and mark it close-on-exec before taking ownership.
    // SAFETY: fcntl on a numeric fd either sets its flags or returns an error.
    ensure!(
        unsafe { libc::fcntl(3, libc::F_SETFD, libc::FD_CLOEXEC) } == 0,
        "Missing systemd socket"
    );
    // SAFETY: the descriptor is passed to this process once by the unit.
    let socket = unsafe { StdListener::from_raw_fd(3) };
    ensure!(
        socket.local_addr()?.as_pathname() == Some(std::path::Path::new(SOCKET)),
        "Unexpected systemd socket"
    );
    socket.set_nonblocking(true)?;
    Ok(UnixListener::from_std(socket)?)
}

async fn serve() -> Result<()> {
    ensure!(cfg!(target_os = "linux"), "The host service requires Linux");
    let app_uid = account()?;
    let listener = listener()?;
    log(&format!(
        "LISTEN Local host requests from uid {app_uid}. Only root can approve."
    ));
    let broker = Arc::new(Broker::default());
    let capacity = Arc::new(Semaphore::new(16));
    let mut timer = tokio::time::interval(Duration::from_secs(5));
    loop {
        tokio::select! {
            _=timer.tick()=>broker.state.lock().await.check(),
            conn=listener.accept()=>{
                let (s,_)=conn?;
                let Ok(permit)=capacity.clone().try_acquire_owned() else {continue};
                let broker=broker.clone();
                tokio::spawn(async move{
                    let _permit=permit;
                    // Do not put untrusted input, parser errors or journal data in logs.
                    let _=timeout(Duration::from_millis(2500),serve_one(s,app_uid,broker)).await;
                });
            }
        }
    }
}

async fn status(req: Request) -> Result<Status> {
    match exchange(req).await? {
        Reply::Status(s) => Ok(s),
        Reply::Busy => bail!("Another action is pending or running"),
        Reply::Obsolete => bail!("The request has expired, changed, or was already handled"),
        _ => bail!("The host service did not accept this request"),
    }
}

fn show(s: Status) {
    match s.last_heartbeat_seconds {
        Some(n) if n >= HEARTBEAT_LIMIT => log(&format!("WARNING Last heartbeat {n} seconds ago")),
        Some(n) => log(&format!("VERIFY Last heartbeat {n} seconds ago")),
        None => log("STATUS No heartbeat received since monitoring stopped or the service started"),
    }
    if let Some(t) = s.ticket {
        log(&format!(
            "STATUS {} {} {:?} — {}",
            t.id,
            t.action.key(),
            t.state,
            t.action.label()
        ));
        if t.state == Phase::Pending {
            log(&format!(
                "ACTION REQUIRED Within {} seconds, use approve {} {} or reject {} as root",
                t.expires_in,
                t.id,
                t.action.key(),
                t.id
            ));
        }
    } else {
        log("STATUS No pending requests")
    }
}

fn action(key: &str) -> Result<Action> {
    Action::parse(key).context("Unknown action. Run kodokuru-host actions to list them")
}

async fn approve(id: &str, action: Action) -> Result<()> {
    let claimed = status(Request::Claim {
        id: id.to_owned(),
        action,
    })
    .await?;
    ensure!(
        claimed
            .ticket
            .is_some_and(|t| t.id == id && t.action == action && t.state == Phase::Running),
        "The approved action does not match the request"
    );
    log(&format!("START {id} {}", action.label()));
    let result = host_actions::execute(action);
    let ack = status(Request::Finish {
        id: id.to_owned(),
        success: result.is_ok(),
    })
    .await;
    if let Err(e) = ack {
        log(&format!(
            "WARNING Could not record the result. Check the host. {e}"
        ));
    }
    result?;
    log(&format!("COMPLETE {id} {}", action.label()));
    Ok(())
}

async fn review() -> Result<()> {
    use std::io::{stderr, stdin, IsTerminal};
    ensure!(
        stdin().is_terminal() && stderr().is_terminal(),
        "Use an administrator terminal for interactive review"
    );
    let current = status(Request::Status {}).await?;
    let pending = current.ticket.clone().filter(|t| t.state == Phase::Pending);
    show(current);
    let Some(t) = pending else { return Ok(()) };
    log("CAUTION Updates and restarts can interrupt connections. Verify the action before approval.");
    log("[A] Approve this request   [R] Reject   [Enter] Leave pending");
    let mut line = String::new();
    stdin().read_line(&mut line)?;
    match line.trim().to_ascii_lowercase().as_str() {
        "a" => approve(&t.id, t.action).await?,
        "r" => show(status(Request::Reject { id: t.id }).await?),
        _ => log("No decision sent"),
    }
    Ok(())
}

async fn cli() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    // SAFETY: geteuid has no preconditions.
    let root = unsafe { libc::geteuid() } == 0;
    match args.as_slice() {
        [cmd] if cmd == "serve" && root => return serve().await,
        [cmd] if cmd == "review" && root => return review().await,
        [cmd] if cmd == "actions" => {
            for a in Action::ALL {
                log(&format!("ACTION {} — {}", a.key(), a.label()));
            }
        }
        [cmd] if cmd == "status" => show(status(Request::Status {}).await?),
        [cmd, key] if cmd == "request" => show(status(Request::Request {action: action(key)?}).await?),
        [cmd, id] if cmd == "reject" && root => show(status(Request::Reject {id: id.clone()}).await?),
        [cmd, id, key] if cmd == "approve" && root => return approve(id, action(key)?).await,
        _ => bail!("Usage: kodokuru-host actions | status | request ACTION | serve (root) | review (root) | approve ID ACTION (root) | reject ID (root)"),
    }
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    if let Err(e) = cli().await {
        log(&format!("FAILED {e:#}"));
        std::process::exit(1);
    }
}
