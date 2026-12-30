import { useCallback, useEffect, useRef, useState } from "react";
import { api, live } from "../api";
import type { WorkspaceSummary } from "../types";
import { Help } from "./Field";
import { Bell, Close } from "./Icons";

export const workspaceAlerts = {
  approval_request: "Approval requests",
  approval_handled: "KuruCho approval decisions",
  needs_input: "Requests for information",
  error: "Errors and service outages",
  interrupted: "Interrupted work",
  check_problem: "Failed or incomplete checks",
  paused_or_stopped: "Paused or stopped work",
  inactivity: "Inactivity",
  agent_reply: "Completed agent replies",
};
export const kuruchoAlerts = {
  watch: "Approval watch changes",
  task_sent: "Tasks sent",
  task_blocked: "Blocked tasks",
};
export type AlertKind = keyof typeof workspaceAlerts | keyof typeof kuruchoAlerts | "older";
export type Notice = {
  id: number;
  kind: AlertKind;
  at: number;
  target: string;
  text: string;
  read: boolean;
};
export type Badge = {
  count: number;
  workspaces?: Record<string, number>;
  completed?: Record<string, number>;
  attention?: string[];
  hidden_alerts?: AlertKind[];
  has_older_alerts?: boolean;
  unread_reply?: number | null;
  queued?: boolean;
  waiting?: boolean;
  generation?: number;
};

const empty: Badge = { count: 0 };

// Use one poll for all sidebar counts. An old poll must not undo a read.
export function useNotifications(admin: boolean) {
  const [badge, setBadge] = useState<Badge>(empty);
  const version = useRef(0);
  const [pendingHidden, setPendingHidden] = useState<AlertKind[]>();
  const saving = pendingHidden !== undefined;
  const [error, setError] = useState("");
  const refresh = useCallback(() => {
    if (!admin || document.hidden) return;
    const n = ++version.current;
    api.get<Badge>("/kurucho/badge")
      .then((b) => {
        if (version.current === n) setBadge(b);
      })
      .catch(() => {}); // Keep the last counts during a reconnect.
  }, [admin]);
  useEffect(() => {
    if (!admin) {
      setBadge(empty);
      return;
    }
    refresh();
    const timer = window.setInterval(refresh, badge.waiting ? 2500 : 10000);
    let update: number | undefined;
    const off = live.subscribe(m => {
      if (m.live === "resync" || (m.live === "reply" && !m.workspace_id) ||
          (m.live === "event" && (m.event?.type === "approval_requested" || m.event?.type === "approval_resolved"))) {
        window.clearTimeout(update);
        update = window.setTimeout(refresh, 150);
      }
    });
    document.addEventListener("visibilitychange", refresh);
    window.addEventListener("focus", refresh);
    return () => {
      version.current++;
      off();
      window.clearTimeout(update);
      clearInterval(timer);
      document.removeEventListener("visibilitychange", refresh);
      window.removeEventListener("focus", refresh);
    };
  }, [refresh, admin, badge.waiting]);
  const change = async (kinds: AlertKind[], visible: boolean) => {
    if (!admin || saving || !badge.hidden_alerts) return;
    const hidden = new Set(badge.hidden_alerts);
    for (const kind of kinds) {
      if (visible) hidden.delete(kind);
      else hidden.add(kind);
    }
    setPendingHidden([...hidden]);
    setError("");
    version.current++;
    try {
      const updated = await api.put<Badge>("/kurucho/notifications", { kinds, visible });
      version.current++;
      setBadge(updated);
    } catch (e) {
      setError((e as Error).message);
      refresh();
    } finally {
      setPendingHidden(undefined);
    }
  };
  const controls = admin ? {
    hidden: pendingHidden ?? badge.hidden_alerts, older: badge.has_older_alerts, saving, error, change, refresh,
  } : undefined;
  return { badge: admin ? badge : empty, refresh, controls };
}

export type AlertControls = NonNullable<ReturnType<typeof useNotifications>["controls"]>;

