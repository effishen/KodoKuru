import { useCallback, useEffect, useRef, useState } from "react";
import { HostManagement } from "./HostManagement";
import { api } from "../api";
import type { WorkspaceSettings, WorkspaceSummary } from "../types";
import { Field } from "./Field";
import { engineList, type EnginesInfo } from "./Engines";
import { Activity, Brain, Close, Gear } from "./Icons";
import { confirmDialog } from "./Dialog";

const presets = {
  monitoring: [
    "System Monitoring",
    "Check assigned machines. Explain changes, flag missing data and recommend safe next steps.",
  ],
  general: [
    "General",
    "Review my ongoing task and tell me what needs attention.",
  ],
  research: [
    "Research",
    "Review the sources I supply. Summarise changes and cite the evidence.",
  ],
  automation: [
    "Automation",
    "Follow the procedure I supply. Check each result and report failures.",
  ],
  integration: [
    "Integration",
    "Use the configured tools for my service. Check the result and report any errors.",
  ],
};
type Duty = keyof typeof presets;
type Plan = {
  duty: Duty;
  instructions: string;
  minutes: number;
  paused: boolean;
  notify: boolean;
  investigate: boolean;
  targets: string[];
  refresh: string[];
};
export type Standing = { plan: Plan; approved_on: string; next_run: number };
type Device = { id: string; name: string; enabled: boolean; local: boolean };
type Capacity = [number, number] | null;
type Report = {
  discovery: "complete" | "partial" | "legacy" | "waiting";
  services: Service[];
  machine: Device;
  last: number | null;
  warnings: string[];
  alert_since: number;
  state: "disabled" | "online" | "stale" | "waiting" | "warning";
  baseline: number | null;
  pending: boolean;
  reading: null | {
    cpu: number | null;
    memory_mib: Capacity;
    disk_mib: Capacity;
    net_bytes: Capacity;
    updates: number | null;
    reboot: boolean;
    failed_units: number | null;
    failed_logins: number | null;
    failed_sudo?: number | null;
    tcp_listeners: number | null;
    uptime: number | null;
  };
  history: {
    at: number;
    cpu?: number | null;
    warnings?: string[];
    action?: string;
  }[];
};
type Snapshot = {
  switches: { host: boolean; remote: boolean };
  ready: string[];
  machines: Device[];
  states: Report[];
  now: number;
};
const time = (n: number) => new Date(n * 1000).toLocaleString();
const age = (n: number) =>
  n < 60
    ? Math.max(0, n) + "s"
    : n < 3600
      ? Math.floor(n / 60) + "m"
      : Math.floor(n / 3600) + "h";
const toggle = (ids: string[], id: string) =>
  ids.includes(id) ? ids.filter((i) => i !== id) : [...ids, id];
const titles = {
  online: "Reporting",
  disabled: "Disabled",
  waiting: "Waiting for first report",
  stale: "Report overdue",
  warning: "Review",
};

export function useMonitoring(admin: boolean, interval = 15000) {
  const [data, set] = useState<Snapshot | null>(null);
  const [error, fail] = useState("");
  const seq = useRef(0);
  const reload = useCallback(async () => {
    if (!admin) return;
    const token = ++seq.current;
    try {
      const value = await api.get<Snapshot>("/monitoring");
      if (token === seq.current) {
        set(value);
        fail("");
      }
    } catch (e) {
      if (token === seq.current) fail((e as Error).message);
    }
  }, [admin]);
  useEffect(() => {
    if (!admin) return;
    reload();
    const tid = window.setInterval(reload, interval);
    const onChange = () => reload();
    window.addEventListener("kk-monitor", onChange);
    return () => {
      seq.current++;
      window.clearInterval(tid);
      window.removeEventListener("kk-monitor", onChange);
    };
  }, [admin, reload, interval]);
  return { data, error, reload };
}
export type MonitorFeed = ReturnType<typeof useMonitoring>;
function assigned(w: WorkspaceSummary, s: Snapshot | null) {
  return (
    s?.states.filter((r) => w.standing?.plan.targets.includes(r.machine.id)) ??
    []
  );
}

