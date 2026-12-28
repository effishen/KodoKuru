import { useEffect, useRef, useState } from "react";
import { live } from "../api";
import { Help } from "./Field";

function permission() {
  if (!window.isSecureContext || !("Notification" in window)) return "unsupported";
  return Notification.permission;
}

export function ReplySettings({ enabled, change }: { enabled: boolean; change: (on: boolean) => void }) {
  const [status, setStatus] = useState(permission);
  const [error, setError] = useState("");
  useEffect(() => {
    const refresh = () => setStatus(permission());
    window.addEventListener("focus", refresh);
    return () => window.removeEventListener("focus", refresh);
  }, []);
  const allow = async () => {
    setError("");
    try {
      const next = await Notification.requestPermission();
      setStatus(next);
      if (next === "granted") change(true);
      if (next === "default") setError("Select Allow in the browser prompt to get desktop notifications.");
    } catch {
      setError("This browser cannot enable desktop notifications. Check the site permissions.");
    }
  };
  return (
    <section className="appearance">
      <h2>Notifications</h2>
      <div className="type-controls">
        <div>
          <label className="check">
            <input type="checkbox" checked={enabled} onChange={e => {
              change(e.target.checked);
              if (e.target.checked && status === "default") void allow();
            }} />
            Notify me of replies when I switch tabs
          </label>
          <p className="muted small">Keep KodoKuru open and connected. Notifications hide message text and project names.{" "}
            <Help label="Reply notifications">KodoKuru marks the tab title when a workspace, agent or KuruCho replies. Allow desktop notifications in each browser. Select a notification to open the chat.</Help>
          </p>
        </div>
        {enabled && <div role="status">
          {status === "granted" && "Desktop notifications are on."}
          {status === "unsupported" && "Only the tab title can change here. Use HTTPS and a desktop browser that supports notifications."}
          {status === "denied" && "Only the tab title will change. Allow notifications in your browser’s site settings to get desktop alerts."}
          {status === "default" && <button className="btn" onClick={allow}>Allow desktop notifications</button>}
          {error && <p>{error}</p>}
        </div>}
      </div>
    </section>
  );
}

// Subscribe once per account. History loads, model fragments and tools are never replies.
export function useReplyNotifications(user: string, enabled: boolean, visit: (id?: string) => void) {
  const open = useRef(visit);
  open.current = visit;
  useEffect(() => {
    if (!user || !enabled) return;
    const active = new Set<Notification>();
    const lock = "kk-visible-" + user;
    const prefix = "● New reply · ";
    let release: (() => void) | undefined;
    let disposed = false;
    const clear = () => {
      for (const n of active) n.close();
      active.clear();
      if (document.title.startsWith(prefix)) document.title = document.title.slice(prefix.length);
    };
    const visibility = () => {
      release?.();
      if (document.hidden) return;
      clear();
      // A visible KodoKuru tab for this user suppresses its background siblings.
      if (navigator.locks) {
        const held = new Promise<void>(done => { release = done; });
        void navigator.locks.request(lock, { mode: "shared" }, () => held).catch(() => {});
      }
    };
    const off = live.subscribe(m => {
      if (m.live !== "reply" || !document.hidden) return;
      const notify = () => {
        if (disposed || !document.hidden) return;
        if (!document.title.startsWith(prefix)) document.title = prefix + document.title;
        if (permission() !== "granted") return;
        try {
          const n = new Notification("KodoKuru", { body: "You have a new reply.", tag: "kk-" + m.nonce });
          active.add(n);
          n.onclose = () => active.delete(n);
          n.onclick = () => {
            if (disposed) return;
            window.focus();
            open.current(m.workspace_id);
            clear();
          };
        } catch {
          // Some mobile browsers support only service worker notifications.
        }
      };
      if (!navigator.locks) notify();
      else void navigator.locks.request(lock, { ifAvailable: true }, granted => {
        if (granted) notify();
      }).catch(notify);
    });
    visibility();
    document.addEventListener("visibilitychange", visibility);
    return () => {
      disposed = true;
      release?.();
      off();
      clear();
      document.removeEventListener("visibilitychange", visibility);
    };
  }, [enabled, user]);
}
