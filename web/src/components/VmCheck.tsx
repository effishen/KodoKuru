import { useEffect, useRef, useState } from "react";
import { api } from "../api";
import type { VmCheckState } from "../types";

/** Run and show the VM check: boots a throwaway VM to prove VMs work here. */
export function VmCheck({ compact }: { compact?: boolean }) {
  const [st, setSt] = useState<VmCheckState | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const logRef = useRef<HTMLPreElement>(null);

  const load = () => api.get<VmCheckState>("/vm-check").then(setSt, (e) => setErr(e.message));
  useEffect(() => {
    load();
  }, []);
  useEffect(() => {
    if (!st?.running) return;
    const t = setInterval(load, 1500);
    return () => clearInterval(t);
  }, [st?.running]);
  useEffect(() => {
    logRef.current?.scrollTo(0, logRef.current.scrollHeight);
  }, [st?.log.length]);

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
  return (
    <div className="vmcheck">
      {!compact && (
        <p className="muted small">
          This machine: {st.cpus} CPUs, {st.memory_gib.toFixed(0)} GiB memory. The check boots a small throwaway Ubuntu VM, makes sure the workspace
          folders are shared with it (read-write and read-only), then deletes it. The first run downloads the Ubuntu image (about 600 MB), which later VMs
          reuse.
        </p>
      )}
      {r && !st.running && (
        <div className={`vmcheck-result ${r.ok ? "ok" : "bad"}`}>
          <b>{r.ok ? "VMs work on this machine." : "VMs don't work yet."}</b>{" "}
          <span className="muted small">Checked {new Date(r.at).toLocaleString()}</span>
          <ul>
            {r.steps.map((s) => (
              <li key={s.name}>
                <span className={`dot-s ${s.ok ? "online" : "offline"}`} /> <b>{s.name}</b> <span className="muted small">{(s.ms / 1000).toFixed(1)}s</span>
                <div className="small pre-wrap">{s.detail}</div>
              </li>
            ))}
          </ul>
          {!r.ok && <p className="small">Fix what failed (often: set the VM's CPU type to <code>host</code> in Proxmox, or run <code>kodokuru doctor --fix</code>), then check again.</p>}
        </div>
      )}
      {!r && !st.running && <p className="small">Not checked on this machine yet.</p>}
      {st.running && (
        <pre className="vmcheck-log" ref={logRef}>
          {st.log.join("\n") || "Starting…"}
        </pre>
      )}
      <div className="row-actions">
        {st.running ? (
          <button className="btn ghost" onClick={() => api.post("/vm-check/cancel").then(load)}>
            Cancel
          </button>
        ) : (
          <button className="btn primary" onClick={start}>
            {r ? "Check again" : "Check VMs"}
          </button>
        )}
      </div>
      {err && <div className="error small">{err}</div>}
    </div>
  );
}
