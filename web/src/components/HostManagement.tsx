import { useCallback, useEffect, useRef, useState } from "react";
import { api } from "../api";
import { confirmDialog } from "./Dialog";

const phases = {
  pending: "Waiting for approval",
  running: "Running",
  succeeded: "Completed",
  failed: "Failed. Check the administrator terminal.",
  rejected: "Cancelled",
  expired: "Expired",
  unknown: "Result unknown. Check the host before you retry.",
};
type Service = {
  ticket_label?: string | null;
  actions: { key: string; label: string }[];
  status: null | {
    last_heartbeat_seconds: number | null;
    ticket: null | {
      id: string;
      action: string;
      state: keyof typeof phases;
      expires_in: number;
    };
  };
};

// The web app can only submit an action. It has no approval API.
export function HostManagement() {
  const [service, setService] = useState<Service | null>(null);
  const [choice, choose] = useState("");
  const [error, fail] = useState("");
  const [unavailable, offline] = useState(false);
  const [busy, wait] = useState(false);
  const seq = useRef(0);
  const refresh = useCallback(async () => {
    const n = ++seq.current;
    try {
      const value = await api.get<Service>("/monitoring/host");
      if (n === seq.current) {
        setService(value);
        offline(false);
      }
    } catch {
      if (n === seq.current) offline(true);
    }
  }, []);
  useEffect(() => {
    refresh();
    const timer = window.setInterval(refresh, 5000);
    return () => {
      seq.current++;
      window.clearInterval(timer);
    };
  }, [refresh]);

  const status = service?.status;
  const t = status?.ticket;
  const active = t?.state === "pending" || t?.state === "running";
  const selected = service?.actions.find((a) => a.key === choice);
  const request = async () => {
    if (!selected || busy || active || unavailable) return;
    const ok = await confirmDialog({
      title: "Request host maintenance?",
      message:
        selected.label +
        ". A host administrator must review and approve this request in a separate terminal. Updates and restarts can interrupt connections.",
      ok: "Send request",
    });
    if (!ok) return;
    wait(true);
    fail("");
    try {
      await api.post("/monitoring/host", { action: selected.key });
      choose("");
    } catch (e) {
      fail((e as Error).message);
    } finally {
      await refresh();
      wait(false);
    }
  };
  const age = status?.last_heartbeat_seconds;
  return (
    <section className="ag-box host-management" aria-label="Host management">
      <div className="ag-row">
        <strong>Host management</strong>
        <span className="muted small">
          {unavailable
            ? "Status unavailable"
            : !service
              ? "Checking…"
              : status
                ? "Connected"
                : "Offline"}
        </span>
      </div>
      {unavailable ? (
        <p className="small error">
          Cannot check the host service. Check the administrator terminal before
          retrying.
        </p>
      ) : service && !status ? (
        <p className="small muted">
          Basic monitoring still works. To add security counts and maintenance
          requests, open the administrator console. Run{" "}
          <code>./kodokuru.sh</code> from the administrator’s trusted checkout
          and choose setup or start.
        </p>
      ) : (
        status && (
          <>
            <p className="small muted">
              {age == null
                ? "Waiting for the first heartbeat"
                : age >= 90
                  ? "Heartbeat overdue"
                  : "Last heartbeat " + age + "s ago"}{" "}
              · Changes require approval in the administrator terminal.
            </p>
            {t && (
              <div role="status" className="host-ticket">
                <strong>
                  {service.ticket_label ??
                    service.actions.find((a) => a.key === t.action)?.label ??
                    t.action}
                </strong>
                <div>
                  {phases[t.state]}
                  {t.state === "pending"
                    ? " · " + Math.ceil(t.expires_in / 60) + " min left"
                    : ""}
                </div>
                <code>{t.id}</code>
                {t.state === "pending" && (
                  <p className="small">
                    In the root console, run{" "}
                    <code>/usr/local/sbin/kodokuru-host review</code>. Check the
                    action and ID before you approve.
                  </p>
                )}
              </div>
            )}
            {!active && service.actions.length > 0 && (
              <div className="host-request">
                <label>
                  Maintenance action
                  <select
                    value={selected ? choice : ""}
                    onChange={(e) => {
                      choose(e.target.value);
                      fail("");
                    }}
                    disabled={busy}
                  >
                    <option value="">Select an action</option>
                    {service.actions.map((a) => (
                      <option key={a.key} value={a.key}>
                        {a.label}
                      </option>
                    ))}
                  </select>
                </label>
                <button
                  className="btn small"
                  type="button"
                  disabled={!selected || busy}
                  onClick={request}
                >
                  {busy ? "Sending…" : "Request approval"}
                </button>
              </div>
            )}
          </>
        )
      )}
      {error && (
        <p className="small error" role="alert">
          {error}
        </p>
      )}
    </section>
  );
}
