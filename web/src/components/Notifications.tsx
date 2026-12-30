import { useCallback, useEffect, useRef, useState } from "react";
import { api, live } from "../api";
import type { WorkspaceSummary } from "../types";
import { Help } from "./Field";
import { Bell, Close } from "./Icons";

export type Notice = { id: number; at: number; target: string; text: string; read: boolean };
export type Badge = {
  count: number;
  workspaces?: Record<string, number>;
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
          (m.live === "event" && m.event?.type === "approval_resolved")) {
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
  return { badge: admin ? badge : empty, refresh };
}

export function NotificationButton({ name, count, open }: {
  name: string;
  count: number;
  open: () => void;
}) {
  const label = `Notifications for ${name}, ${count} unread`;
  return (
    <button
      type="button"
      className={"notice-button" + (count ? " new" : "")}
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
    const abort = new AbortController();
    api.get<{ alerts: Notice[] }>(path, abort.signal)
      .then(({ alerts }) => setItems(alerts))
      .catch((e) => { if (!abort.signal.aborted) setError(e.message); });
    return () => {
      abort.abort();
      el.close();
    };
  }, [path]);
  const unread = items?.filter(a => !a.read).map(a => a.id) ?? [];
  const markRead = async () => {
    if (busy || !unread.length) return;
    setBusy(true);
    setError("");
    try {
      await api.post(path + "/seen", { ids: unread });
      refresh();
      setItems(items?.map(item => ({ ...item, read: true })));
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
          KuruCho can approve a request for you. The notice stays here until you mark it as read.
          This action affects only the notices in this list.
        </Help>
      </div>
      {!!error && <p className="error" role="alert">{error}</p>}
      {!error && !items && <p className="muted">Loading notifications…</p>}
      {items?.length === 0 && <p className="muted">No notifications yet.</p>}
      {items && items.length > 0 && (
        <ol>
          {[...items].reverse().map(a => (
            <li key={a.id}>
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
