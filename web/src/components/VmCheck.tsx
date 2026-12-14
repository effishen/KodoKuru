import { useEffect, useRef, useState } from "react";
import { api } from "../api";
import type { VmCheckState } from "../types";

/** The check's steps, in order, with what each does while it runs. */
const PLAN: { name: string; label: string; hint: string }[] = [
  {
    name: "Prerequisites",
    label: "Check this machine",
    hint: "KVM, QEMU and the tools that VMs need",
  },
  {
    name: "Lima",
    label: "Set up the VM manager",
    hint: "downloads Lima the first time",
  },
  {
    name: "Boot a test VM",
    label: "Boot a test VM",
    hint: "the first time this downloads Ubuntu (about 600 MB)",
  },
  {
    name: "Shared folders",
    label: "Share workspace folders",
    hint: "/workspace read-write, /inputs read-only",
  },
  {
    name: "Network isolation",
    label: "Network isolation",
    hint: "a VM without network access really has none",
  },
  { name: "Clean up", label: "Clean up", hint: "deletes the test VM" },
];

type StepState = "pending" | "running" | "ok" | "failed" | "skipped";

/** Lima logs as `time=… level=info msg="…" key=value`: keep the message. */
export function humanize(line: string): string {
  const m = line.match(/\bmsg="((?:[^"\\]|\\.)*)"/);
  if (!m) return line.replace(/^\s*▸\s*/, "").trim();
  const level = line.match(/\blevel=(\w+)/)?.[1];
  const msg = m[1].replace(/\\"/g, '"');
  return level && level !== "info" && level !== "debug"
    ? `${level}: ${msg}`
    : msg;
}

function duration(ms: number) {
  const s = Math.max(0, Math.round(ms / 1000));
  return s < 60
    ? `${s} s`
    : `${Math.floor(s / 60)} min ${String(s % 60).padStart(2, "0")} s`;
}

function Icon({ state }: { state: StepState }) {
  if (state === "running") return <span className="spinner step-icon" />;
  return (
    <span className={`step-icon ${state}`}>
      {state === "ok" ? "✓" : state === "failed" ? "✕" : ""}
    </span>
  );
}

/**
 * Run and show the VM check: boots a throwaway VM to prove VMs work here.
 * `extra` goes in the same button row (e.g. the setup screen's Continue).
 */
