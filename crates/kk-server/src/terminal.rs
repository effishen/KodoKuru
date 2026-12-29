//! Private, short-lived interactive terminals. This socket never goes through
//! workspace events, model tools, diagnostic exports or the live broadcast.
use crate::{auth::{Admin, Authed}, AppState};
use axum::extract::{ws::{Message, WebSocket, WebSocketUpgrade}, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use kk_agent::Workspace;
use serde::Deserialize;
use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::OpenOptionsExt;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{unix::AsyncFd, Interest};
use tokio::process::{Child, Command};
use tokio::sync::{OwnedRwLockReadGuard, Semaphore};
use tokio::time::{interval, timeout, Instant};

const IDLE: Duration = Duration::from_secs(15 * 60);
const WRITE_LIMIT: Duration = Duration::from_secs(5);
const FRAME: usize = 32 * 1024;
const WINDOW: usize = 128 * 1024;
static SLOTS: Semaphore = Semaphore::const_new(8);

pub(crate) fn same_origin(headers: &HeaderMap) -> bool {
    // The browser cannot set the API CSRF header on a WebSocket handshake.
    // Require the exact HTTPS origin including the port. No forwarded values.
    let host = headers.get(header::HOST).and_then(|v| v.to_str().ok());
    let origin = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok());
    let same_site = matches!((host, origin), (Some(h), Some(o))
        if !h.is_empty() && o.eq_ignore_ascii_case(&format!("https://{h}")));
    same_site && headers.get_all(header::ORIGIN).iter().count() == 1
}

