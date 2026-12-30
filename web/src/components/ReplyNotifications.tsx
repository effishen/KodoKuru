import { useEffect, useRef, useState } from "react";
import { live } from "../api";
import { Help } from "./Field";
import { kuruchoAlerts, workspaceAlerts, type AlertControls, type AlertKind } from "./Notifications";

export type ReplyOptions = Partial<Record<
  "workspace_unread" | "kurucho_unread" | "workspace_away" | "agent_away" | "kurucho_away", boolean
>>;
export type NotificationSettings = {
  enabled: boolean;
  change: (on: boolean) => void;
  options?: ReplyOptions;
  setOption: (key: keyof ReplyOptions, on: boolean) => void;
  alerts?: AlertControls;
};

function AlertGroup({ title, choices, controls }: {
  title: string;
  choices: Partial<Record<AlertKind, string>>;
  controls: AlertControls;
}) {
  const kinds = Object.keys(choices) as AlertKind[];
  const { hidden, change, saving } = controls;
  return (
    <div role="group" aria-label={title} className="type-controls">
      <div className="type-name">
        {title}
        <span className="notice-actions">
          <button className="link" disabled={saving || !hidden || !kinds.some(k => hidden.includes(k))}
            onClick={() => change(kinds, true)}>Show all</button>
          <button className="link" disabled={saving || !hidden || kinds.every(k => hidden.includes(k))}
            onClick={() => change(kinds, false)}>Hide all</button>
        </span>
      </div>
      <div className="notice-options">
        {kinds.map(k => (
          <label className="check" key={k}>
            <input type="checkbox" disabled={saving || !hidden} checked={!!hidden && !hidden.includes(k)}
              onChange={e => change([k], e.target.checked)} />
            {choices[k]}
          </label>
        ))}
      </div>
    </div>
  );
}

function permission() {
  if (!window.isSecureContext || !("Notification" in window)) return "unsupported";
  return Notification.permission;
}

export function ReplySettings({ enabled, change, options, setOption, alerts }: NotificationSettings) {
  const option = (key: keyof ReplyOptions, label: string) => (
    <label className="check">
      <input type="checkbox" checked={options?.[key] !== false}
        onChange={e => setOption(key, e.target.checked)} />
      {label}
    </label>
  );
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
      <p className="muted small">
        These choices apply to your account.{" "}
        <Help label="notification choices">
          Opening a chat marks completed work as read. Unanswered requests stay visible.
          Each approval notice clears when its request ends.
          {alerts && " Hiding a type changes the list and count. It leaves approval cards and watches in place."}
        </Help>
      </p>
      {alerts && <>
        {!alerts.hidden && <p role="status">Loading alert choices…{" "}
          <button className="link" onClick={alerts.refresh}>Retry</button>
        </p>}
        {alerts.error && <p role="alert" className="error">Could not save this choice. {alerts.error}</p>}
        <AlertGroup title="Workspace and agent alerts" choices={workspaceAlerts} controls={alerts} />
        <AlertGroup title="KuruCho alerts" choices={kuruchoAlerts} controls={alerts} />
        {(alerts.older || alerts.hidden?.includes("older")) &&
          <AlertGroup title="Older alerts" choices={{ older: "Alerts with no known type" }} controls={alerts} />}
      </>}
      <div className="type-controls" role="group" aria-label="Unread markers">
        <div className="type-name">Unread markers</div>
        <div className="notice-options">
          {option("workspace_unread", "Workspace replies")}
          {alerts && option("kurucho_unread", "KuruCho replies")}
        </div>
      </div>
      <div className="type-controls" role="group" aria-label="Background notifications">
        <div className="type-name">Background notifications</div>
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
        {enabled && alerts && <div className="notice-options">
          {option("workspace_away", "Workspaces")}
          {option("agent_away", "Agents")}
          {option("kurucho_away", "KuruCho")}
        </div>}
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
export function useReplyNotifications(user: string, enabled: boolean, options: ReplyOptions | undefined, visit: (id?: string) => void) {
  const open = useRef(visit);
  open.current = visit;
  useEffect(() => {
    if (!user || !enabled) return;
    const active = new Set<Notification>();
    const lock = "kk-visible-" + user;
    const suffix = " · ● New reply";
    let release: (() => void) | undefined;
    let disposed = false;
    const clear = () => {
      for (const n of active) n.close();
      active.clear();
      if (document.title.endsWith(suffix)) document.title = document.title.slice(0, -suffix.length);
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
      const source = !m.workspace_id ? "kurucho_away" : m.standing ? "agent_away" : "workspace_away";
      if (options?.[source] === false) return;
      const notify = () => {
        if (disposed || !document.hidden) return;
        if (!document.title.endsWith(suffix)) document.title += suffix;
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
  }, [enabled, user, options]);
}