export function AgentList({
  items,
  feed,
  active,
  choose,
  edit,
}: {
  items: WorkspaceSummary[];
  feed: MonitorFeed;
  active: string | null;
  choose: (w: WorkspaceSummary) => void;
  edit: (w: WorkspaceSummary) => void;
}) {
  return (
    <>
      {items.map((w) => {
        const plan = w.standing!.plan,
          monitor = plan.duty === "monitoring";
        const states = assigned(w, feed.data),
          n = states.filter(
            (r) => r.state === "online" || r.state === "warning",
          ).length;
        const alerts = states.reduce((s, r) => s + r.warnings.length, 0);
        const ready = feed.data?.ready.includes(w.id);
        const status = plan.paused
          ? "Paused"
          : feed.error
            ? "Status unavailable"
            : !feed.data
              ? "Checking…"
              : !ready
                ? "Review on this host"
                : w.approvals
                  ? "Approval needed"
                  : w.running
                    ? "Working"
                    : w.status?.state === "error"
                      ? "Run failed"
                      : monitor
                        ? states.length
                          ? n + "/" + states.length + " reporting"
                          : "No machines"
                        : plan.minutes
                          ? "Next run · " +
                            new Date(
                              w.standing!.next_run * 1000,
                            ).toLocaleTimeString([], {
                              hour: "2-digit",
                              minute: "2-digit",
                            })
                          : "On demand";
        return (
          <div
            key={w.id}
            className={"ag-item " + (w.id === active ? "selected" : "")}
          >
            <button
              className="ag-open"
              onClick={() => choose(w)}
              title={presets[plan.duty][0]}
            >
              {monitor ? <Activity size={17} /> : <Brain size={17} />}
              <span className="ag-clip">
                <b>{w.name}</b>
                <small>{status}</small>
              </span>
              {!!alerts && plan.notify && ready && !feed.error && (
                <span className="badge warn" title={alerts + " active alerts"}>
                  {alerts}
                </span>
              )}
            </button>
            <button
              className="icon-btn small"
              aria-label={"Edit " + w.name}
              title="Agent settings"
              onClick={() => edit(w)}
            >
              <Gear size={14} />
            </button>
          </div>
        );
      })}
    </>
  );
}

type Service = {
  key: string;
  name: string;
  known: boolean;
  watched: boolean;
  update: boolean;
  alert: string | null;
  state:
    | "active"
    | "disabled"
    | "inactive"
    | "stopped"
    | "failed"
    | "missing"
    | "unknown";
};

function ServiceState({ item }: { item: Service }) {
  const tone = item.alert ? "warning" : item.state === "active" ? "online" : "";
  return (
    <span className="ag-service-state">
      {item.update && <span className="ag-update">Update available</span>}
      <span className={"ag-tag " + tone}>
        {item.state[0].toUpperCase() + item.state.slice(1)}
      </span>
    </span>
  );
}

function ServiceList({
  report,
  busy,
  change,
}: {
  report: Report;
  busy: boolean;
  change: (key: string, enabled: boolean) => void;
}) {
  const [filter, search] = useState("");
  const { services, discovery, machine } = report;
  const count = services.filter((v) => v.watched).length;
  const display = services.filter((v) => v.known || v.watched);
  const other = services.filter((v) => !v.known && !v.watched);
  const matches = other.filter((v) =>
    v.name.toLowerCase().includes(filter.trim().toLowerCase()),
  );
  const row = (s: Service) => (
    <label key={s.key} className="ag-service-item">
      <input
        type="checkbox"
        checked={s.watched}
        disabled={busy}
        aria-label={"Monitor " + s.name + " on " + machine.name}
        onChange={() => change(s.key, !s.watched)}
      />
      <span>{s.name}</span>
      <ServiceState item={s} />
    </label>
  );
  return (
    <section aria-label={"Services on " + machine.name} className="ag-services">
      <div className="ag-row">
        <strong>{machine.local ? "Services on this host" : "Services"}</strong>
        {report.last != null && (
          <span className="small muted">{count} monitored</span>
        )}
      </div>
      {discovery === "waiting" ? (
        <p className="muted small">Waiting for the first service scan…</p>
      ) : (
        <>
          <p className="muted small">
            Select services for alerts and agent reports. These choices apply to
            this machine only.
          </p>
          {report.state === "stale" && (
            <p className="ag-alarm">Report overdue. Showing the last scan.</p>
          )}
          {discovery === "legacy" && (
            <p className="muted small">
              This report contains basic service checks. Update the sender for
              full discovery.
            </p>
          )}
          {discovery === "partial" && (
            <p className="muted small">
              The inventory is incomplete. Unconfirmed services stay unknown.
            </p>
          )}
          {display.map(row)}
          {other.length > 0 && (
            <details className="ag-other-services">
              <summary>Other system services ({other.length})</summary>
              <input
                type="search"
                aria-label={"Find services on " + machine.name}
                placeholder="Find a service"
                value={filter}
                onChange={(e) => search(e.target.value)}
              />
              <div>
                {matches.map(row)}
                {!matches.length && (
                  <p className="muted small">No matching services</p>
                )}
              </div>
            </details>
          )}
          {services.length === 0 && discovery === "complete" && (
            <p className="muted small">No services found.</p>
          )}
        </>
      )}
    </section>
  );
}