export function VmCheck({
  compact,
  extra,
}: {
  compact?: boolean;
  extra?: React.ReactNode;
}) {
  const [st, setSt] = useState<VmCheckState | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [details, setDetails] = useState(false);
  const [now, setNow] = useState(Date.now());
  const logRef = useRef<HTMLPreElement>(null);

  const load = () =>
    api.get<VmCheckState>("/vm-check").then(setSt, (e) => setErr(e.message));
  useEffect(() => {
    load();
  }, []);
  useEffect(() => {
    if (!st?.running) return;
    const t = setInterval(load, 1500);
    const c = setInterval(() => setNow(Date.now()), 1000);
    return () => {
      clearInterval(t);
      clearInterval(c);
    };
  }, [st?.running]);
  useEffect(() => {
    logRef.current?.scrollTo(0, logRef.current.scrollHeight);
  }, [st?.log.length, details]);

  const start = async () => {
    setErr(null);
    try {
      await api.post("/vm-check");
      await load();
    } catch (e: any) {
      setErr(e.message);
    }
  };
  if (!st) return <div className="muted small">{err ?? "Loading…"}</div>;
  const r = st.result;
  const running = st.running;

  // Steps: live while running, else from the last result.
  const live = running ? (st.steps ?? []) : null;
  const done = r && !running ? r.steps : null;
  let failedSeen = false;
  const rows = PLAN.map((p) => {
    let state: StepState = "pending";
    let detail = "";
    let ms: number | null = null;
    const l = live?.find((s) => s.name === p.name);
    const d = done?.find((s) => s.name === p.name);
    if (l) {
      state = l.state as StepState;
      detail = l.detail;
      ms = l.ms ?? now - l.started;
    } else if (d) {
      state = d.ok ? "ok" : "failed";
      detail = d.detail;
      ms = d.ms;
    } else if (failedSeen || (done && !running)) {
      state = done || failedSeen ? "skipped" : "pending";
    }
    if (state === "failed") failedSeen = true;
    return { ...p, state, detail, ms };
  });
  const finished = rows.filter(
    (x) => x.state === "ok" || x.state === "failed",
  ).length;
  const latest = running
    ? humanize(
        [...st.log]
          .reverse()
          .find(
            (l) => l.trim() && !l.startsWith("  ok:") && !l.startsWith("▸"),
          ) ?? "",
      )
    : "";
  const elapsed = running && st.started ? now - st.started : 0;

  return (
    <div className="vmcheck">
      {!compact && (
        <p className="muted small">
          This machine: {st.cpus} CPUs, {st.memory_gib.toFixed(0)} GiB memory.
          The check starts a small, temporary Ubuntu VM. It makes sure that the
          VM can use the workspace folders (one read-write, one read-only), and
          that a VM without network access really has none. Then it deletes the
          VM. The first check downloads the Ubuntu image (about 600 MB). Later
          VMs use it again.
        </p>
      )}

      {r && !running && (
        <div className={`vmcheck-banner ${r.ok ? "ok" : "bad"}`}>
          <b>
            {r.ok
              ? "VMs work on this machine."
              : "VMs do not work on this machine yet."}
          </b>
          <span className="muted small">
            {" "}
            Checked {new Date(r.at).toLocaleString()}
          </span>
        </div>
      )}
      {running && (
        <div className="vmcheck-banner">
          <b>Checking…</b>
          <span className="muted small"> {duration(elapsed)}</span>
          <div className="meter">
            <div
              style={{
                width: `${Math.round((finished / PLAN.length) * 100)}%`,
              }}
            />
          </div>
        </div>
      )}

      {(running || r) && (
        <ol className="vmcheck-steps">
          {rows.map((x) => (
            <li key={x.name} className={x.state}>
              <Icon state={x.state} />
              <div className="step-body">
                <div className="step-title">
                  {x.label}
                  {x.ms != null &&
                    (x.state === "ok" ||
                      x.state === "failed" ||
                      x.state === "running") && (
                      <span className="muted small"> · {duration(x.ms)}</span>
                    )}
                </div>
                {x.state === "running" && (
                  <div className="muted small step-sub">{latest || x.hint}</div>
                )}
                {x.state === "failed" && (
                  <div className="small step-fail">{x.detail}</div>
                )}
                {x.state === "ok" && !compact && x.detail && (
                  <div className="muted small step-sub">{x.detail}</div>
                )}
              </div>
            </li>
          ))}
        </ol>
      )}

      {!r && !running && !compact && (
        <p className="small">
          Not checked on this machine yet. The first check takes a few minutes.
        </p>
      )}
      {r && !r.ok && !running && (
        <p className="small">
          Fix what failed (often: set the VM's CPU type to <code>host</code> in
          Proxmox, or run <code>kodokuru doctor --fix</code>), then check again.
        </p>
      )}

      {(running || st.log.length > 0) && (
        <div className="vmcheck-details">
          <button className="link small" onClick={() => setDetails(!details)}>
            {details ? "Hide details" : "Show details"}
          </button>
          {details && (
            <pre className="vmcheck-log" ref={logRef}>
              {st.log.map(humanize).join("\n") || "Starting…"}
            </pre>
          )}
        </div>
      )}

      <div className="actions-row">
        {running ? (
          <button
            className="btn ghost"
            onClick={() => api.post("/vm-check/cancel").then(load)}
          >
            Cancel check
          </button>
        ) : (
          <button className="btn primary" onClick={start}>
            {r ? "Check again" : "Check VMs"}
          </button>
        )}
        {extra}
      </div>
      {err && <div className="error small">{err}</div>}
    </div>
  );
}