pub(crate) async fn upgrade(
    State(st): State<AppState>,
    Admin(user): Admin,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    if !crate::terminals_enabled(&st) || !same_origin(&headers)
        || st.rt.is_locked().await
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Ok(slot) = SLOTS.try_acquire() else {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    };
    ws.max_message_size(FRAME).max_frame_size(FRAME).on_upgrade(move |mut socket| async move {
        let _slot = slot;
        let reason = match session(&mut socket, &st, &user).await {
            Ok(()) => "Session ended.",
            Err(reason) => reason,
        };
        // Only fixed messages. A system error can contain a path or command.
        let _ = timeout(WRITE_LIMIT, socket.send(Message::Text(reason.into()))).await;
        let _ = timeout(WRITE_LIMIT, socket.send(Message::Close(None))).await;
    })
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Open {
    Host { password: String, cols: u16, rows: u16 },
    Remote { password: String, revision: String, cols: u16, rows: u16 },
    Vm { workspace: String, name: String, revision: String, cols: u16, rows: u16 },
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Control {
    Resize { cols: u16, rows: u16 },
    Ack { bytes: usize },
}

enum Guest {
    Vm { workspace: Arc<Workspace>, owner: String, _lease: OwnedRwLockReadGuard<u64> },
    Remote(kk_agent::remote::Session),
}

type ResponseResult<T> = Result<T, &'static str>;
const DENIED: &str = "Terminal access ended. Check your login and permissions.";
const CLOSED: &str = "Terminal disconnected.";
const INVALID: &str = "Invalid terminal request.";
const VM_ERROR: &str = "Could not open this VM. Check its status and network policy. Refresh the VMs tab and try again.";

pub(crate) async fn admin_active(st: &AppState, user: &Authed) -> bool {
    let uid = &user.user.id;
    st.sessions.peek(&user.token).as_ref() == Some(uid)
        && st.rt.user(uid).is_some_and(|u| u.is_admin())
        && !st.rt.is_locked().await
}

async fn authorized(st: &AppState, user: &Authed, guest: Option<&Guest>) -> bool {
    let uid = &user.user.id;
    if !admin_active(st, user).await {
        return false;
    }
    match guest {
        Some(Guest::Vm { workspace: w, owner, .. }) =>
            w.owner() == *owner && w.armed_here() && !w.monitors()
                && st.rt.workspace(w.id()).await.is_some_and(|live| Arc::ptr_eq(&live, w)),
        Some(Guest::Remote(session)) => session.authorized(&st.rt, uid).await,
        None => true,
    }
}

async fn prepare(st: &AppState, user: &Authed, request: Open)
    -> ResponseResult<(Command, Option<Guest>, u16, u16)>
{
    if !authorized(st, user, None).await { return Err(DENIED); }
    if let Open::Host { password, .. } | Open::Remote { password, .. } = &request {
        tokio::time::sleep(st.sessions.backoff()).await;
        let verified = st.rt.with_users(|v| v.login(&user.user.name, password))
            .await.map_err(|_| DENIED)?
            .is_some_and(|u| u.id == user.user.id && u.is_admin());
        st.sessions.record(verified);
        if !verified { return Err("Check your KodoKuru admin password."); }
    }
    match request {
        Open::Remote { revision, cols, rows, .. } => {
            let (cmd, session) = kk_agent::remote::terminal(&st.rt, &user.user.id, &revision)
                .await.map_err(|_| "Check SSH access in Settings → Remote machines.")?;
            Ok((cmd, Some(Guest::Remote(session)), cols, rows))
        }
        Open::Host { cols, rows, .. } => {
            let home = std::env::var_os("HOME").ok_or("The service has no home directory.")?;
            let mut cmd = Command::new("/bin/bash");
            cmd.env_clear()
                .current_dir(&home)
                .env("HOME", home)
                .env("PATH", "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin")
                .env("LANG", "C.UTF-8")
                .env("SHELL", "/bin/bash")
                .env("HISTFILE", "/dev/null")
                .env("INPUTRC", "/dev/null")
                .args(["--noprofile", "--norc", "-i"]);
            Ok((cmd, None, cols, rows))
        }
        Open::Vm { workspace, name, revision, cols, rows } => {
            let w = st.rt.workspace(&workspace).await.ok_or(VM_ERROR)?;
            let owner = w.owner();
            let (cmd, lease) = w.vm_terminal(&name, &revision).await.map_err(|_| VM_ERROR)?;
            let guest = Guest::Vm { workspace: w, owner, _lease: lease };
            Ok((cmd, Some(guest), cols, rows))
        }
    }
}

async fn session(ws: &mut WebSocket, st: &AppState, user: &Authed) -> ResponseResult<()> {
    let request = match timeout(Duration::from_secs(12), ws.recv()).await {
        Ok(Some(Ok(Message::Text(data)))) => serde_json::from_str::<Open>(&data).map_err(|_| INVALID)?,
        _ => return Err(CLOSED),
    };
    let (cmd, guest, cols, rows) = tokio::select! {
        result = timeout(Duration::from_secs(100), prepare(st, user, request)) =>
            result.map_err(|_| "Terminal setup timed out.")??,
        _ = ws.recv() => return Err(CLOSED),
    };
    if !authorized(st, user, guest.as_ref()).await { return Err(DENIED); }
    let mut pty = Pty::start(cmd, cols, rows).map_err(|_| "Could not start the terminal.")?;
    let kind = match &guest { Some(Guest::Vm { .. }) => "vm", Some(Guest::Remote(_)) => "ssh", None => "host" };
    tracing::info!(kind, "admin terminal opened");
    let result = relay(ws, &mut pty, st, user, guest.as_ref()).await;
    drop(pty);
    tracing::info!(kind, "admin terminal closed");
    result
}

// Limit both directions. The browser acknowledges output after xterm has
// parsed it, so a fast producer cannot fill a slow browser's receive queue.
async fn relay(
    ws: &mut WebSocket,
    pty: &mut Pty,
    st: &AppState,
    user: &Authed,
    guest: Option<&Guest>,
) -> ResponseResult<()> {
    let mut input = VecDeque::<u8>::new();
    let mut output = [0_u8; 8192];
    let mut outstanding = 0_usize;
    let mut last_input = Instant::now();
    let mut last_pong = last_input;
    let mut last_ping = last_input;
    let mut exited = None::<Instant>;
    let mut tick = interval(Duration::from_secs(2));
    send(ws, Message::Text("ready".into())).await?;
    loop {
        tokio::select! {
            _ = tick.tick() => {
                if !authorized(st, user, guest).await { return Err(DENIED); }
                if exited.is_some_and(|t| t.elapsed() >= Duration::from_secs(2)) {
                    return Ok(());
                }
                if last_input.elapsed() >= IDLE {
                    return Err("Session closed after 15 minutes without input.");
                }
                if last_pong.elapsed() >= Duration::from_secs(65) { return Err(CLOSED); }
                if last_ping.elapsed() >= Duration::from_secs(20) {
                    send(ws, Message::Ping(Default::default())).await?;
                    last_ping = Instant::now();
                }
            }
            _ = pty.child.wait(), if exited.is_none() => {
                // Drain final output even if the exit notification came first.
                exited = Some(Instant::now());
                input.clear();
            }
            msg = ws.recv() => match msg {
                Some(Ok(Message::Binary(bytes))) if exited.is_none() => {
                    if !authorized(st, user, guest).await { return Err(DENIED); }
                    if input.len() + bytes.len() > WINDOW {
                        return Err("Too much input at once. Paste a smaller section.");
                    }
                    if !bytes.is_empty() {
                        last_input = Instant::now();
                        input.extend(bytes.iter().copied());
                    }
                }
                Some(Ok(Message::Text(text))) => {
                    match serde_json::from_str(&text).map_err(|_| INVALID)? {
                        Control::Resize { cols, rows } =>
                            resize(pty.master.get_ref(), cols, rows).map_err(|_| INVALID)?,
                        Control::Ack { bytes } =>
                            outstanding = outstanding.checked_sub(bytes).ok_or(INVALID)?,
                    }
                }
                Some(Ok(Message::Pong(_))) => last_pong = Instant::now(),
                Some(Ok(Message::Ping(_))) => {}
                _ => return Ok(()),
            },
            written = pty.master.async_io(Interest::WRITABLE, |mut fd| {
                fd.write(input.as_slices().0)
            }), if !input.is_empty() => {
                let n = written.map_err(|_| CLOSED)?;
                if n == 0 { return Err(CLOSED); }
                input.drain(..n);
            }
            read = pty.master.async_io(Interest::READABLE, |mut fd| {
                fd.read(&mut output)
            }), if outstanding <= WINDOW - output.len() => {
                let n = match read {
                    Ok(0) => return Ok(()),
                    Ok(n) => n,
                    // A Linux PTY returns EIO when its last slave closes.
                    Err(e) if e.raw_os_error() == Some(libc::EIO) => return Ok(()),
                    Err(_) => return Err(CLOSED),
                };
                if st.sessions.peek(&user.token).is_none() { return Err(DENIED); }
                send(ws, Message::Binary(output[..n].to_vec().into())).await?;
                outstanding += n;
            }
        }
    }
}

async fn send(ws: &mut WebSocket, msg: Message) -> ResponseResult<()> {
    timeout(WRITE_LIMIT, ws.send(msg)).await.map_err(|_| CLOSED)?.map_err(|_| CLOSED)
}

fn resize(master: &File, cols: u16, rows: u16) -> io::Result<()> {
    if !(2..=500).contains(&cols) || !(1..=200).contains(&rows) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let size = libc::winsize { ws_row: rows, ws_col: cols, ws_xpixel: 0, ws_ypixel: 0 };
    // SAFETY: the file and winsize live through this synchronous ioctl.
    if unsafe { libc::ioctl(master.as_raw_fd(), libc::TIOCSWINSZ, &size) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

struct Pty {
    master: AsyncFd<File>,
    child: Child,
}

impl Pty {
    fn start(mut cmd: Command, cols: u16, rows: u16) -> io::Result<Self> {
        // Open close-on-exec from the start. Other concurrent subprocesses
        // must not accidentally inherit a terminal descriptor.
        let flags = libc::O_RDWR | libc::O_CLOEXEC | libc::O_NOCTTY | libc::O_NONBLOCK;
        let fd = unsafe { libc::posix_openpt(flags) };
        if fd < 0 { return Err(io::Error::last_os_error()); }
        // SAFETY: posix_openpt just returned a new descriptor, now owned by File.
        let file = unsafe { File::from_raw_fd(fd) };
        let mut number: libc::c_uint = 0;
        // SAFETY: file owns fd and number is valid writable storage for TIOCGPTN.
        if unsafe { libc::grantpt(fd) < 0 || libc::unlockpt(fd) < 0
            || libc::ioctl(fd, libc::TIOCGPTN, &mut number) < 0 }
        {
            return Err(io::Error::last_os_error());
        }
        let slave = OpenOptions::new().read(true).write(true)
            .custom_flags(libc::O_NOCTTY | libc::O_NOFOLLOW)
            .open(format!("/dev/pts/{number}"))?;
        resize(&file, cols, rows)?;
        // SAFETY: File owns the open, nonblocking master. We only borrow
        // it for I/O and resize. Its descriptor never changes until drop.
        let master = unsafe { AsyncFd::register(file)? };
        cmd.stdin(slave.try_clone()?).stdout(slave.try_clone()?).stderr(slave)
            .env("TERM", "xterm-256color").env("COLORTERM", "truecolor")
            .kill_on_drop(true);
        // SAFETY: after fork use only system calls and construct no strings.
        // stdin is the slave descriptor. The service must never gain privilege.
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() < 0
                    || libc::ioctl(0, libc::TIOCSCTTY, 0) < 0
                    || libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) < 0
                {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let child = cmd.spawn()?;
        Ok(Self { master, child })
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        if let Some(id) = self.child.id() {
            // SAFETY: an unreaped child owns the session created by setsid.
            // Hang up its group (including Lima's SSH client) on cancellation.
            unsafe { libc::kill(-(id as libc::pid_t), libc::SIGHUP); }
        }
        // Dropping the master hangs up the foreground job, and kill_on_drop
        // also stops a shell that ignores SIGHUP. Tokio reaps the child.
    }
}