export function MonitoringSettings() {
  const { data, reload, error } = useMonitoring(true, 5000);
  const [err, fail] = useState(""),
    [busy, wait] = useState(false);
  const [name, label] = useState(""),
    [fp, fingerprint] = useState("");
  async function action(f: () => Promise<unknown>) {
    wait(true);
    fail("");
    try {
      await f();
      await reload();
      window.dispatchEvent(new Event("kk-monitor"));
    } catch (e) {
      fail((e as Error).message);
    } finally {
      wait(false);
    }
  }
  const choices = (s: Report) => (
    <ServiceList
      key={s.machine.id}
      report={s}
      busy={busy}
      change={(service, watch) =>
        action(() =>
          api.put("/monitoring/services", {
            machine: s.machine.id,
            service,
            watch,
          }),
        )
      }
    />
  );
  function enrol(name: string, fingerprint: string, enabled: boolean) {
    return api.post("/monitoring/enrol", { name, fingerprint, enabled });
  }
  return (
    <div className="ag-settings">
      <h3>Monitoring</h3>
      <p className="muted small">
        These controls apply to this installation. Choose which machines each
        agent can see in Agent settings. Enabling checks does not start an AI
        conversation.
      </p>
      {(err || error) && (
        <p role="alert" className="error">
          {err || error}
        </p>
      )}
      {data && (
        <>
          {(["host", "remote"] as const).map((k) => (
            <label key={k} className="check">
              <input
                type="checkbox"
                checked={data.switches[k]}
                disabled={busy}
                onChange={() =>
                  action(() =>
                    api.put("/monitoring", {
                      ...data.switches,
                      [k]: !data.switches[k],
                    }),
                  )
                }
              />
              {k === "host"
                ? "Allow monitoring of this host"
                : "Allow remote monitoring"}
            </label>
          ))}
          {data.switches.host && (
            <p className="note small">
              Linux checks run about once a minute. They read system status and
              compare configuration fingerprints. They do not change the host.
            </p>
          )}
          {data.states
            .filter((s) => s.machine.local && s.machine.enabled)
            .map((s) => (
              <div key={s.machine.id} className="ag-box">
                {choices(s)}
              </div>
            ))}
          {data.switches.host && <HostManagement />}
          {data.switches.remote && (
            <>
              <h3>Remote machines</h3>
              <p className="muted small">
                Start the private receiver and sender with the monitor command.
                Register the sender’s certificate fingerprint here. No SSH
                credentials are needed.
              </p>
              {data.machines
                .filter((m) => !m.local)
                .map((m) => (
                  <div className="ag-box" key={m.id}>
                    <div className="ag-row">
                      <div className="ag-clip">
                        <b>{m.name}</b>
                        <small title={m.id}>
                          {m.id.slice(0, 16)}… ·{" "}
                          {m.enabled ? "Allowed" : "Disabled"}
                        </small>
                      </div>
                      <button
                        disabled={busy}
                        className="btn small"
                        onClick={() =>
                          action(() => enrol(m.name, m.id, !m.enabled))
                        }
                      >
                        {m.enabled ? "Disable" : "Allow"}
                      </button>
                    </div>
                    {m.enabled &&
                      data.states
                        .filter((s) => s.machine.id === m.id)
                        .map(choices)}
                  </div>
                ))}
              <form
                className="form"
                onSubmit={(e) => {
                  e.preventDefault();
                  action(async () => {
                    await enrol(name, fp, true);
                    label("");
                    fingerprint("");
                  });
                }}
              >
                <label>
                  Machine name
                  <input
                    required
                    value={name}
                    placeholder="FNC Web"
                    onChange={(e) => label(e.target.value)}
                  />
                </label>
                <label>
                  SHA-256 certificate fingerprint
                  <input
                    required
                    value={fp}
                    autoComplete="off"
                    onChange={(e) => fingerprint(e.target.value)}
                  />
                </label>
                <button className="btn" disabled={busy}>
                  Add machine
                </button>
              </form>
            </>
          )}
          <p className="small muted">
            History stays in the KodoKuru data home. Disabling checks preserves
            the previous readings.
          </p>
        </>
      )}
    </div>
  );
}

