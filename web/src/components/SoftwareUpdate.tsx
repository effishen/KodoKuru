import { useEffect, useRef, useState } from "react";
import { api } from "../api";
import type { AppState } from "../types";
import { confirmDialog } from "./Dialog";
import { Help } from "./Field";

type Phase =
  | "unavailable" | "idle" | "current" | "available" | "building"
  | "ready" | "restarting" | "success" | "failed" | "restored";

interface Status {
  phase: Phase;
  installed?: string;
  source?: string;
  next_version?: string;
  target?: string;
  notes?: string;
  ticket?: string;
  message?: string;
  checked?: number;
  progress?: string[];
  active?: string[];
  activity?: string;
}

const labels: Record<Phase, string> = {
  unavailable: "Setup needed",
  idle: "Software update",
  current: "Up to date",
  available: "Update available",
  building: "Building update",
  ready: "Ready to restart",
  restarting: "Restarting KodoKuru",
  success: "Update complete",
  failed: "Update stopped",
  restored: "Previous version restored",
};

const endpoint = "/software-update";
const short = (revision?: string) => revision?.slice(0, 12);

function activityRow(entry: string, index: number) {
  const match = /^\[(\d+)\] [A-Z]+ (.+)$/.exec(entry);
  if (!match) return <li key={index}>{entry}</li>;
  const time = new Date(Number(match[1]) * 1000);
  return (
    <li key={index}>
      <time dateTime={time.toISOString()} title={time.toLocaleString()}>
        {time.toLocaleTimeString(undefined, { hour12: false })}
      </time>
      <span>{match[2]}</span>
    </li>
  );
}

// Keep this check separate from the session. A restart clears all sessions
// before the old server has finished closing its connections.
function reconnect(instance: string) {
  history.replaceState(null, "", "#software-update");
  window.dispatchEvent(new Event("kk-restarting"));
  const started = Date.now();
  const wait = async () => {
    try {
      const res = await fetch("/api/state", { cache: "no-store", signal: AbortSignal.timeout(4500) });
      if (res.ok && (await res.json()).instance !== instance) {
        location.reload();
        return;
      }
      if (res.ok) {
        const progress = await fetch("/api/software-update", { cache: "no-store", signal: AbortSignal.timeout(4500) });
        if (progress.ok && (await progress.json()).phase !== "restarting") {
          location.reload();
          return;
        }
      }
    } catch {
      // Both the old and new server can be offline during the switch.
    }
    if (Date.now() - started < 600000) window.setTimeout(wait, 1500);
    else window.dispatchEvent(new Event("kk-restart-timeout"));
  };
  void wait();
}

// The update job outlives the settings view. Only GET reads the local job.
// A check against GitHub still needs an explicit button press.
export function useSoftwareUpdate(app: AppState, connected: boolean) {
  const enabled = app.user?.role === "admin" && !!app.terminal;
  const [status, setStatus] = useState<Status>();
  const [readError, setReadError] = useState("");
  const [actionError, setActionError] = useState("");
  const [request, setRequest] = useState("");
  const [revision, refresh] = useState(0);
  const posting = useRef(false);
  useEffect(() => {
    if (!enabled || request) return;
    let timer: number;
    let current: AbortController | undefined;
    let active = true;
    const read = async () => {
      if (document.hidden || current || posting.current) return;
      window.clearTimeout(timer);
      current = new AbortController();
      let delay = 15000;
      try {
        const next = await api.get<Status>(endpoint, current.signal);
        if (!active || posting.current) return;
        setStatus(previous => JSON.stringify(previous) === JSON.stringify(next) ? previous : next);
        setReadError("");
        delay = next.phase === "building" || next.phase === "restarting" ? 2000 :
          next.phase === "ready" ? 7000 : next.phase === "unavailable" ? 0 : 60000;
      } catch (e) {
        if (active && !posting.current) setReadError((e as Error).message);
      } finally {
        current = undefined;
        if (active && delay) timer = window.setTimeout(read, delay);
      }
    };
    void read();
    window.addEventListener("focus", read);
    window.addEventListener("pageshow", read);
    document.addEventListener("visibilitychange", read);
    return () => {
      active = false;
      current?.abort();
      window.clearTimeout(timer);
      window.removeEventListener("focus", read);
      window.removeEventListener("pageshow", read);
      document.removeEventListener("visibilitychange", read);
    };
  }, [enabled, connected, request, revision]);

  async function send(action: "check" | "build" | "apply" | "discard", password?: string) {
    if (posting.current) return;
    if (action === "apply" && !await confirmDialog({
      title: "Restart KodoKuru?",
      message: <>
        <p>Apply build <code>{short(status?.target)}</code> on <b>{app.machine}</b>. All terminals will close and VMs will stop. Sign in again to resume work.</p>
        {!!status?.active?.length && <div className="update-alert">
          <strong>Active work</strong>
          <ul>{status.active.map((a, i) => <li key={i}>{a}</li>)}</ul>
        </div>}
      </>,
      ok: "Restart and apply",
      cancel: "Cancel",
    })) return;
    if (action === "discard" && !await confirmDialog({
      title: "Discard this build?",
      message: "The installed app will keep running. You can build the update again later.",
      ok: "Discard build",
      danger: true,
    })) return;
    if (posting.current) return;
    posting.current = true;
    setActionError("");
    setReadError("");
    setRequest(action);
    const body = {
      action,
      ticket: action === "check" ? undefined : status?.ticket,
      password: action === "build" ? password : undefined,
      activity: action === "apply" ? status?.activity : undefined,
    };
    try {
      const next = await api.post<Status>(endpoint, body);
      setStatus(next);
      if (next.phase === "restarting") reconnect(app.instance);
    } catch (e) {
      if (action === "apply" && e instanceof TypeError) {
        // A fast restart can disconnect the POST before the response arrives.
        reconnect(app.instance);
        return;
      }
      setActionError((e as Error).message);
      if (action === "check") setStatus(undefined);
    } finally {
      posting.current = false;
      setRequest("");
    }
  }

  return {
    status, request, send,
    error: enabled ? actionError || readError : "Use HTTPS and sign in as an admin on Linux to update KodoKuru.",
    enabled,
    refresh,
    clearError: setActionError,
  };
}

