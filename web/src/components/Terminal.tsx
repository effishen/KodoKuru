import { useEffect, useRef, useState } from "react";
import type { Terminal } from "@xterm/xterm";
import "@xterm/xterm/css/xterm.css";
import "./Terminal.css";

type Target =
  | { kind: "host"; machine: string }
  | { kind: "remote"; machine: string; revision: string }
  | { kind: "vm"; workspace: string; label: string; name: string; revision: string };
type Phase = "confirm" | "connecting" | "online" | "closed";
type Status = { phase: Phase; message: string };

function openSession(
  target: Target,
  mount: HTMLElement,
  password: string,
  update: (next: Status) => void,
) {
  let disposed = false;
  let online = false;
  let ended = false;
  let terminal: Terminal | undefined;
  let socket: WebSocket | undefined;
  let observer: ResizeObserver | undefined;
  let size = { cols: 80, rows: 24 };
  const encoder = new TextEncoder();

  const stop = () => {
    online = false;
    ended = true;
    password = "";
    if (terminal) terminal.options.disableStdin = true;
    socket?.close();
  };
  const finish = (message: string) => {
    if (disposed || ended) return;
    const retry = target.kind !== "vm" && !online;
    stop();
    update({ phase: retry ? "confirm" : "closed", message });
  };
  const sendControl = (value: object) => {
    if (online && socket?.readyState === WebSocket.OPEN) socket.send(JSON.stringify(value));
  };
  const sendBytes = (bytes: Uint8Array) => {
    if (!online || socket?.readyState !== WebSocket.OPEN) return;
    if (bytes.length > 65536 || socket.bufferedAmount > 65536) {
      update({ phase: "online", message: "Input too large. Paste a smaller section." });
      return;
    }
    for (let i = 0; i < bytes.length; i += 16384) {
      socket.send(bytes.slice(i, i + 16384));
    }
  };
  const input = (text: string) => sendBytes(encoder.encode(text));
  const start = async () => {
    const [{ Terminal }, { FitAddon }] = await Promise.all([
      import("@xterm/xterm"), import("@xterm/addon-fit"),
    ]);
    if (disposed || ended) return;
    const term = new Terminal({
      cursorBlink: true, disableStdin: true, scrollback: 3000,
      fontSize: parseFloat(getComputedStyle(mount).getPropertyValue("--terminal-size")) || 14,
      lineHeight: 1.15, fontFamily: 'ui-monospace, "SFMono-Regular", Consolas, monospace',
      theme: { background: "#16191f", foreground: "#e1e7ef", cursor: "#f3b383", selectionBackground: "#485368" },
    });
    terminal = term;
    // Never let terminal output set the page title, open a link or change the clipboard.
    for (const id of [0, 1, 2, 8, 52]) term.parser.registerOscHandler(id, () => true);
    const fit = new FitAddon();
    term.loadAddon(fit);
    term.open(mount);
    const resize = () => {
      if (disposed || !mount.clientHeight) return;
      const dims = fit.proposeDimensions();
      if (!dims || !Number.isFinite(dims.cols) || !Number.isFinite(dims.rows)) return;
      const cols = Math.min(500, Math.max(2, dims.cols));
      const rows = Math.min(200, Math.max(1, dims.rows));
      size = { cols, rows };
      if (term.cols === cols && term.rows === rows) return;
      term.resize(cols, rows);
      sendControl({ kind: "resize", ...size });
    };
    resize();
    observer = new ResizeObserver(resize);
    observer.observe(mount);
    term.onData(input);
    term.onBinary((s) => sendBytes(Uint8Array.from(s, (c) => c.charCodeAt(0))));

    const ws = new WebSocket("wss://" + location.host + "/api/terminal");
    socket = ws;
    ws.binaryType = "arraybuffer";
    ws.onopen = () => {
      if (disposed || ended) { ws.close(); return; }
      // The password is sent once, never in the socket URL or in a shell command.
      const request = target.kind === "host"
        ? { kind: "host", password }
        : target.kind === "remote" ? { kind: "remote", revision: target.revision, password }
        : { kind: "vm", workspace: target.workspace, name: target.name, revision: target.revision };
      ws.send(JSON.stringify({ ...request, ...size }));
      password = "";
    };
    ws.onmessage = (event) => {
      if (disposed || ended) return;
      if (typeof event.data === "string") {
        if (event.data !== "ready") { finish(event.data); return; }
        online = true;
        term.options.disableStdin = false;
        sendControl({ kind: "resize", ...size });
        update({ phase: "online", message: "Connected" });
        requestAnimationFrame(() => {
          if (!disposed && online) { resize(); term.focus(); }
        });
      } else if (event.data instanceof ArrayBuffer) {
        const bytes = new Uint8Array(event.data);
        term.write(bytes, () => sendControl({ kind: "ack", bytes: bytes.length }));
      }
    };
    ws.onerror = () => finish("Connection failed. Check HTTPS, your admin login and the server account.");
    ws.onclose = () => finish("Disconnected. Open a new terminal to continue.");
  };
  void start().catch(() => finish("Could not load the terminal. Reload KodoKuru and try again."));
  return {
    key: (text: string) => { input(text); terminal?.focus(); },
    clear: () => { terminal?.clear(); terminal?.focus(); },
    disconnect: () => finish("Disconnected."),
    dispose: () => {
      if (disposed) return;
      disposed = true;
      stop();
      observer?.disconnect();
      terminal?.dispose();
    },
  };
}

