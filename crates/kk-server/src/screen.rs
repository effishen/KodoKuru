//! Live VM frames and manual input stay off the public workspace event stream.
use crate::{
    auth::{Admin, Authed},
    terminal, AppState,
};
use axum::extract::{
    ws::{Message, WebSocket, WebSocketUpgrade},
    State,
};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use kk_agent::{
    screen::{Input, Mode, Viewer},
    Workspace,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{process::Stdio, sync::Arc, time::Duration};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::{oneshot, Semaphore};
use tokio::time::{interval, timeout, Instant, MissedTickBehavior};

const DENIED: &str = "Access ended. Check your login and the workspace.";
const CLOSED: &str = "The display disconnected.";
const INVALID: &str = "Invalid display request.";
const SETUP: &str = "Could not start the display. Check the VM and install the display tools.";
const VM: &str = "Check the running VM and refresh the VMs panel.";
const IDLE: Duration = Duration::from_secs(900);
const FRAME: usize = 2 * 1024 * 1024;
static SLOTS: Semaphore = Semaphore::const_new(8);
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Open {
    workspace: String,
    name: String,
    revision: String,
    mode: Mode,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
enum Control {
    Take,
    Give,
    Input { input: Input },
    Ack,
}

pub(crate) async fn upgrade(
    State(st): State<AppState>,
    Admin(user): Admin,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    if !crate::terminals_enabled(&st)
        || !terminal::same_origin(&headers)
        || !terminal::admin_active(&st, &user).await
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Ok(slot) = SLOTS.try_acquire() else {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    };
    ws.max_message_size(16384)
        .max_frame_size(16384)
        .on_upgrade(move |mut socket| async move {
            let _slot = slot;
            if let Err(reason) = session(&mut socket, &st, &user).await {
                let _ = message(
                    &mut socket,
                    json!({"error":reason, "setup":reason == SETUP}),
                )
                .await;
            }
            let _ = send(&mut socket, Message::Close(None)).await;
        })
}

async fn send(ws: &mut WebSocket, msg: Message) -> Result<()> {
    timeout(Duration::from_secs(5), ws.send(msg))
        .await
        .map_err(|_| CLOSED)?
        .map_err(|_| CLOSED)
}

async fn message(ws: &mut WebSocket, data: Value) -> Result<()> {
    send(ws, Message::Text(data.to_string().into())).await
}

struct Access<'a> {
    st: &'a AppState,
    user: &'a Authed,
    workspace: Arc<Workspace>,
    owner: String,
}

impl Access<'_> {
    async fn check(&self) -> Result<()> {
        let w = &self.workspace;
        if w.owner() != self.owner
            || !w.armed_here()
            || w.monitors()
            || !terminal::admin_active(self.st, self.user).await
            || !self
                .st
                .rt
                .workspace(w.id())
                .await
                .is_some_and(|live| Arc::ptr_eq(&live, w))
        {
            return Err(DENIED);
        }
        Ok(())
    }
}

// The program and all arguments are fixed. The VM is untrusted. Read one
// bounded reply per request and discard stderr, which may contain private data.
struct Guest {
    child: Child,
    input: ChildStdin,
    output: ChildStdout,
}

impl Guest {
    async fn start(mut cmd: Command) -> Result<Self> {
        let mut child = cmd
            .kill_on_drop(true)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| SETUP)?;
        let input = child.stdin.take().ok_or(SETUP)?;
        let output = child.stdout.take().ok_or(SETUP)?;
        let mut guest = Self {
            child,
            input,
            output,
        };
        let ready = guest.read(128).await.map_err(|_| SETUP)?;
        if serde_json::from_slice::<Value>(&ready).ok() != Some(json!({"ready":true})) {
            return Err(SETUP);
        }
        Ok(guest)
    }

    async fn read(&mut self, limit: usize) -> Result<Vec<u8>> {
        let n = self.output.read_u32().await.map_err(|_| CLOSED)? as usize;
        if n == 0 || n > limit {
            return Err(INVALID);
        }
        let mut bytes = vec![0; n];
        self.output
            .read_exact(&mut bytes)
            .await
            .map_err(|_| CLOSED)?;
        Ok(bytes)
    }

    async fn exchange(&mut self, mut request: Vec<u8>, limit: usize) -> Result<Vec<u8>> {
        request.push(b'\n');
        timeout(Duration::from_secs(10), async {
            self.input.write_all(&request).await.map_err(|_| CLOSED)?;
            self.read(limit).await
        })
        .await
        .map_err(|_| "The VM stopped responding.")?
    }

    async fn action(&mut self, input: &Input) -> Result<Value> {
        let request = serde_json::to_vec(input).map_err(|_| INVALID)?;
        let reply = self.exchange(request, 128 * 1024).await?;
        serde_json::from_slice(&reply).map_err(|_| INVALID)
    }

    async fn reset(&mut self) -> Result<()> {
        let reply = self.exchange(br#"{"action":"reset"}"#.to_vec(), 64).await?;
        if serde_json::from_slice::<Value>(&reply).ok() != Some(json!({"ok":true})) {
            return Err(CLOSED);
        }
        Ok(())
    }

    async fn close(mut self) {
        // EOF lets Firefox and Xvfb release the profile and display first.
        drop(self.input);
        let _ = timeout(Duration::from_secs(3), self.child.wait()).await;
    }
}