type Publishing = WorkspaceSettings["skill_publishing"];

export function SkillPublishingField({
  value,
  onChange,
}: {
  value: Publishing;
  onChange: (value: Publishing) => void;
}) {
  return (
    <div className="publishing-field">
      <Field
        label="Publish skills to the shared library"
        hint="Anyone with an account can use shared skills. Replacements and skills that add tools always need admin approval."
      >
        <select
          aria-label="Publish skills to the shared library"
          value={value}
          onChange={(e) => onChange(e.target.value as Publishing)}
        >
          <option value="disabled">Disabled</option>
          <option value="ask">Ask me</option>
          <option value="auto">Automatic</option>
        </select>
      </Field>
      <p className={value === "auto" ? "note small" : "small muted"}>
        {value === "disabled"
          ? "The agent can save skills here only. It can still use shared skills."
          : value === "auto"
            ? "Only for trusted work. Everyone can use new skills without review. Replacements and skills that add tools still need approval. Check for private data."
            : "Review each skill before everyone can use it. Saving a local copy is a separate step."}
      </p>
    </div>
  );
}

export function AgentEditor({
  item,
  feed,
  close,
  saved,
  remove,
}: {
  item?: WorkspaceSummary;
  feed: MonitorFeed;
  close: () => void;
  saved: (id: string) => void;
  remove: () => void;
}) {
  const [name, setName] = useState(item?.name ?? "");
  const [plan, set] = useState<Plan>(
    () =>
      item?.standing?.plan ?? {
        duty: "monitoring",
        instructions: presets.monitoring[1],
        minutes: 0,
        paused: false,
        notify: true,
        investigate: false,
        targets: [],
        refresh: [],
      },
  );
  const [engine, pick] = useState(item?.agent_engine ?? "");
  const [publishing, setPublishing] = useState<Publishing>(
    item?.skill_publishing ?? "ask",
  );
  const [saving, setSaving] = useState<WorkspaceSettings["skill_policy"]>(
    item?.skill_policy ?? "ask",
  );
  const [info, engines] = useState<EnginesInfo | null>(null);
  const [error, fail] = useState(""),
    [busy, wait] = useState(false);
  useEffect(() => {
    api.get<EnginesInfo>("/engines").then(engines, (e) => fail(e.message));
  }, []);
  useEffect(() => {
    const esc = (e: KeyboardEvent) => {
      if (e.key === "Escape") close();
    };
    window.addEventListener("keydown", esc);
    return () => window.removeEventListener("keydown", esc);
  }, [close]);
  const chats = engineList(info).filter((e) => (e.kind ?? "chat") === "chat");
  const update = (part: Partial<Plan>) => set((p) => ({ ...p, ...part }));
  const monitor = plan.duty === "monitoring";
  const save = async () => {
    wait(true);
    fail("");
    try {
      const body = {
        name,
        engine,
        plan,
        ...(!monitor
          ? { skill_publishing: publishing, skill_policy: saving }
          : {}),
      };
      const r = item
        ? await api.put<{ id: string }>("/agents/" + item.id, body)
        : await api.post<{ id: string }>("/agents", body);
      saved(r.id);
    } catch (e) {
      fail((e as Error).message);
      wait(false);
    }
  };
  return (
    <div className="modal-bg agent-modal">
      <div
        className="modal"
        role="dialog"
        aria-modal="true"
        aria-label={item ? "Agent settings" : "New agent"}
      >
        <div className="modal-head">
          <h2>{item ? "Agent settings" : "New agent"}</h2>
          <button
            className="icon-btn"
            title="Close"
            aria-label="Close"
            onClick={close}
          >
            <Close />
          </button>
        </div>
        <form
          className="form"
          onSubmit={(e) => {
            e.preventDefault();
            save();
          }}
        >
          <div className="ag-fields">
            <label>
              Name
              <input
                autoFocus
                required
                maxLength={80}
                placeholder="F&C Servers"
                value={name}
                onChange={(e) => setName(e.target.value)}
              />
            </label>
            <label>
              Agent type
              <select
                value={plan.duty}
                disabled={!!item}
                onChange={(e) => {
                  const duty = e.target.value as Duty;
                  update({
                    duty,
                    instructions:
                      plan.instructions === presets[plan.duty][1]
                        ? presets[duty][1]
                        : plan.instructions,
                    targets: [],
                    refresh: [],
                    investigate: false,
                  });
                }}
              >
                {Object.entries(presets).map(([k, [t]]) => (
                  <option key={k} value={k}>
                    {t}
                  </option>
                ))}
              </select>
            </label>
          </div>
          <label>
            Chat model
            <select
              required
              value={engine}
              onChange={(e) => pick(e.target.value)}
            >
              <option value="">Choose a model</option>
              {chats.map((e) => (
                <option value={e.id} key={e.id}>
                  {e.id}
                  {e.model ? " · " + e.model : ""}
                </option>
              ))}
            </select>
          </label>
          {info && !chats.length && (
            <div className="note small">
              Add a chat model in Settings → Engines first.
            </div>
          )}
          <label>
            Instructions
            <textarea
              rows={3}
              required
              value={plan.instructions}
              onChange={(e) => update({ instructions: e.target.value })}
            />
          </label>
          {!monitor && (
            <fieldset className="ag-box">
              <legend>Skills</legend>
              <label>
                Save new skills
                <select
                  value={saving}
                  onChange={(e) => setSaving(e.target.value as typeof saving)}
                >
                  <option value="ask">Ask me each time</option>
                  <option value="auto">Allow without asking</option>
                </select>
              </label>
              <SkillPublishingField
                value={publishing}
                onChange={setPublishing}
              />
            </fieldset>
          )}
          {monitor && (
            <fieldset className="ag-box">
              <legend>Machines</legend>
              {feed.error && <p className="error">{feed.error}</p>}
              {!feed.data?.machines.some((m) => m.enabled) && (
                <p className="small muted">
                  You can assign machines later. Enable checks in Settings →
                  Monitoring.
                </p>
              )}
              {feed.data?.machines.map((m) => {
                const selected = plan.targets.includes(m.id);
                if (!m.enabled && !selected) return null;
                return (
                  <div key={m.id} className="ag-row">
                    <label className="check">
                      <input
                        type="checkbox"
                        disabled={!m.enabled && !selected}
                        checked={selected}
                        onChange={() =>
                          update({
                            targets: toggle(plan.targets, m.id),
                            refresh: plan.refresh.filter((id) => id !== m.id),
                          })
                        }
                      />
                      {m.name} · {m.local ? "Host" : "Remote"}
                      {!m.enabled ? " (disabled)" : ""}
                    </label>
                    {selected && (
                      <label className="check">
                        <input
                          type="checkbox"
                          checked={plan.refresh.includes(m.id)}
                          onChange={() =>
                            update({ refresh: toggle(plan.refresh, m.id) })
                          }
                        />
                        Allow fresh checks
                      </label>
                    )}
                  </div>
                );
              })}
              {plan.targets
                .filter((id) => !feed.data?.machines.some((m) => m.id === id))
                .map((id) => (
                  <label key={id} className="check">
                    <input
                      type="checkbox"
                      checked
                      onChange={() =>
                        update({
                          targets: toggle(plan.targets, id),
                          refresh: plan.refresh.filter((v) => v !== id),
                        })
                      }
                    />
                    Unavailable · {id.slice(0, 12)}
                  </label>
                ))}
              <label className="check">
                <input
                  type="checkbox"
                  checked={plan.notify}
                  onChange={(e) => update({ notify: e.target.checked })}
                />
                Show alert counts in the sidebar
              </label>
              <label className="check">
                <input
                  type="checkbox"
                  checked={plan.investigate}
                  onChange={(e) => update({ investigate: e.target.checked })}
                />
                Ask the model to investigate new alerts (at most once per 5
                minutes)
              </label>
            </fieldset>
          )}
          <label>
            Run the model every (minutes)
            <input
              type="number"
              min={0}
              max={43200}
              required
              value={plan.minutes}
              onChange={(e) => update({ minutes: Number(e.target.value) })}
            />
          </label>
          <div className="muted small">
            Use 0 for no scheduled runs, or 5 to 43,200 minutes.{" "}
            {monitor ? "Routine checks use no model tokens. " : ""}Automatic
            runs send context to the selected model and may incur charges.
          </div>
          <label className="check">
            <input
              type="checkbox"
              checked={plan.paused}
              onChange={(e) => update({ paused: e.target.checked })}
            />
            Pause this agent
          </label>
          {error && (
            <div role="alert" className="error">
              {error}
            </div>
          )}
          <div className="row-actions">
            {item && (
              <button
                type="button"
                className="btn ghost danger"
                onClick={remove}
              >
                Delete agent…
              </button>
            )}
            <button type="button" className="btn ghost" onClick={close}>
              Cancel
            </button>
            <button
              className="btn primary"
              disabled={busy || !engine || !name.trim()}
            >
              {item ? "Save changes" : "Create agent"}
            </button>
          </div>
        </form>
      </div>
    </div>
  );
}

