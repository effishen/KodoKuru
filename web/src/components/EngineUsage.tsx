import { useCallback, useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { api } from "../api";
import type { EngineHealth } from "../types";
import { Close } from "./Icons";
import { Help } from "./Field";
import "./EngineUsage.css";

type WindowLimit = {
  remaining: number;
  minutes: number | null;
  reset: number | null;
};
type Bucket = {
  main: boolean;
  label: string;
  blocked: boolean;
  windows: WindowLimit[];
};
type Snapshot = {
  status: string;
  checked_at: number;
  limits: Bucket[];
  credits: {
    balance: string | null;
    unlimited: boolean;
    has_credits: boolean;
  } | null;
  reset_credits: number | null;
};
type Call = {
  agent: string;
  agent_id: string;
  engine: string;
  calls: number;
  input: number | null;
  output: number | null;
  cached?: number | null;
  partial: number;
};
type Guard = {
  action: "pause" | "wait" | "local" | null;
  fallback: string | null;
  review: boolean;
  local: { id: string; model: string; url: string; approval: string }[];
};
type Workspace = { id: string; name: string; rows: Call[]; guard?: Guard };

const fmt = (value: number | null) =>
  value == null ? "–" : value.toLocaleString();
const when = (t: number) =>
  new Date(t * 1000).toLocaleString(undefined, {
    month: "short",
    day: "numeric",
    hour: "numeric",
    minute: "2-digit",
  });
function duration(mins: number | null) {
  if (!mins) return "Allowance";
  if (mins === 10080) return "Weekly";
  if (mins === 1440) return "Daily";
  if (mins === 60) return "1 hour";
  if (mins % 1440 === 0) return mins / 1440 + " days";
  if (mins % 60 === 0) return mins / 60 + " hours";
  return mins + " min";
}

const hint: Record<string, string> = {
  signed_out: "Sign in to Codex with ChatGPT to see your allowance.",
  unconfigured: "Add a Codex engine to see your ChatGPT allowance.",
  missing: "Install Codex to see your ChatGPT allowance.",
  api_key:
    "This engine uses an API key. ChatGPT plan limits apply to a ChatGPT sign-in.",
  unavailable:
    "Could not read your allowance. Check your connection and Codex version, then refresh.",
};

function Account({
  data,
  shared,
  openEngines,
}: {
  data: Snapshot | null;
  shared: boolean;
  openEngines: () => void;
}) {
  if (!data) return <p className="muted">Checking ChatGPT allowance…</p>;
  if (data.status !== "ok")
    return (
      <div className="usage-hint">
        <span>{hint[data.status] ?? hint.unavailable}</span>
        <button className="link small" onClick={openEngines}>
          Settings → Engines
        </button>
      </div>
    );
  const credits = data.credits;
  return (
    <section className="allowances" aria-label="ChatGPT account">
      <div className="usage-heading">
        <h3>{shared ? "Shared ChatGPT allowance" : "ChatGPT allowance"}</h3>
        <span className="muted small">Checked {when(data.checked_at)}</span>
      </div>
      {data.limits.map((limit, i) => (
        <div key={i}>
          {!limit.main && <b>{limit.label || "Additional limit"}</b>}
          {limit.blocked ? (
            <div className="usage-warning" role="status">
              Usage limit reached
            </div>
          ) : limit.main &&
            limit.windows.some(
              (w) =>
                w.remaining < 20 && (!w.reset || w.reset * 1000 > Date.now()),
            ) ? (
            <div className="usage-warning" role="status">
              Less than 20% of your allowance remains.
            </div>
          ) : null}
          <div className="usage-windows">
            {limit.windows.map((w, index) => {
              const expired = w.reset != null && w.reset * 1000 <= Date.now();
              return (
                <div className="usage-window" key={index}>
                  <div className="usage-heading">
                    <span>{duration(w.minutes)}</span>
                    <b className={w.remaining < 20 ? "usage-warning" : ""}>
                      {expired ? "Reset due" : w.remaining + "% left"}
                    </b>
                  </div>
                  {!expired && (
                    <meter
                      min={0}
                      low={20}
                      optimum={100}
                      max={100}
                      value={w.remaining}
                      aria-label={duration(w.minutes) + " remaining"}
                    />
                  )}
                  <span className="small muted">
                    {expired
                      ? "Waiting for a new reading"
                      : w.reset
                        ? "Resets " + when(w.reset)
                        : "No reset time reported"}
                  </span>
                </div>
              );
            })}
          </div>
        </div>
      ))}
      {(credits || data.reset_credits != null) && (
        <div className="usage-heading small">
          {credits && (
            <span>
              Credits available{" "}
              <b>
                {credits.unlimited
                  ? "Unlimited"
                  : (credits.balance ?? (credits.has_credits ? "Yes" : "None"))}
              </b>
            </span>
          )}
          {data.reset_credits != null && (
            <span>
              Available resets <b>{fmt(data.reset_credits)}</b>
            </span>
          )}
        </div>
      )}
      <div className="muted small">
        {shared
          ? "All ChatGPT engines here use the same account allowance."
          : "These limits apply to the signed-in account."}{" "}
        Activity outside KodoKuru can also use this allowance.
      </div>
    </section>
  );
}

function Safeguards({ ws, reload }: { ws: Workspace; reload: () => void }) {
  const guard = ws.guard!;
  const [action, setAction] = useState<string>(guard.action ?? "");
  const [target, setTarget] = useState(guard.fallback ?? "");
  const [status, setStatus] = useState("");
  const [busy, setBusy] = useState(false);
  const local = guard.local.find((e) => e.id === target);
  const save = async () => {
    setBusy(true);
    setStatus("");
    try {
      await api.put("/workspaces/" + ws.id + "/usage", {
        action: action || null,
        fallback: action === "local" ? target : "",
        approval: action === "local" ? local?.approval : "",
      });
      setStatus("Saved");
      reload();
    } catch (e: any) {
      setStatus(e.message);
    } finally {
      setBusy(false);
    }
  };
  const current = guard.review
    ? "Review local engine"
    : guard.action === "local"
      ? guard.fallback
      : guard.action === "wait"
        ? "Wait for reset"
        : guard.action === "pause"
          ? "Pause"
          : "Off";
  return (
    <details className="usage-guard">
      <summary>
        ChatGPT safeguards{" "}
        <span className={guard.review ? "usage-warning" : "muted"}>
          {current}
        </span>
      </summary>
      <p className="small">
        For new ChatGPT runs in <b>{ws.name}</b>, including helpers. The sidebar
        warns you below 20%. At less than 5% remaining, or when a limit is
        reached, choose what to do.
      </p>
      <label>
        When allowance runs low
        <select
          value={action}
          onChange={(e) => {
            setAction(e.target.value);
            setStatus("");
          }}
        >
          <option value="">Keep the usual engine behaviour</option>
          <option value="pause">Pause until I send a message</option>
          <option value="wait">Wait and resume after reset</option>
          <option value="local">Use a local engine for this run</option>
        </select>
      </label>
      {action === "local" && (
        <>
          <label>
            Local engine
            <select
              value={local?.id ?? ""}
              onChange={(e) => {
                setTarget(e.target.value);
                setStatus("");
              }}
            >
              <option value="">Choose an engine</option>
              {guard.local.map((e) => (
                <option key={e.id} value={e.id}>
                  {e.id} · {e.model || "default model"}
                </option>
              ))}
            </select>
          </label>
          <p className="small">
            {local ? (
              <>
                This sends the conversation and tool results to{" "}
                <b>{local.url}</b>. Save only if you trust this server.
              </>
            ) : (
              "Choose an allowed local chat engine with a loopback or private IP address."
            )}
          </p>
        </>
      )}
      {action === "wait" && (
        <p className="small">
          KodoKuru checks again at reset. The workspace wait limit still
          applies. If Codex gives no reset time or cannot confirm the reset, the
          run pauses.
        </p>
      )}
      {action && (
        <p className="muted small">
          If KodoKuru can’t verify the allowance, the run pauses.
        </p>
      )}
      <div className="usage-heading">
        <button
          className="btn primary small"
          disabled={busy || (action === "local" && !local)}
          onClick={save}
        >
          Save safeguards
        </button>
        <span className="small" role="status">
          {status}
        </span>
      </div>
    </details>
  );
}

function sum(rows: Call[], key: "input" | "output") {
  if (!rows.length) return 0;
  if (!rows.some((r) => r[key] != null)) return null;
  return rows.reduce((n, r) => n + (r[key] ?? 0), 0);
}

function WorkspaceUsage({
  workspace,
  engine,
  safeguards,
  refresh,
}: {
  workspace: string | null;
  engine: string;
  safeguards: boolean;
  refresh: number;
}) {
  const [period, setPeriod] = useState("week");
  const [selection, setSelection] = useState(workspace ?? "");
  const [items, setItems] = useState<Workspace[]>([]);
  const [status, setStatus] = useState("Loading usage…");
  const [revision, revise] = useState(0);
  useEffect(() => {
    let active = true;
    setStatus("Loading usage…");
    api
      .get<{ workspaces: Workspace[] }>("/usage/workspaces?period=" + period)
      .then(
        (r) => {
          if (active) {
            setItems(r.workspaces);
            setStatus("");
          }
        },
        () => {
          if (active) {
            setItems([]);
            setStatus("Could not read workspace usage. Refresh to try again.");
          }
        },
      );
    return () => {
      active = false;
    };
  }, [period, refresh, revision]);
  const selected = items.find((w) => w.id === selection);
  // Scope every total, incomplete-count warning and table row together.
  const workspaces = selected ? [selected] : items;
  const view = engine
    ? workspaces.map((w) => ({ ...w, rows: w.rows.filter((r) => r.engine === engine) }))
    : workspaces;
  const rows = view.flatMap((w) => w.rows);
  const partial = rows.reduce((n, r) => n + r.partial, 0);
  const cached = rows.every((r) => r.cached != null)
    ? rows.reduce((n, r) => n + (r.cached ?? 0), 0)
    : null;
  const calls = rows.reduce((n, r) => n + r.calls, 0);
  return (
    <section className="usage-workspaces">
      <div className="usage-heading">
        <h3>Workspace usage</h3>
        <select
          aria-label="Time range"
          value={period}
          onChange={(e) => setPeriod(e.target.value)}
        >
          <option value="day">Last 24 hours</option>
          <option value="week">Last 7 days</option>
          <option value="all">All time</option>
        </select>
      </div>
      <select
        aria-label="Usage workspace"
        value={selected?.id ?? ""}
        onChange={(e) => setSelection(e.target.value)}
      >
        <option value="">All workspaces</option>
        {items.map((w) => (
          <option key={w.id} value={w.id}>
            {w.name}
          </option>
        ))}
      </select>
      {status && (
        <span className="small muted" role="status">
          {status}
        </span>
      )}
      {!status && !rows.length && (
        <p className="muted">
          {engine ? "No calls for this engine in this period." : "No model calls in this period."}
        </p>
      )}
      {!status && rows.length > 0 && (
        <>
          <div className="usage-summary">
            <div>
              Calls<b>{fmt(calls)}</b>
            </div>
            <div>
              Input tokens<b>{fmt(sum(rows, "input"))}</b>
              {cached != null && <span className="small muted">Includes {fmt(cached)} cached</span>}
            </div>
            <div>
              Output tokens<b>{fmt(sum(rows, "output"))}</b>
            </div>
          </div>
          <div className="usage-table">
            <table>
              <thead>
                <tr>
                  <th>{selected ? "Agent" : "Workspace"}</th>
                  {!engine && <th>Engine</th>}
                  <th>Calls</th>
                  <th>Input</th>
                  <th>Output</th>
                </tr>
              </thead>
              <tbody>
                {view.map((w) =>
                  w.rows.map((r) => (
                    <tr key={JSON.stringify([w.id, r.agent_id, r.engine])}>
                      <td>
                        {selected ? (
                          r.agent
                        ) : (
                          <>
                            <button
                              className="link"
                              onClick={() => setSelection(w.id)}
                            >
                              {w.name}
                            </button>
                            <div className="muted">{r.agent}</div>
                          </>
                        )}
                      </td>
                      {!engine && <td>{r.engine}</td>}
                      <td>{fmt(r.calls)}</td>
                      <td>{fmt(r.input)}</td>
                      <td>{fmt(r.output)}</td>
                    </tr>
                  )),
                )}
              </tbody>
            </table>
          </div>
          {partial > 0 && (
            <div className="small usage-warning">
              Incomplete totals. {fmt(partial)} of {fmt(calls)} calls lack reliable
              counts. Totals exclude session reports. A dash means unknown.
            </div>
          )}
          <div className="muted small">
            Includes calls before a rewind. Token counts cover KodoKuru activity
            only.
          </div>
        </>
      )}
      {safeguards && selected?.guard && (
        <Safeguards
          key={selected.id}
          ws={selected}
          reload={() => revise((n) => n + 1)}
        />
      )}
      {safeguards && !selected && items.some((w) => w.guard) && (
        <span className="small muted">
          Select a workspace to manage ChatGPT safeguards.
        </span>
      )}
    </section>
  );
}

function activity({ busy, capacity }: EngineHealth, compact = false) {
  if (!capacity || busy > capacity) {
    const limit = !compact && capacity ? ` · current limit ${capacity}` : "";
    return `${busy} active${limit}`;
  }
  const count = `${busy}/${capacity}`;
  return compact ? count : `${count} ${capacity === 1 ? "slot" : "slots"} busy`;
}

export function EngineUsage({
  admin,
  workspace,
  health,
}: {
  admin: boolean;
  workspace: string | null;
  health: EngineHealth[];
}) {
  // null closes the dialog. An empty ID shows all recorded engines.
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const open = selectedId !== null;
  const engine = selectedId ?? "";
  const selected = health.find((h) => h.id === engine);
  const chatGPT = health.filter((h) => h.allowance === "chatgpt");
  const canCheck = admin && chatGPT.length > 0;
  const showAccount = canCheck && (!engine || selected?.allowance === "chatgpt");
  const shared = chatGPT.length > 1;
  const dialog = useRef<HTMLDialogElement>(null);
  const [data, setData] = useState<Snapshot | null>(null);
  const [busy, setBusy] = useState(false);
  const [refresh, setRefresh] = useState(0);
  const [time, setTime] = useState(() => Date.now() / 1000);
  const serial = useRef(0);
  const signed = JSON.stringify(
    chatGPT.map((h) => [h.id, h.claude?.method, h.claude?.signed_in]),
  );
  const load = useCallback(
    async (manual = false) => {
      if (!canCheck || document.hidden) return;
      const id = ++serial.current;
      setBusy(true);
      try {
        const result = await api.get<Snapshot>(
          "/usage/chatgpt?refresh=" + manual,
        );
        if (serial.current === id) setData(result);
      } catch {
        if (serial.current === id)
          setData({
            status: "unavailable",
            limits: [],
            checked_at: 0,
            credits: null,
            reset_credits: null,
          });
      } finally {
        if (serial.current === id) {
          setBusy(false);
          setTime(Date.now() / 1000);
        }
      }
    },
    [canCheck],
  );
  useEffect(() => {
    setData(null);
    setBusy(false);
    if (!canCheck) return;
    const check = () => void load();
    check();
    const interval = window.setInterval(check, 60000);
    document.addEventListener("visibilitychange", check);
    return () => {
      ++serial.current;
      clearInterval(interval);
      document.removeEventListener("visibilitychange", check);
    };
  }, [load, signed, canCheck]);
  useEffect(() => {
    if (!open) return;
    const el = dialog.current!;
    el.showModal();
    return () => el.close();
  }, [open]);
  useEffect(() => {
    if (open && showAccount) void load();
  }, [open, showAccount, load]);
  useEffect(() => {
    const next = data?.limits
      .flatMap((b) => b.windows)
      .map((w) => w.reset)
      .filter((t): t is number => t != null && t > time)
      .sort((a, b) => a - b)[0];
    if (!next || next - time > 60) return;
    const t = window.setTimeout(
      () => {
        setTime(Date.now() / 1000);
        void load(true);
      },
      Math.max(1000, (next - time + 1) * 1000),
    );
    return () => clearTimeout(t);
  }, [data, time, load]);
  const main = canCheck && data?.status === "ok" ? data.limits.find((b) => b.main) : null;
  const left = main?.windows.length
    ? Math.min(...main.windows.map((w) => w.remaining))
    : null;
  const due = main?.windows.some((w) => w.reset != null && w.reset <= time);
  const low = !due && (main?.blocked || (left != null && left < 20));
  const label = due
    ? "Reset due"
    : main?.blocked
      ? "Limit reached"
      : left != null
        ? left + "% left"
        : null;
  return (
    <>
      <div className="side-label usage-label" id="usage-label">ENGINES</div>
      <div className="engines-mini" role="group" aria-labelledby="usage-label">
        {health.map((h) => {
          const remaining = h.allowance === "chatgpt" && h.status === "online"
            ? label
            : null;
          const warning = !!remaining && low;
          const busy = h.busy > 0;
          const description = [
            h.id,
            h.status,
            busy && activity(h),
            remaining && `${shared ? "Shared " : ""}ChatGPT allowance, ${remaining}`,
            warning && "Low allowance",
          ].filter(Boolean).join(" · ");
          return (
            <button
              key={h.id}
              type="button"
              className={"engine-chip" + (warning ? " low" : "") + (busy ? " busy" : "")}
              aria-haspopup="dialog"
              aria-label={"View usage for " + description}
              title={description + (h.detail ? " · " + h.detail : "")}
              onClick={() => setSelectedId(h.id)}
            >
              <span aria-hidden="true" className={`dot-s ${h.status}`} />
              <span className="engine-chip-name">{h.id}</span>
              {busy && <span className="muted">{activity(h, true)}</span>}
              {remaining && <b>{remaining}</b>}
            </button>
          );
        })}
        {!health.length && (
          <>
            <span className="muted small">No engines configured</span>
            <button type="button" className="engine-chip" aria-haspopup="dialog" onClick={() => setSelectedId("")}>
              Past usage
            </button>
          </>
        )}
      </div>
      {open &&
        createPortal(
          <dialog
            className="modal usage-dialog"
            ref={dialog}
            aria-labelledby="usage-title"
            onCancel={() => setSelectedId(null)}
            onClick={(e) => {
              if (e.target === e.currentTarget) setSelectedId(null);
            }}
          >
            <div>
              <div className="modal-head">
                <h2 id="usage-title">Engine usage</h2>
                <button
                  className="btn ghost small"
                  disabled={showAccount && busy}
                  onClick={() => {
                    if (showAccount) void load(true);
                    setRefresh((n) => n + 1);
                  }}
                >
                  {showAccount && busy ? "Checking…" : "Refresh"}
                </button>
                <button
                  className="icon-btn"
                  aria-label="Close usage"
                  onClick={() => setSelectedId(null)}
                >
                  <Close />
                </button>
              </div>
              <label className="usage-engine">
                Engine
                <select
                  value={engine}
                  onChange={(e) => setSelectedId(e.target.value)}
                >
                  <option value="">All engines</option>
                  {health.map((h) => (
                    <option key={h.id} value={h.id}>{h.id}</option>
                  ))}
                  {engine && !selected && <option value={engine}>{engine} (unavailable)</option>}
                </select>
              </label>
              {selected && (
                <div className="usage-health small muted">
                  <span aria-hidden="true" className={`dot-s ${selected.status}`} />
                  {selected.status} · {activity(selected)}
                  <Help label="engine activity">
                    {selected.capacity
                      ? "The limit applies to simultaneous requests. Queued requests do not count. Existing requests can finish after you lower the limit."
                      : "This counts active runs across workspaces. This engine has no shared slot limit in KodoKuru."}
                  </Help>
                  {selected.detail && <span>{selected.detail}</span>}
                </div>
              )}
              {showAccount && (
                <Account
                  data={data}
                  shared={shared}
                  openEngines={() => {
                    setSelectedId(null);
                    window.dispatchEvent(
                      new CustomEvent("kk-open-settings", {
                        detail: { tab: "engines" },
                      }),
                    );
                  }}
                />
              )}
              <WorkspaceUsage
                workspace={workspace}
                engine={engine}
                safeguards={admin && (showAccount || !engine)}
                refresh={refresh}
              />
            </div>
          </dialog>,
          document.body,
        )}
    </>
  );
}