async fn session(ws: &mut WebSocket, st: &AppState, user: &Authed) -> Result<()> {
    let open = match timeout(Duration::from_secs(12), ws.recv()).await {
        Ok(Some(Ok(Message::Text(data)))) => {
            serde_json::from_str::<Open>(&data).map_err(|_| INVALID)?
        }
        _ => return Err(CLOSED),
    };
    let w = st.rt.workspace(&open.workspace).await.ok_or(VM)?;
    let access = Access {
        st,
        user,
        workspace: w.clone(),
        owner: w.owner(),
    };
    access.check().await?;
    let (cmd, _lease) = w
        .vm_screen(&open.name, &open.revision, open.mode == Mode::Browser)
        .await
        .map_err(|_| VM)?;
    let mut viewer = w
        .screen
        .open(&open.name, open.mode)
        .map_err(|_| "This workspace already has an open display. End that session first.")?;
    let mut guest = tokio::select! {
        result = timeout(Duration::from_secs(35), Guest::start(cmd)) => result.map_err(|_| SETUP)??,
        _ = ws.recv() => return Err(CLOSED),
    };
    let result = relay(ws, &access, &mut viewer, &mut guest, open.mode).await;
    drop(viewer);
    guest.close().await;
    result
}

async fn relay(
    ws: &mut WebSocket,
    access: &Access<'_>,
    viewer: &mut Viewer<'_>,
    guest: &mut Guest,
    mode: Mode,
) -> Result<()> {
    access.check().await?;
    let mut agent = false;
    let mut waiting: Option<oneshot::Sender<Value>> = None;
    let mut tick = interval(Duration::from_millis(150));
    tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut activity = Instant::now();
    let mut sent = None::<Instant>;
    message(ws, json!({"control":"user"})).await?;
    loop {
        tokio::select! {
            biased;
            _ = guest.child.wait() => return Err(CLOSED),
            received = ws.recv() => {
                let data = match received {
                    Some(Ok(Message::Text(data))) => data,
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                    _ => return Ok(()),
                };
                access.check().await?;
                let control: Control = serde_json::from_str(&data).map_err(|_| INVALID)?;
                match control {
                    Control::Ack => { sent = None; continue; }
                    Control::Give if !agent => {
                        guest.reset().await?;
                        agent = true;
                        viewer.control(true);
                        message(ws, json!({"control":"agent"})).await?;
                        if let Some(done) = waiting.take() {
                            let _ = done.send(json!({"returned":true,"next":"Check status for the new turn."}));
                        }
                    }
                    Control::Take if agent => {
                        viewer.control(false);
                        agent = false;
                        guest.reset().await?;
                        message(ws, json!({"control":"user"})).await?;
                    }
                    Control::Input { input } if !agent && input.valid(mode, false) => {
                        if guest.action(&input).await? != json!({"ok":true}) {
                            message(ws, json!({"notice":"The VM could not apply that input. Check the window and try again."})).await?;
                        }
                    }
                    _ => continue,
                }
                activity = Instant::now();
            }
            request = viewer.requests.recv() => {
                let request = request.ok_or(CLOSED)?;
                access.check().await?;
                if !agent || !viewer.current(&request) { continue; }
                if matches!(request.input, Input::Handoff) {
                    viewer.control(false);
                    agent = false;
                    guest.reset().await?;
                    waiting = Some(request.reply);
                    message(ws, json!({"control":"user", "requested":true})).await?;
                } else {
                    let result = guest.action(&request.input).await?;
                    access.check().await?;
                    let _ = request.reply.send(result);
                }
                activity = Instant::now();
            }
            _ = tick.tick() => {
                access.check().await?;
                if activity.elapsed() >= IDLE {
                    return Err("Display closed after 15 minutes without input.");
                }
                if let Some(time) = sent {
                    if time.elapsed() > Duration::from_secs(60) { return Err(CLOSED); }
                    continue;
                }
                let pixels = guest.exchange(br#"{"action":"frame"}"#.to_vec(), FRAME).await?;
                if !pixels.starts_with(&[0xff, 0xd8]) { return Err(CLOSED); }
                access.check().await?;
                send(ws, Message::Binary(pixels.into())).await?;
                sent = Some(Instant::now());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::header::{HOST, ORIGIN};

    #[test]
    fn same_https_origin_and_exact_vm_required() {
        let mut headers = HeaderMap::new();
        headers.insert(HOST, "app.test:7443".parse().unwrap());
        assert!(!terminal::same_origin(&headers));
        for bad in [
            "http://app.test:7443",
            "https://other.test:7443",
            "https://app.test",
        ] {
            headers.insert(ORIGIN, bad.parse().unwrap());
            assert!(!terminal::same_origin(&headers));
        }
        headers.insert(ORIGIN, "https://app.test:7443".parse().unwrap());
        assert!(terminal::same_origin(&headers));
        headers.append(ORIGIN, "https://app.test:7443".parse().unwrap());
        assert!(!terminal::same_origin(&headers));
        for bad in [
            json!({"workspace":"w","name":"vm","mode":"browser"}),
            json!({"workspace":"w","name":"vm","mode":"host","revision":"r"}),
            json!({"workspace":"w","name":"vm","mode":"desktop","revision":"r","command":"ls"}),
        ] {
            assert!(serde_json::from_value::<Open>(bad).is_err());
        }
    }
}
