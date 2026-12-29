import { useEffect, useRef, useState } from "react";
import { api } from "../api";
import { confirmDialog } from "./Dialog";
import { Help } from "./Field";
import "./Screen.css";

export type ScreenTarget = {
  workspace: string;
  name: string;
  revision: string;
  mode: "browser" | "desktop";
  online: boolean;
};

export function DisplayIcon({ browser }: { browser: boolean }) {
  return (
    <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor"
      strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round" aria-hidden>
      {browser ? <>
        <circle cx="12" cy="12" r="9" />
        <ellipse cx="12" cy="12" rx="4" ry="9" />
        <path d="M3 12h18" />
      </> : <>
        <rect x="2" y="3" width="20" height="14" rx="2" />
        <path d="M12 17v4M7 21h10" />
      </>}
    </svg>
  );
}

type Controller = "user" | "agent";
type Phase = "connecting" | "live" | "setup" | "closed";
const keys: Record<string, string> = {
  Enter: "Return", Backspace: "BackSpace", Delete: "Delete", Escape: "Escape",
  ArrowLeft: "Left", ArrowRight: "Right", ArrowUp: "Up", ArrowDown: "Down",
  Home: "Home", End: "End", PageUp: "Page_Up", PageDown: "Page_Down", " ": "space",
};