const keys = [
  ["Ctrl+C", "\x03"], ["Ctrl+D", "\x04"], ["Tab", "\t"], ["Esc", "\x1b"],
  ["↑", "\x1b[A"], ["↓", "\x1b[B"], ["←", "\x1b[D"], ["→", "\x1b[C"],
];

export function TerminalButton({ target, disabled }: { target: Target; disabled?: boolean }) {
  // Pin the selected target while the VM list is refreshed in the background.
  const [selected, setSelected] = useState<Target | null>(null);
  return (
    <>
      <button type="button" className={target.kind === "host" ? "btn primary" : "btn small"}
        disabled={disabled} onClick={() => setSelected(target)}>
        {target.kind === "host" ? "Open host terminal" : target.kind === "remote" ? "Open SSH terminal" : "Terminal"}
      </button>
      {selected && <TerminalDialog target={selected} close={() => setSelected(null)} />}
    </>
  );
}

function TerminalDialog({ target, close }: { target: Target; close: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const mount = useRef<HTMLDivElement>(null);
  const password = useRef<HTMLInputElement>(null);
  const session = useRef<ReturnType<typeof openSession> | null>(null);
  const [wide, setWide] = useState(false);
  const [status, update] = useState<Status>({
    phase: target.kind !== "vm" ? "confirm" : "connecting",
    message: target.kind !== "vm" ? "" : "Connecting…",
  });
  const connected = status.phase === "online";
  const checking = target.kind !== "vm" && status.phase === "connecting";
  const confirm = status.phase === "confirm" || checking;
  const closed = status.phase === "closed";
  useEffect(() => {
    if (connected) mount.current?.querySelector<HTMLTextAreaElement>(".xterm-helper-textarea")?.focus();
  }, [connected]);

  const connect = (value: string) => {
    if (!mount.current || session.current) return;
    update({ phase: "connecting", message: "Connecting…" });
    session.current = openSession(target, mount.current, value, (next) => {
      if (next.phase === "confirm") {
        session.current?.dispose();
        session.current = null;
        requestAnimationFrame(() => password.current?.focus());
      }
      update(next);
    });
  };

  useEffect(() => {
    const el = dialog.current!;
    el.showModal();
    if (target.kind === "vm") connect("");
    else password.current?.focus();
    const disconnect = () => session.current?.disconnect();
    window.addEventListener("pagehide", disconnect);
    return () => {
      window.removeEventListener("pagehide", disconnect);
      session.current?.dispose();
      session.current = null;
      el.close();
    };
  }, [target]);

  return (
    <dialog className={"kk-terminal" + (wide ? " wide" : "") + (confirm ? " confirm" : "")}
      ref={dialog} aria-label={target.kind === "vm" ? "VM terminal" : target.kind === "remote" ? "SSH terminal" : "Host terminal"}
      onKeyDown={(e) => e.stopPropagation()}
      onCancel={(e) => { e.preventDefault(); if (confirm || closed) close(); }}>
      <header>
        <div className="term-name">
          <b className={"term-type " + target.kind}>{target.kind === "host" ? "Host" : target.kind === "remote" ? "SSH" : "VM"}</b>
          <strong>{target.kind !== "vm" ? target.machine : target.label + " / " + target.name}</strong>
        </div>
        <div className="row-actions">
          {!confirm && <button className="btn ghost small" onClick={() => setWide(!wide)}>
            {wide ? "Restore" : "Expand"}
          </button>}
          <button className="btn small" onClick={close}>{confirm ? "Cancel" : closed ? "Close" : "End session"}</button>
        </div>
      </header>
      {confirm && (
        <form method="post" onSubmit={(e) => {
          e.preventDefault();
          const field = password.current;
          if (!field?.value) return;
          connect(field.value);
          field.value = "";
        }}>
          <p>{target.kind === "remote"
            ? "This shell has all the permissions of the remote user. Agent limits do not apply."
            : "This shell can read and change data across workspaces."} Confirm your identity to continue.</p>
          <label>KodoKuru admin password
            <input ref={password} type="password" disabled={checking} autoComplete="current-password" required />
          </label>
          {status.message && !checking && <p className="error" role="alert">{status.message}</p>}
          <button type="submit" disabled={checking} className="btn primary">{checking ? "Connecting…" : target.kind === "remote" ? "Connect with SSH" : "Connect to host"}</button>
        </form>
      )}
      <div className="term-screen" hidden={confirm} ref={mount} />
      {!confirm && (
        <footer>
          <div className="term-status">
            <span role="status" className={connected ? "ok" : ""}>{status.message}</span>
            {connected && <span className="muted">Closes after 15 min without input</span>}
          </div>
          {connected && <div className="term-keys">
            {keys.map(([label, value]) =>
              <button key={label} type="button" className="btn small"
                onClick={() => session.current?.key(value)}>{label}</button>)}
            <button type="button" className="btn small ghost" onClick={() => session.current?.clear()}>Clear</button>
          </div>}
        </footer>
      )}
    </dialog>
  );
}