function CapacityBar({ name, data }: { name: string; data: Capacity }) {
  const n = data ? (data[0] * 100) / data[1] : 0;
  return (
    <div className="ag-meter">
      <div className="ag-row">
        <span>{name}</span>
        <b>
          {data
            ? (data[0] / 1024).toFixed(1) +
              " / " +
              (data[1] / 1024).toFixed(1) +
              " GiB"
            : "—"}
        </b>
      </div>
      {data && (
        <div className="ag-track">
          <div style={{ width: n + "%" }} />
        </div>
      )}
    </div>
  );
}
function DeviceCard({
  s,
  now,
  access,
  action,
}: {
  s: Report;
  now: number;
  access: boolean;
  action: (s: Report, b: boolean) => void;
}) {
  const r = s.reading;
  const points = s.history.filter((x) => x.cpu != null).reverse();
  const key =
    s.state === "disabled"
      ? "Last report"
      : s.machine.local
        ? "Host"
        : "Remote";
  return (
    <article className="ag-box">
      <div className="ag-row">
        <b>{s.machine.name}</b>
        <span className={"ag-tag " + s.state}>{titles[s.state]}</span>
      </div>
      <div className="small muted">
        {key}
        {s.last ? " · " + age(now - s.last) + " ago" : ""}
      </div>
      {s.warnings.map((m) => (
        <p key={m} className="ag-alarm">
          {m}
        </p>
      ))}
      {r && (
        <>
          <div className="ag-metric">
            <div>
              <div className="muted small">CPU</div>
              <strong>{r.cpu == null ? "—" : r.cpu + "%"}</strong>
            </div>
            {points.length > 1 && (
              <svg
                aria-label="CPU history"
                role="img"
                viewBox="0 0 160 44"
                preserveAspectRatio="none"
              >
                <polyline
                  fill="none"
                  vectorEffect="non-scaling-stroke"
                  stroke="currentColor"
                  strokeWidth="2"
                  points={points
                    .map((v, i) =>
                      [
                        (i * 160) / (points.length - 1),
                        42 - (v.cpu ?? 0) * 0.4,
                      ].join(","),
                    )
                    .join(" ")}
                />
              </svg>
            )}
          </div>
          <CapacityBar name="Memory" data={r.memory_mib} />
          <CapacityBar name="Disk" data={r.disk_mib} />
          <details className="ag-facts">
            <summary>Services and checks</summary>
            {s.services
              .filter((v) => v.watched)
              .map((item) => (
                <div className="ag-row" key={item.key}>
                  <span>{item.name}</span>
                  <ServiceState item={item} />
                </div>
              ))}
            <div className="ag-row">
              Failed units <b>{r.failed_units ?? "Unknown"}</b>
            </div>
            <div className="ag-row">
              Updates in APT cache <b>{r.updates ?? "Unknown"}</b>
            </div>
            <div className="ag-row">
              Restart requested <b>{r.reboot ? "Yes" : "No"}</b>
            </div>
            <div className="ag-row">
              TCP listeners <b>{r.tcp_listeners ?? "Unknown"}</b>
            </div>
            <div className="ag-row">
              Failed SSH logins · 5m <b>{r.failed_logins ?? "Unknown"}</b>
            </div>
            {s.machine.local && (
              <div className="ag-row">
                Failed sudo attempts · 5m <b>{r.failed_sudo ?? "Unknown"}</b>
              </div>
            )}
            <div className="ag-row">
              Uptime <b>{r.uptime == null ? "Unknown" : age(r.uptime)}</b>
            </div>
            {r.net_bytes && (
              <div className="ag-row">
                Received / sent{" "}
                <b>
                  {r.net_bytes.map((n) => (n / 1048576).toFixed(1)).join(" / ")}{" "}
                  MiB
                </b>
              </div>
            )}
            <p className="muted">
              {s.baseline
                ? "Baseline · " + time(s.baseline)
                : "No baseline approved"}
            </p>
            {access && s.state !== "stale" && (
              <button className="btn small" onClick={() => action(s, true)}>
                {s.baseline ? "Replace" : "Approve"} baseline…
              </button>
            )}
          </details>
        </>
      )}
      {access ? (
        <button
          className="btn small"
          disabled={s.pending}
          onClick={() => action(s, false)}
        >
          {s.pending ? "Check queued" : "Check now"}
        </button>
      ) : (
        <span className="muted small">View only</span>
      )}
    </article>
  );
}