export function WorkspaceScreen({ target, close }: { target: ScreenTarget; close: () => void }) {
  const { name, mode, workspace, revision } = target;
  const browser = mode === "browser";
  const title = browser ? "Browser" : "Desktop";
  const [expanded, setExpanded] = useState(true);
  const [phase, setPhase] = useState<Phase>("connecting");
  const [control, setControl] = useState<Controller>("user");
  const [notice, setNotice] = useState("");
  const [missing, setMissing] = useState(false);
  const [attempt, retry] = useState(0);
  const [keyboard, setKeyboard] = useState(false);
  const [shared, setShared] = useState(false);
  const [transferring, setTransferring] = useState(false);
  const canvas = useRef<HTMLCanvasElement>(null);
  const connection = useRef<WebSocket | null>(null);
  const lastMove = useRef(0);
  const button = useRef<number | null>(null);
  const manual = phase === "live" && control === "user" && !transferring;
  const send = (payload: object) => {
    const socket = connection.current;
    if (socket?.readyState !== WebSocket.OPEN) return;
    socket.send(JSON.stringify(payload));
  };
  const input = (request: object) => {
    if (manual) send({ kind: "input", input: request });
  };

  useEffect(() => {
    let disposed = false;
    let failed = false;
    const socket = new WebSocket("wss://" + location.host + "/api/screen");
    connection.current = socket;
    setPhase("connecting");
    setShared(false);
    setMissing(false);
    setNotice("");
    setTransferring(false);
    const finish = (reason: string, setup = false) => {
      if (disposed || failed) return;
      failed = true;
      setMissing(setup);
      canvas.current?.getContext("2d")?.clearRect(0, 0, 1280, 800);
      setPhase("closed");
      setNotice(reason);
      setKeyboard(false);
      socket.close();
    };
    socket.onopen = () => {
      if (disposed) return;
      socket.send(JSON.stringify({ workspace, name, revision, mode }));
    };
    socket.onmessage = async ({ data }) => {
      if (disposed || failed) return;
      if (typeof data === "string") {
        const msg = JSON.parse(data);
        if (msg.error) return finish(msg.error, msg.setup);
        if (msg.notice) setNotice(msg.notice);
        if (msg.control) {
          setControl(msg.control);
          if (msg.control === "agent") setShared(true);
          setTransferring(false);
          setKeyboard(false);
          button.current = null;
          setPhase("live");
          setNotice(msg.requested ? "The agent needs you. Return control when you finish." : "");
          if (msg.requested) setExpanded(true);
        }
        return;
      }
      try {
        const image = await createImageBitmap(data);
        if (!disposed && !failed) {
          canvas.current?.getContext("2d")?.drawImage(image, 0, 0, 1280, 800);
          if (socket.readyState === WebSocket.OPEN) socket.send('{"kind":"ack"}');
        }
        image.close();
      } catch {
        finish("Could not display the VM screen.");
      }
    };
    socket.onerror = () => finish("Connection failed. Check HTTPS and your admin login.");
    socket.onclose = () => finish("Display disconnected. Check that the VM is running.");
    return () => {
      disposed = true;
      socket.close();
      connection.current = null;
    };
  }, [mode, workspace, name, revision, attempt]);

  const setup = async () => {
    if (!await confirmDialog({
      title: "Install display tools in " + name + "?",
      message: "The VM downloads Ubuntu packages, Playwright and Firefox. Setup uses sudo inside this VM. It saves the browser under /opt/kodokuru-screen. A rebuild removes these packages unless you add them to the VM recipe.",
      ok: "Install in VM",
    })) return;
    setPhase("setup");
    setNotice("");
    try {
      await api.post(`/workspaces/${workspace}/envs/${encodeURIComponent(name)}/screen-setup`,
        { confirm: name, revision });
      retry(n => n + 1);
    } catch (e: any) {
      setNotice(e.message);
      setPhase("closed");
    }
  };

  function point(node: HTMLCanvasElement, e: { clientX: number; clientY: number }) {
    const r = node.getBoundingClientRect();
    return {
      x: Math.max(0, Math.min(1279, Math.floor((e.clientX - r.left) * 1280 / r.width))),
      y: Math.max(0, Math.min(799, Math.floor((e.clientY - r.top) * 800 / r.height))),
    };
  }
  useEffect(() => {
    const node = canvas.current;
    if (!manual || !node) return;
    const wheel = (e: WheelEvent) => {
      if (!e.deltaY || e.ctrlKey) return;
      e.preventDefault();
      send({ kind: "input", input: { action: "scroll", ...point(node, e),
        delta: Math.sign(e.deltaY) * Math.min(5, Math.ceil(Math.abs(e.deltaY) / 60)) } });
    };
    node.addEventListener("wheel", wheel, { passive: false });
    return () => node.removeEventListener("wheel", wheel);
  }, [manual]);

  const type = (value: string) => {
    if (!value) return;
    if (new TextEncoder().encode(value).length > 2048) {
      setNotice("Send less text at a time. The limit is 2,048 bytes.");
      return;
    }
    input({ action: "type", value });
  };
  const key = (e: React.KeyboardEvent<HTMLCanvasElement>) => {
    if (!manual || e.nativeEvent.isComposing || e.metaKey || e.key === "Tab") return;
    if (e.ctrlKey && e.key.toLowerCase() === "v") return; // Handle the paste event.
    if (!e.altKey && !e.ctrlKey && [...e.key].length === 1) {
      e.preventDefault();
      type(e.key);
      return;
    }
    const k = keys[e.key] || (/^(F[1-9]|F1[0-2]|[a-zA-Z0-9])$/.test(e.key) ? e.key : "");
    if (!k) return;
    e.preventDefault();
    e.stopPropagation();
    input({ action: "key", value: [e.ctrlKey && "ctrl", e.altKey && "alt", e.shiftKey && "shift", k]
      .filter(Boolean).join("+") });
  };
  const release = (e: React.PointerEvent<HTMLCanvasElement>) => {
    if (button.current === null || !e.isPrimary) return;
    input({ action: "up", button: button.current, ...point(e.currentTarget, e) });
    button.current = null;
  };

  return (
    <section className={`vm-screen ${expanded ? "expanded" : "docked"}`} aria-label={title + " in " + name}>
      <div className="screen-head">
        <span className="screen-title">
          <DisplayIcon browser={browser} /><strong>{title}</strong>
          <span className="muted small">{name}</span>
        </span>
        {phase === "live" && (
          <span className="screen-owner">
            <i className={manual ? "mine" : ""} />
            {transferring ? "Switching…" : manual ? "You control" : "Agent controls"}
          </span>
        )}
        <div className="screen-actions">
          {phase === "live" && (
            <button className="btn primary small" disabled={transferring} onClick={() => {
              setTransferring(true);
              send({ kind: manual ? "give" : "take" });
            }}>{!manual ? "Take control" : shared ? "Return to agent" : "Give to agent"}</button>
          )}
          <button className="btn small" onClick={() => setExpanded(!expanded)}>
            {expanded ? "Show chat" : "Expand"}
          </button>
          <button className="btn small ghost" onClick={close}>
            {phase === "closed" ? "Close" : "End session"}
          </button>
        </div>
      </div>
      {phase === "live" && (
        <div className="screen-help small">
          {manual ? "The agent can use signed-in pages when you give it control." : "Watch here. Use chat to give instructions."}
          <Help label="display control">
            You and the main agent use the same VM session. Take control before entering a password.
            Use a trusted VM. Other programs in it may see your screen.
            The agent’s observations enter chat history. Ending the session closes the temporary display.
          </Help>
        </div>
      )}
      {notice && (
        <div className="screen-notice small" role="status">{notice}
          {phase === "live" && <button className="link" onClick={() => setNotice("")}>Dismiss</button>}
        </div>
      )}
      {manual && (
        <div className="screen-tools">
          {browser && (
            <form onSubmit={e => {
              e.preventDefault();
              const field = e.currentTarget.elements.namedItem("address") as HTMLInputElement;
              const url = field.value.trim();
              if (!url) return;
              const value = /^https?:\/\//i.test(url) ? url : "https://" + url;
              if (new TextEncoder().encode(value).length > 4096) {
                setNotice("Enter a shorter address.");
                return;
              }
              input({ action: "navigate", value });
              field.value = "";
              canvas.current?.focus();
            }}>
              <input name="address" aria-label="Web address" placeholder="Enter a web address"
                autoComplete="off" spellCheck={false} inputMode="url" />
              <button className="btn small">Go</button>
            </form>
          )}
          <button className="btn small" onClick={() => setKeyboard(!keyboard)}
            aria-expanded={keyboard}>Keyboard</button>
          {["Tab", "Return", "Escape"].map(value => (
            <button key={value} className="btn small" onClick={() => {
              input({ action: "key", value });
              canvas.current?.focus();
            }}>{value === "Return" ? "Enter" : value === "Escape" ? "Esc" : value}</button>
          ))}
        </div>
      )}
      {keyboard && manual && (
        <form className="screen-tools" onSubmit={e => {
          e.preventDefault();
          const field = e.currentTarget.elements.namedItem("typing") as HTMLInputElement;
          type(field.value);
          field.value = "";
        }}>
          <input name="typing" type="password" aria-label="Text to type in the VM" autoFocus
            autoComplete="off" placeholder="Type into the selected field" />
          <button className="btn small">Send text</button>
        </form>
      )}
      <div className="screen-stage">
        <canvas width="1280" height="800" ref={canvas} tabIndex={manual ? 0 : -1}
          hidden={phase !== "live"} aria-label={title + " display"} role="application"
          onKeyDown={key}
          onPaste={e => { e.preventDefault(); type(e.clipboardData.getData("text/plain")); }}
          onContextMenu={e => e.preventDefault()}
          onPointerDown={e => {
            if (!manual || !e.isPrimary || e.button < 0 || e.button > 2) return;
            e.preventDefault();
            e.currentTarget.focus({ preventScroll: true });
            e.currentTarget.setPointerCapture(e.pointerId);
            button.current = e.button + 1;
            input({ action: "down", button: button.current, ...point(e.currentTarget, e) });
          }}
          onPointerMove={e => {
            if (!manual || !e.isPrimary || performance.now() - lastMove.current < 60) return;
            lastMove.current = performance.now();
            input({ action: "move", ...point(e.currentTarget, e) });
          }}
          onPointerUp={release} onPointerCancel={release} onLostPointerCapture={release}
        />
        {phase !== "live" && (
          <div className="screen-status" role="status">
            {phase === "setup" ? "Installing tools in the VM. This can take several minutes." :
              phase === "connecting" ? "Starting the display…" : (
                <>
                  {missing && (target.online ?
                    <button className="btn primary" onClick={setup}>Install display tools</button> :
                    <span>This VM is offline. Include the display tools in its setup script.</span>)}
                  <button className="btn" onClick={() => retry(n => n + 1)}>Try again</button>
                </>
              )}
          </div>
        )}
      </div>
    </section>
  );
}