export type Updater = ReturnType<typeof useSoftwareUpdate>;

export function SoftwareUpdate({ app, updater }: { app: AppState; updater: Updater }) {
  const [password, setPassword] = useState("");
  const { status, request, error, send, refresh, clearError } = updater;
  const phase = status?.phase;
  const pending = phase === "building" || phase === "restarting";
  const prepared = phase === "ready";
  const offer = phase === "available" || prepared || pending;
  const caption = error && !phase ? "Cannot check this installation" :
    request === "check" ? "Checking for updates…" : phase ? labels[phase] : "Software update";
  useEffect(() => {
    refresh(n => n + 1);
    return () => clearError("");
  }, [refresh, clearError]);

  return (
    <section className={prepared ? "update-card prepared" : "update-card"} aria-label="Software update">
      <div className="update-top">
        <div className="update-title">
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
            <path d="M20.5 10a8.7 8.7 0 0 0-15.4-3L3 10m0-5v5h5M3.5 14a8.7 8.7 0 0 0 15.4 3l2.1-3m0 5v-5h-5"/>
          </svg>
          <div>
            <h3 role="status">{caption}</h3>
            <div className="small muted">
              Running {app.version} {status?.installed && <>· <code>{short(status.installed)}</code></>}
            </div>
          </div>
        </div>
        {updater.enabled && !pending && !prepared && phase !== "unavailable" &&
          <button className="btn" disabled={!!request || (!phase && !error)} onClick={() => send("check")}>
            Check for updates
          </button>}
      </div>
      {request !== "check" && <>
        {offer && status?.target && (
          <div className="update-release">
            <strong>Version {status.next_version} · <code>{short(status.target)}</code></strong>
            {status.notes && <p>{status.notes.replaceAll("**", "")}</p>}
            <a href={`https://github.com/effishen/KodoKuru/releases/tag/source-v${status.next_version}-${short(status.target)}`}
               target="_blank" rel="noreferrer">
              Release notes
              <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" aria-hidden="true">
                <path d="M5 19 19 5M6 5h13v13" />
              </svg>
            </a>
          </div>
        )}
        {status?.message && phase !== "current" &&
          <p className={phase === "failed" || phase === "restored" ? "update-alert" : ""} aria-live="polite">
            {status.message}
          </p>}
        {phase === "building" && <p className="small muted">
          You can leave this page. A green dot on Settings will tell you when the update is ready.
        </p>}
        {phase === "available" && <form onSubmit={e => { e.preventDefault(); void send("build", password); setPassword(""); }}>
          <p>Build this update while you work. You choose when to restart.</p>
          <label htmlFor="software-password">KodoKuru admin password</label>
          <div className="update-actions update-build">
            <input id="software-password" type="password" autoComplete="current-password" required
              disabled={!!request} value={password} onChange={e => {setPassword(e.target.value); clearError("");}} />
            <button className="btn primary" disabled={!!request || !password}>Build update</button>
            <Help label="Build update">
              This updates the source and builds a separate copy while KodoKuru stays online.
              A green dot on Settings tells you when you can restart.
            </Help>
          </div>
          {error && <div role="alert" className="error">{error}</div>}
        </form>}
        {prepared && <>
          {!!status?.active?.length && <div className="update-alert">
            <strong>A restart will interrupt this work</strong>
            <ul>{status.active.map((a, i) => <li key={i}>{a}</li>)}</ul>
          </div>}
          <div className="update-actions update-ready">
            <button className="btn primary" disabled={!!request} onClick={() => send("apply")}>Restart and apply</button>
            <Help label="Restart and apply">
              After you confirm, KodoKuru closes terminals, stops VMs and starts the new build.
              Sign in again after the restart.
            </Help>
            <button className="btn ghost" disabled={!!request} onClick={() => send("discard")}>Discard build</button>
            <Help label="Discard build">
              Remove only the prepared build. The current app keeps running and the source stays updated.
            </Help>
          </div>
        </>}
        {status?.progress && status.progress.length > 1 && (
          <details className="update-log small">
            <summary>Update activity</summary>
            <ol>{status.progress.map(activityRow)}</ol>
          </details>
        )}
        {status?.checked && !pending && <div className="small muted">Last checked {new Date(status.checked * 1000).toLocaleString()}</div>}
      </>}
      {error && phase !== "available" && <p role="alert" className="error">{error}</p>}
    </section>
  );
}