export function AgentPanel({
  item,
  feed,
  edit,
  expand,
  wide = false,
  afterRun,
}: {
  item: WorkspaceSummary;
  feed: MonitorFeed;
  edit: () => void;
  expand: () => void;
  wide?: boolean;
  afterRun: () => void;
}) {
  const [tab, go] = useState("Machines");
  const [error, fail] = useState(""),
    [busy, wait] = useState(false);
  const plan = item.standing!.plan;
  const data = feed.data,
    ready = data?.ready.includes(item.id) && !feed.error;
  const rows = assigned(item, data);
  const alerts = rows.flatMap((s) =>
    s.warnings.map((m) => ({ name: s.machine.name, m })),
  );
  const doAction = async (f: () => Promise<unknown>) => {
    wait(true);
    fail("");
    try {
      await f();
      await feed.reload();
    } catch (e) {
      fail((e as Error).message);
    } finally {
      wait(false);
    }
  };
  const request = async (s: Report, baseline: boolean) => {
    if (
      baseline &&
      !(await confirmDialog({
        title: "Approve this baseline?",
        message:
          "Use the reading from " +
          time(s.last!) +
          " for " +
          s.machine.name +
          " to check for changes. This updates the baseline for every agent that monitors this machine.",
        ok: "Approve baseline",
      }))
    )
      return;
    await doAction(() =>
      api.post("/agents/" + item.id + "/check", {
        target: s.machine.id,
        baseline,
        observed_at: s.last,
      }),
    );
  };
  return (
    <div className="ag-panel">
      <div className="ag-row ag-panel-title">
        <b>{wide ? item.name : "Monitoring"}</b>
        <div className="ag-row">
          <button
            className="icon-btn"
            aria-label="Agent settings"
            title="Agent settings"
            onClick={edit}
          >
            <Gear />
          </button>
          <button className="btn ghost small" onClick={expand}>
            {wide ? "Done" : "Expand"}
          </button>
        </div>
      </div>
      <div className="tabs">
        {["Machines", "Alerts", "History"].map((t) => (
          <button
            key={t}
            className={tab === t ? "on" : ""}
            onClick={() => go(t)}
          >
            {t}
            {t === "Alerts" && alerts.length ? " " + alerts.length : ""}
          </button>
        ))}
      </div>
      <div className="ag-body">
        {(feed.error || error) && (
          <div className="error" role="alert">
            {feed.error || error}
          </div>
        )}
        {!data && !feed.error && <p>Reading status…</p>}
        {data && !rows.length && (
          <div className="ag-box">
            <b>No machines assigned</b>
            <p>
              Allow host or remote checks in Settings → Monitoring. Choose the
              machines for this agent.
            </p>
            <button className="btn small" onClick={edit}>
              Assign machines
            </button>
          </div>
        )}
        {tab === "Machines" && (
          <div className="ag-grid">
            {rows.map((s) => (
              <DeviceCard
                key={s.machine.id}
                s={s}
                now={data!.now}
                access={
                  !!ready &&
                  s.machine.enabled &&
                  plan.refresh.includes(s.machine.id)
                }
                action={request}
              />
            ))}
          </div>
        )}
        {tab === "Alerts" && !!rows.length && (
          <>
            {!alerts.length && (
              <p className="muted">
                No active alerts. Check Machines for reporting status.
              </p>
            )}
            {alerts.map(({ name, m }, i) => (
              <div className="ag-box" key={i}>
                <b>{name}</b>
                <p className="ag-alarm">{m}</p>
              </div>
            ))}
          </>
        )}
        {tab === "History" &&
          rows.map((s) => (
            <div className="ag-box" key={s.machine.id}>
              <b>{s.machine.name}</b>
              {!s.history.length && (
                <p className="small muted">No readings yet</p>
              )}
              {s.history.map((r, i) => (
                <div className="ag-history" key={i}>
                  <span className="small muted">{time(r.at)}</span>
                  <div>
                    {r.action ?? "CPU " + (r.cpu == null ? "—" : r.cpu + "%")}
                  </div>
                  {r.warnings?.map((m) => (
                    <div key={m} className="ag-alarm">
                      {m}
                    </div>
                  ))}
                </div>
              ))}
            </div>
          ))}
      </div>
      <div className="ag-footer">
        <button
          className="btn primary wide"
          disabled={
            !ready ||
            busy ||
            !!item.running ||
            !rows.some((s) => s.machine.enabled)
          }
          onClick={() =>
            doAction(async () => {
              await api.post("/agents/" + item.id + "/run");
              afterRun();
            })
          }
        >
          {item.running
            ? "Working…"
            : tab === "Alerts"
              ? "Investigate alerts"
              : "Ask agent for a report"}
        </button>
        <div className="muted small">
          Uses {item.agent_engine}. Routine checks run without AI.
        </div>
      </div>
    </div>
  );
}