// Only acknowledge the completion notices in this chat's current snapshot.
// The server checks the source, type and visibility again before it saves.
export function useReadCompletions(scope: string | null, through: number | undefined, refresh: () => void) {
  useEffect(() => {
    if (scope == null || !through) return;
    const path = scope ? `/workspaces/${scope}/alerts/seen` : "/kurucho/seen";
    let timer: number | undefined;
    let stopped = false;
    let pending = false;
    const active = () => !stopped && !document.hidden && document.hasFocus();
    const check = () => {
      window.clearTimeout(timer);
      if (!active() || pending) return;
      timer = window.setTimeout(() => {
        if (!active()) return;
        pending = true;
        api.post(path, { completed_through: through }).then(refresh).catch(() => {
          pending = false;
          if (active()) timer = window.setTimeout(check, 5000);
        });
      }, 200);
    };
    check();
    document.addEventListener("visibilitychange", check);
    window.addEventListener("focus", check);
    window.addEventListener("blur", check);
    return () => {
      stopped = true;
      window.clearTimeout(timer);
      document.removeEventListener("visibilitychange", check);
      window.removeEventListener("focus", check);
      window.removeEventListener("blur", check);
    };
  }, [scope, through, refresh]);
}

export function needsAttention(a: Notice) {
  return !a.read && !["agent_reply", "approval_handled", "watch", "task_sent", "older"].includes(a.kind);
}

export function NotificationButton({ name, count, attention, open }: {
  attention?: boolean;
  name: string;
  count: number;
  open: () => void;
}) {
  const label = `Notifications for ${name}, ${count} unread${attention ? ", needs attention" : ""}`;
  return (
    <button
      type="button"
      className={"notice-button" + (count ? " new" : "") + (attention ? " attention" : "")}
      aria-label={label}
      title={label}
      onClick={open}
    >
      <Bell size={15} />
      {count > 0 && <span>{count > 99 ? "99+" : count}</span>}
    </button>
  );
}

export function WorkspaceNotifications({ workspace, close, visit, refresh }: {
  workspace: WorkspaceSummary;
  close: () => void;
  visit: () => void;
  refresh: () => void;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const path = `/workspaces/${workspace.id}/alerts`;
  const [items, setItems] = useState<Notice[]>();
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    const el = dialog.current!;
    el.showModal();
    let abort: AbortController;
    const reload = () => {
      abort?.abort();
      abort = new AbortController();
      const { signal } = abort;
      api.get<{ alerts: Notice[] }>(path, signal)
        .then(({ alerts }) => {
          if (!signal.aborted) {
            setItems(alerts);
            setError("");
          }
        })
        .catch((e) => { if (!signal.aborted) setError(e.message); });
    };
    reload();
    const off = live.subscribe(m => {
      if (m.live === "resync" || (m.live === "event" && m.workspace_id === workspace.id &&
          (m.event?.type === "approval_requested" || m.event?.type === "approval_resolved"))) reload();
    });
    return () => {
      off();
      abort.abort();
      el.close();
    };
  }, [path, workspace.id]);
  const unread = items?.filter(a => !a.read).map(a => a.id) ?? [];
  const markRead = async () => {
    if (busy || !unread.length) return;
    setBusy(true);
    setError("");
    try {
      await api.post(path + "/seen", { ids: unread });
      refresh();
      setItems(current => current?.map(item => unread.includes(item.id) ? { ...item, read: true } : item));
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setBusy(false);
    }
  };
  return (
    <dialog ref={dialog} className="modal ws-notices" aria-labelledby="notice-heading"
      onCancel={close}>
      <div className="modal-head">
        <h2 id="notice-heading">Notifications · <bdi>{workspace.name}</bdi></h2>
        <button className="icon-btn" aria-label="Close notifications" onClick={close}><Close /></button>
      </div>
      <div className="notice-tools">
        <button className="link" onClick={visit}>{workspace.standing ? "Open agent" : "Open workspace"}</button>
        {unread.length > 0 && (
          <button className="link" onClick={markRead} disabled={busy}>Mark all read ({unread.length})</button>
        )}
        <Help label="workspace notifications">
          Open the chat to mark completed work and KuruCho decisions as read.
          Each approval notice clears when its request ends. Mark all read leaves the requests unchanged.
        </Help>
      </div>
      {!!error && <p className="error" role="alert">{error}</p>}
      {!error && !items && <p className="muted">Loading notifications…</p>}
      {items?.length === 0 && <p className="muted">No notifications yet.</p>}
      {items && items.length > 0 && (
        <ol>
          {[...items].reverse().map(a => (
            <li key={a.id} className={needsAttention(a) ? "attention" : undefined}>
              <div className="small muted">
                {new Date(a.at * 1000).toLocaleString()}
                {!a.read && <b> · New</b>}
              </div>
              {a.text}
            </li>
          ))}
        </ol>
      )}
    </dialog>
  );
}