export function AgentBar({
  item,
  feed,
  edit,
}: {
  item: WorkspaceSummary;
  feed: MonitorFeed;
  edit: () => void;
}) {
  const [err, fail] = useState("");
  const [busy, wait] = useState(false);
  const a = item.standing!,
    ready = feed.data?.ready.includes(item.id);
  const run = async () => {
    wait(true);
    fail("");
    try {
      await api.post("/agents/" + item.id + "/run");
    } catch (e) {
      fail((e as Error).message);
    } finally {
      wait(false);
    }
  };
  const label = a.plan.paused
    ? "Paused"
    : feed.error
      ? "Status unavailable"
      : !feed.data
        ? "Checking…"
        : !ready
          ? "Review settings on this machine"
          : a.plan.minutes
            ? "Next run · " + time(a.next_run)
            : a.plan.investigate
              ? "Investigate new alerts"
              : "On demand";
  return (
    <div className="ag-top">
      <div className="ag-row">
        <span className="ag-sub">
          <strong>{presets[a.plan.duty][0]}</strong> · {label}
        </span>
        <div className="ag-row">
          {a.plan.duty !== "monitoring" && (
            <button
              className="btn small"
              disabled={!ready || !!item.running || busy}
              onClick={run}
            >
              Run now
            </button>
          )}
          <button className="btn small ghost" onClick={edit}>
            Agent settings
          </button>
        </div>
      </div>
      {err && <div className="error">{err}</div>}
    </div>
  );
}
