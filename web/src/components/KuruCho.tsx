import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import { confirmDialog } from "./Dialog";
import { api } from "../api";
import { HostLabel } from "./Auth";
import { ChatComposer, ChatMenus, ChatReply, JumpToLatest, QuestionBubble } from "./Chat";
import { Help } from "./Field";
import type { Usage } from "../types";
import { Close, Gear, Menu, Panel, Plus, StopIcon } from "./Icons";
import { listen, recognition } from "./KuruVoice";
import "./KuruCho.css";

type Signal = {
  id: string;
  name: string;
  agent: boolean;
  state: string;
  check_method: string | null;
  request: number;
  open: number;
  total: number;
  last: number;
  quiet: boolean;
  approvals: number;
};
type Plan = {
  target: string;
  message: string;
  condition: "now" | "verified" | "reply";
  after: string;
};
type Draft = {
  id: string;
  plan: Plan;
  request: number;
  target_request: number;
};
type UpdateSource = {
  id: string;
  name: string;
  messages: number;
  checklist: number;
  inspection?: {
    searched: number;
    references: { seq: number; kind: string }[];
    files: number;
  };
};
type Turn = {
  at: number;
  question: string;
  answer: string;
  usage?: Usage[];
  drafts: Draft[];
  sources?: UpdateSource[];
};
type Options = {
  engine: string;
  thinking: string | null;
  plan_first: boolean;
  project_updates: boolean;
  project_history: boolean;
  delivered_files: boolean;
  stt: string;
  speak: boolean;
  instructions: string;
  memory: string;
  quiet_minutes: number;
  links: { project: string; needs: string }[];
};
type Pending = { question: string; at: number; queued?: boolean };
type Badge = { count: number; queued?: boolean; waiting?: boolean; generation?: number };
type ApprovalWatch = { id: string; name: string; target: string; until: number | null; can_finish: boolean; until_completion: boolean; approved: number };
type Desk = {
  proposal?: ApprovalWatch | null;
  watches?: ApprovalWatch[];
  generation: number;
  pending: Pending | null;
  settings: Options;
  chat: Turn[];
  signals: Signal[];
  jobs: {
    draft: Draft;
    status: string;
    detail: string;
    at: number;
    sent: number | null;
  }[];
  alerts: { at: number; target: string; text: string; read: boolean }[];
  engines: {
    id: string;
    kind: string;
    model: string;
    backend: string;
    destination: string;
    reasoning_effort?: string | null;
    supported_efforts?: string[] | null;
  }[];
};
type Page = "Crew" | "Tasks" | "Alerts";
const pages: Page[] = ["Crew", "Tasks", "Alerts"];
const root = "/kurucho";
const stamp = (at: number) =>
  new Date(at * 1000).toLocaleString([], {
    month: "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
  });
const taskID = () =>
  Array.from(crypto.getRandomValues(new Uint8Array(16)), (n) =>
    n.toString(16).padStart(2, "0"),
  ).join("");
const find = (data: Desk, id: string) => data.signals.find((s) => s.id === id);
const label = (data: Desk, id: string) => find(data, id)?.name || "Unavailable";
const promptFor = (data: Desk, p: Plan) =>
  p.condition === "now"
    ? "Send now"
    : "After " +
      label(data, p.after) +
      (p.condition === "verified"
        ? " passes verification"
        : " replies, even without verification");
function statusText(s: Signal) {
  if (s.state === "replied") return "Replied · unverified";
  if (s.state === "verified") {
    if (s.check_method === "self_check") return "Self-check passed";
    if (s.check_method === "reviewer") return "Reviewer passed";
  }
  return s.state;
}

function engineName(e: Desk["engines"][number]) {
  const source =
    e.backend === "codex"
      ? "ChatGPT via Codex"
      : e.backend === "claude_code"
        ? "Claude Code"
        : "";
  return [source, e.id, e.model !== e.id && e.model]
    .filter(Boolean)
    .join(" · ");
}

function Mark({ size = 22 }: { size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 32 32" fill="none" aria-hidden>
      <path d="m4 9 6 4 6-8 6 8 6-4-3 12H7Z" fill="var(--accent)" />
      <path
        d="M9 25h14"
        stroke="var(--accent)"
        strokeWidth="3"
        strokeLinecap="round"
      />
      <circle cx="16" cy="16" r="2" fill="var(--card)" />
    </svg>
  );
}
function Mic() {
  return (
    <svg
      width="18"
      height="18"
      viewBox="0 0 24 24"
      stroke="currentColor"
      fill="none"
      strokeWidth="1.8"
      strokeLinecap="round"
      aria-hidden
    >
      <rect x="9" y="2" width="6" height="13" rx="3" />
      <path d="M5 11a7 7 0 0 0 14 0m-7 7v4m-3 0h6" />
    </svg>
  );
}
type Visit = (id: string) => void;
export function KuruChoLink({
  active,
  open,
}: {
  active: boolean;
  open: (voice: boolean) => void;
}) {
  const [{ count, waiting }, setBadge] = useState<Badge>({ count: 0 });
  useEffect(() => {
    const key = (e: KeyboardEvent) => {
      if (
        e.altKey &&
        e.shiftKey &&
        e.code === "KeyK" &&
        !e.repeat &&
        !document.querySelector("dialog[open], .modal-bg")
      ) {
        e.preventDefault();
        open(true);
      }
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, [open]);
  useEffect(() => {
    if (active) return;
    let watching = true;
    const refresh = () => {
      if (!document.hidden)
        api
          .get<Badge>(root + "/badge")
          .then((r) => {
            if (watching) setBadge(r);
          })
          .catch(() => {});
    };
    refresh();
    const timer = setInterval(refresh, waiting ? 2500 : 15000);
    document.addEventListener("visibilitychange", refresh);
    return () => {
      watching = false;
      clearInterval(timer);
      document.removeEventListener("visibilitychange", refresh);
    };
  }, [active, waiting]);
  return (
    <div className={"kc-launch" + (active ? " on" : "")}>
      <button
        className="kc-open"
        aria-current={active ? "page" : undefined}
        onClick={() => open(false)}
      >
        <Mark />
        <span>KuruCho</span>
        {!active && waiting && (
          <span className="spinner" role="status" aria-label="Waiting for KuruCho" />
        )}
        {!active && count > 0 && (
          <span className="kc-count" aria-label={count + " unread alerts"}>
            {count}
          </span>
        )}
      </button>
      <button
        className="icon-btn"
        title="Talk to KuruCho (Alt + Shift + K)"
        aria-label="Talk to KuruCho"
        onClick={() => open(true)}
      >
        <Mic />
      </button>
    </div>
  );
}

function Waiting({ at, queued }: { at: number; queued?: boolean }) {
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, []);
  const seconds = Math.max(0, Math.floor(now / 1000) - at);
  return (
    <div className="kc-by small muted">
      <span className="spinner" aria-hidden />
      <span role="status">{queued ? "Queued · Waiting for a free model slot…" : "Waiting for KuruCho’s reply…"}</span>
      <time aria-hidden>{seconds} s</time>
    </div>
  );
}

export function KuruCho({
  voice,
  onVoiceHandled,
  question,
  setQuestion,
  visit,
  openNav,
  settings,
  narrow,
  panelOpen,
  setPanelOpen,
  panel,
}: {
  voice: boolean;
  onVoiceHandled: () => void;
  question: string;
  setQuestion: React.Dispatch<React.SetStateAction<string>>;
  visit: Visit;
  openNav: () => void;
  settings: (speech: boolean) => void;
  narrow: boolean;
  panelOpen: boolean;
  setPanelOpen: (show: boolean) => void;
  panel: (body: React.ReactNode) => React.ReactNode;
}) {
  const main = useRef<HTMLElement>(null);
  const side = useRef<HTMLDivElement>(null);
  const toggle = useRef<HTMLButtonElement>(null);
  const follow = useRef(true);
  const log = useRef<HTMLDivElement>(null);
  const input = useRef<HTMLTextAreaElement>(null);
  const [data, setData] = useState<Desk>();
  const [page, setPage] = useState<Page>("Crew");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [submitted, setSubmitted] = useState<Pending>();
  const pending = data?.pending ?? submitted;
  const sending = busy || !!pending;
  const [recording, setRecording] = useState("");
  const [speaking, setSpeaking] = useState(false);
  const [draft, setDraft] = useState<Draft>();
  const serial = useRef(0);
  const mic = useRef<ReturnType<typeof listen>>();
  const handled = useRef(false);
  const busyRef = useRef(false);
  const refresh = useCallback(async () => {
    const n = ++serial.current;
    const snapshot = await api.get<Desk>(root);
    if (n === serial.current) setData(snapshot);
    return snapshot;
  }, []);
  const run = async (action: () => Promise<void>) => {
    if (busyRef.current) return;
    setError("");
    setBusy(true);
    busyRef.current = true;
    try {
      await action();
      if (main.current) await refresh();
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setBusy(false);
      busyRef.current = false;
      setSubmitted(undefined);
    }
  };
  useEffect(() => {
    let active = true;
    const failed = (e: Error) => {
      if (active) setError(e.message);
    };
    const update = () => {
      if (!busyRef.current && !document.hidden) refresh().catch(failed);
    };
    const start = window.setTimeout(
      () =>
        api
          .post(root)
          .then(() => {
            if (active) update();
          })
          .catch(failed),
      0,
    );
    const timer = setInterval(update, 6500);
    document.addEventListener("visibilitychange", update);
    window.addEventListener("focus", update);
    window.addEventListener("pageshow", update);
    return () => {
      active = false;
      serial.current++;
      document.removeEventListener("visibilitychange", update);
      window.removeEventListener("focus", update);
      window.removeEventListener("pageshow", update);
      clearTimeout(start);
      clearInterval(timer);
      mic.current?.cancel();
      window.speechSynthesis?.cancel();
    };
  }, [refresh]);
  // The model can queue this request even while this tab owns the POST.
  // Poll just the status until it finishes, then refresh the thread once.
  useEffect(() => {
    if (!data || !pending) return;
    let checking = false;
    const timer = setInterval(async () => {
      if (checking || document.hidden) return;
      checking = true;
      try {
        const state = await api.get<Badge>(root + "/badge");
        if (!main.current) return;
        if (state.waiting && state.generation === data.generation) {
          setSubmitted(prev => prev && { ...prev, queued: state.queued });
          setData(prev => prev?.pending && prev.generation === state.generation
            ? { ...prev, pending: { ...prev.pending, queued: state.queued } } : prev);
        } else if (!busyRef.current) await refresh();
      } catch {
        // The normal refresh handles reconnects and reports persistent errors.
      } finally {
        checking = false;
      }
    }, 1500);
    return () => clearInterval(timer);
  }, [!!pending, data?.generation, refresh]);
  const updateChat = async (change: Partial<Options>) => {
    if (!data || sending || recording) return;
    const { engine, thinking, plan_first, project_updates, project_history, delivered_files } =
      { ...data.settings, ...change };
    const selected = data.engines.find(e => e.kind === "chat" && e.id === engine);
    const grant = permissions.find(p => change[p.key] && !data.settings[p.key]);
    if (grant && selected && !await confirmDialog({
      title: grant.label + "?",
      message: <><p><b>{engineName(selected)}</b> will receive {grant.shares}.
        This can include other users’ projects and private information.</p>
        <p>Access stays on until you turn it off or change models.</p></>,
      ok: "Allow access",
    })) return;
    if (change.engine !== undefined && engine !== data.settings.engine &&
        (selected || data.settings.project_updates) && !await confirmDialog({
      title: selected ? "Use this model for KuruCho?" : "Use local commands?",
      message: <>
        {selected && <p><b>{engineName(selected)}</b> will receive your questions, recent chat,
          notes, instructions, crew names and status.</p>}
        {data.settings.project_updates && <p>Changing models turns off all three project permissions.</p>}
      </>,
      ok: "Switch",
    })) return;
    serial.current++;
    void run(async () => {
      try {
        await api.patch(root + "/settings", {
          generation: data.generation, destination: selected?.destination,
          engine, thinking, plan_first, project_updates, project_history, delivered_files,
        });
      } catch (e) {
        if (main.current) await refresh().catch(() => undefined);
        throw e;
      }
    });
  };
  const speak = (text: string) => {
    if (!main.current) return;
    const speech = window.speechSynthesis;
    const voices = speech?.getVoices().filter((v) => v.localService);
    const local =
      voices?.find((v) =>
        v.lang.startsWith(navigator.language.split("-")[0]),
      ) || voices?.[0];
    if (!local) {
      setError(
        "No local voice is available on this device. Your reply is in Chat.",
      );
      return;
    }
    speech.cancel();
    const line = new SpeechSynthesisUtterance(text);
    line.voice = local;
    line.onend = line.onerror = () => setSpeaking(false);
    setSpeaking(true);
    speech.speak(line);
  };
  const ask = (text: string, briefing = false) => {
    if (!data || !text.trim() || pending || busyRef.current) return;
    follow.current = true;
    serial.current++;
    setSubmitted({ question: text, at: Math.floor(Date.now() / 1000) });
    if (!briefing) setQuestion("");
    void run(async () => {
      try {
        const r = await api.post<{ answer: string }>(root + "/chat", {
          text,
          briefing,
          generation: data.generation,
        });
        if (data?.settings.speak) speak(r.answer);
      } catch (e) {
        if (!main.current) return;
        const snapshot = await refresh().catch(() => undefined);
        const received = snapshot?.pending?.question === text.trim() ||
          (snapshot?.generation !== data.generation &&
            snapshot?.chat.at(-1)?.question === text.trim());
        if (received) return;
        if (!briefing && main.current) setQuestion((draft) => draft || text);
        throw e;
      }
    });
  };
  const begin = () => {
    if (!data || pending || busyRef.current) return;
    if (!data.settings.stt) {
      settings(true);
      return;
    }
    setError("");
    window.speechSynthesis?.cancel();
    mic.current = listen(
      data.settings.stt,
      setRecording,
      (text) => {
        if (question.trim()) setQuestion((old) => old + " " + text);
        else ask(text);
      },
      setError,
    );
  };
  // Only a fresh click or shortcut may request the microphone. The saved
  // sidebar selection never contains a request to record.
  useEffect(() => {
    if (!voice) handled.current = false;
    if (!voice || !data || handled.current) return;
    handled.current = true;
    onVoiceHandled();
    if (!recording) begin();
    else if (recording === "Listening…") mic.current?.stop();
  }, [voice, data, recording]);
  useLayoutEffect(() => {
    if (log.current && follow.current && (data?.chat.length || pending))
      log.current.scrollTop = log.current.scrollHeight;
  }, [data?.generation, pending?.at, busy, question]);
  useEffect(() => {
    if (!narrow && !panelOpen && data) input.current?.focus();
  }, [!!data, narrow, panelOpen]);
  const overlay = narrow && panelOpen;
  useEffect(() => {
    if (!overlay || !main.current) return;
    const el = main.current;
    const trigger = toggle.current;
    el.inert = true;
    side.current?.focus();
    const escape = (event: KeyboardEvent) => {
      if (event.key === "Escape") setPanelOpen(false);
    };
    window.addEventListener("keydown", escape);
    return () => {
      window.removeEventListener("keydown", escape);
      el.inert = false;
      trigger?.focus();
    };
  }, [overlay]);
  const go = (to: Page) => {
    mic.current?.cancel();
    setRecording("");
    setError("");
    setPage(to);
    setPanelOpen(true);
  };
  const newTask = (target: string) => {
    if (!data) return;
    const after =
      data.settings.links.find((l) => l.project === target)?.needs || "";
    setDraft({
      id: taskID(),
      target_request: find(data, target)?.request ?? 0,
      request: find(data, after)?.request ?? 0,
      plan: {
        target,
        after,
        condition: after ? "verified" : "now",
        message: "",
      },
    });
    go("Tasks");
  };
  const confirm = (task: Draft) =>
    void run(async () => {
      await api.post(root + "/jobs", task);
      setDraft(undefined);
      setPage("Tasks");
    });
  const unread = data?.alerts.filter((a) => !a.read).length || 0;
  const [duration, chooseDuration] = useState<{ id: string; value: string }>();
  const scope = duration && duration.id === data?.proposal?.id
    ? duration.value : data?.proposal?.can_finish ? "task" : "15";
  const [watchBusy, setWatchBusy] = useState(false);
  const changeWatch = async (id: string, start = false) => {
    if (watchBusy) return;
    setWatchBusy(true);
    setError("");
    try {
      if (start) await api.post(root + "/watches", scope === "task"
        ? { id, until_completion: true } : { id, minutes: Number(scope) });
      else await api.del(root + "/watches/" + id);
      await refresh();
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setWatchBusy(false);
    }
  };
  const waiting = data?.jobs.filter((j) => j.status === "waiting").length || 0;
  const models = data?.engines.filter(e => e.kind === "chat") ?? [];
  const model = models.find(e => e.id === data?.settings.engine);
  const crew = data && <Crew data={data} visit={visit} assign={newTask} />;
  const problem = error && (
    <div className="kc-error" role="alert">
      {error}
      <button
        className="icon-btn"
        aria-label="Dismiss"
        onClick={() => setError("")}
      >
        <Close />
      </button>
    </div>
  );
  return (
    <>
      <main className="main kc-main" aria-label="KuruCho" ref={main}>
        <header className="topbar">
          <div className="topbar-title">
            <button
              className="icon-btn menu-btn"
              title="Workspaces"
              onClick={openNav}
            >
              <Menu />
            </button>
            <div className="workspace-heading">
              <b>KuruCho</b>
              <HostLabel />
            </div>
            <span className="muted"> · Crew Chief</span>
          </div>
          <div className="topbar-right">
            {speaking && (
              <button
                className="icon-btn on"
                title="Stop voice"
                onClick={() => {
                  window.speechSynthesis.cancel();
                  setSpeaking(false);
                }}
              >
                <StopIcon />
              </button>
            )}
            <button
              className="icon-btn"
              onClick={() => settings(false)}
              title="KuruCho settings"
              aria-label="KuruCho settings"
            >
              <Gear size={18} />
            </button>
            <button
              ref={toggle}
              className={"icon-btn kc-toggle" + (panelOpen ? " on" : "")}
              title="Side panel"
              aria-label="Side panel"
              aria-expanded={panelOpen}
              onClick={() => (panelOpen ? setPanelOpen(false) : go(page))}
            >
              <Panel />
              {!panelOpen && unread > 0 && (
                <span className="kc-count">{unread}</span>
              )}
            </button>
          </div>
        </header>
        {!overlay && problem}
        {!data ? (
          <div className="empty-main">{!error && "Checking status…"}</div>
        ) : (
          <div className="chat">
            {!!data.watches?.length && (
              <section className="kc-watches" aria-label="Active approval watches">
                {data.watches.map(w => <div className="kc-between" key={w.id}>
                  <span><b>{w.name}</b> · {w.until_completion ? "Until this task finishes" : "Approving all requests until " + stamp(w.until!)} · {w.approved} approved</span>
                  <button className="btn small" disabled={watchBusy} onClick={() => changeWatch(w.id)}>Stop watch</button>
                </div>)}
              </section>
            )}
            <div className="chat-scroll" role="log" ref={log}>
              <div className="chat-inner">
                {!data.chat.length && !pending && (
                  <div className="welcome">
                    <Mark size={40} />
                    <h2>What’s happening across the crew?</h2>
                    <p className="muted">
                      Ask about a workspace or agent. You can review a task
                      before you send it.
                    </p>
                    <div className="kc-actions">
                      <button
                        className="btn"
                        onClick={() => ask("Give me a crew briefing", true)}
                      >
                        Get a briefing
                      </button>
                      {!!data.signals.length && (
                        <button
                          className="btn"
                          onClick={() => newTask(data.signals[0].id)}
                        >
                          Assign a task
                        </button>
                      )}
                    </div>
                  </div>
                )}
                {data.chat.map((t, i) => (
                  <div className="kc-turn" key={i}>
                    <div className="row user" title={stamp(t.at)}>
                      <QuestionBubble text={t.question} />
                    </div>
                    <ChatReply text={t.answer} crew usage={t.usage?.at(-1)} earlier={t.usage?.slice(0, -1)} />
                    {!!t.sources?.length && (
                      <UpdateSources sources={t.sources} />
                    )}
                    {data.proposal && i === data.chat.length - 1 && !pending && (
                      <section className="kc-card kc-watch">
                        <strong>Approve everything in {data.proposal.name}?</strong>
                        <div className="small muted">{data.proposal.target}</div>
                        <p>KuruCho will approve all pending and new requests {scope === "task" ? "for this task" : "in this workspace"}, including plans, paid calls, remote commands and VM deletion.</p>
                        {scope === "task"
                          ? <p>The watch ends when this task finishes, stops, pauses or fails. Later tasks need a new watch.</p>
                          : <p>This timed watch also covers later tasks in the workspace.</p>}
                        <p>The watch continues if you close this tab. You can stop it here. Check Alerts for each decision.</p>
                        <div className="kc-actions">
                          <label>Duration{" "}
                            <select value={scope} onChange={e => chooseDuration({ id: data.proposal!.id, value: e.target.value })}>
                              <option value="task" disabled={!data.proposal.can_finish}>Until this task finishes{!data.proposal.can_finish && " (no active task)"}</option>
                              {!data.proposal.until_completion && <>
                                <option value="15">15 minutes</option>
                                <option value="60">1 hour</option>
                                <option value="240">4 hours</option>
                              </>}
                            </select>
                          </label>
                          <Help label="Approval watches">Choose a task to stop at completion or a time to cover later tasks too. Earlier approvals stay in effect. A server restart ends all watches.</Help>
                          <button className="btn" disabled={watchBusy} onClick={() => changeWatch(data.proposal!.id)}>Dismiss</button>
                          <button className="btn primary" disabled={watchBusy || busy} onClick={() => changeWatch(data.proposal!.id, true)}>Confirm and start watch</button>
                        </div>
                      </section>
                    )}
                    {t.drafts.map((d) => {
                      const job = data.jobs.find((j) => j.draft.id === d.id);
                      return (
                        <div className="kc-card" key={d.id}>
                          <strong>{label(data, d.plan.target)}</strong>
                          <div className="small muted">
                            {promptFor(data, d.plan)}
                          </div>
                          <p className="kc-answer">{d.plan.message}</p>
                          {job ? (
                            <span>{job.detail}</span>
                          ) : (
                            <button
                              className="btn small"
                              onClick={() => {
                                setDraft(d);
                                go("Tasks");
                              }}
                            >
                              Review task
                            </button>
                          )}
                        </div>
                      );
                    })}
                  </div>
                ))}
                {pending && (
                  <div className="kc-turn">
                    <div className="row user">
                      <QuestionBubble text={pending.question} />
                    </div>
                    <Waiting at={pending.at} queued={pending.queued} />
                  </div>
                )}
              </div>
            </div>
            {(data.chat.length > 0 || pending) && (
              <JumpToLatest scroller={log} follow={follow} />
            )}
            <div className="composer-wrap">
              <ChatComposer input={input} value={question} setValue={setQuestion}
                label="Message KuruCho" placeholder={recording || "Message KuruCho…"}
                readOnly={!!recording} send={() => ask(question)} sendLabel="Send to KuruCho"
                sendDisabled={!question.trim() || sending}>
                <button
                  className={"icon-btn" + (recording ? " on" : "")}
                  disabled={
                    sending || (!!recording && recording !== "Listening…")
                  }
                  title={recording ? "Finish recording" : "Talk to KuruCho"}
                  aria-label={
                    recording ? "Finish recording" : "Start voice input"
                  }
                  onClick={() => (recording ? mic.current?.stop() : begin())}
                >
                  {recording ? <StopIcon /> : <Mic />}
                </button>
              </ChatComposer>
              {recording ? (
                <div className="composer-bar kc-between small muted">
                  <span role="status">{recording}</span>
                  <button className="link" onClick={() => {
                    mic.current?.cancel();
                    setRecording("");
                  }}>Cancel recording</button>
                </div>
              ) : (
                <>
                  <div className="composer-bar">
                    {!!data.signals.length && (
                      <button className="bar-btn icon" title="Prepare a task" aria-label="Prepare a task"
                        onClick={() => newTask(data.signals[0].id)}>
                        <Plus size={17} /><span className="kc-task-label">Task</span>
                      </button>
                    )}
                    <ChatMenus chat={models} engine={model} crew disabled={sending}
                      empty={data.settings.engine ? data.settings.engine + " · unavailable" : "Local commands"}
                      thinkingLevel={data.settings.thinking} plan={data.settings.plan_first}
                      save={change => {
                        if (change.default_engine !== undefined) {
                          if (change.default_engine !== data.settings.engine)
                            void updateChat(switchModel(change.default_engine));
                        } else if (change.approval_mode) {
                          void updateChat({ plan_first: change.approval_mode === "plan_first" });
                        } else {
                          void updateChat({ thinking: change.thinking });
                        }
                      }}
                    />
                  </div>
                  <ProjectAccess options={data.settings} patch={updateChat} compact
                    disabled={sending} modelAvailable={!!model} />
                </>
              )}
            </div>
          </div>
        )}
      </main>
      {panelOpen &&
        panel(
          <div
            className="kc-side"
            aria-label="KuruCho panel"
            role="region"
            tabIndex={-1}
            ref={side}
          >
            <div className="tabs" aria-label="KuruCho sections">
              {pages.map((p) => (
                <button
                  key={p}
                  className={page === p ? "on" : ""}
                  aria-current={page === p ? "page" : undefined}
                  onClick={() => go(p)}
                >
                  {p}
                  {p === "Alerts" && unread
                    ? " · " + unread
                    : p === "Tasks" && waiting
                      ? " · " + waiting
                      : ""}
                </button>
              ))}
              {narrow && (
                <button
                  className="icon-btn"
                  aria-label="Close side panel"
                  onClick={() => setPanelOpen(false)}
                >
                  <Close />
                </button>
              )}
            </div>
            {overlay && problem}
            {data && (
              <div className="panel-body" key={page + (draft?.id || "")}>
                {page === "Crew" && crew}
                {page === "Tasks" && (
                  <div className="kc-page">
                    {draft ? (
                      <Editor
                        data={data}
                        draft={draft}
                        change={setDraft}
                        confirm={confirm}
                        busy={busy}
                      />
                    ) : (
                      <>
                        <div className="kc-between">
                          <h2>Tasks</h2>
                          <button
                            className="btn"
                            disabled={!data.signals.length}
                            onClick={() => newTask(data.signals[0].id)}
                          >
                            New task
                          </button>
                        </div>
                        {!data.jobs.length && (
                          <p className="muted">
                            No tasks yet. Choose a workspace or agent and decide
                            when to send your instruction.
                          </p>
                        )}
                        {[...data.jobs].reverse().map((j) => {
                          const t = find(data, j.draft.plan.target);
                          return (
                            <div className="kc-card" key={j.draft.id}>
                              <div className="kc-between">
                                <strong>{t?.name || "Unavailable"}</strong>
                                <span className="kc-badge">{j.status}</span>
                              </div>
                              <div className="small muted">
                                {stamp(j.at)} · {promptFor(data, j.draft.plan)}
                              </div>
                              <p className="kc-answer">
                                {j.draft.plan.message}
                              </p>
                              <div className="kc-between">
                                <span
                                  className={
                                    j.status === "blocked" ? "error" : "muted"
                                  }
                                >
                                  {j.sent && t?.request === j.sent
                                    ? "Current status · " + t.state
                                    : j.detail}
                                </span>
                                {j.status === "waiting" ? (
                                  <button
                                    className="btn small"
                                    disabled={busy}
                                    onClick={() =>
                                      run(() =>
                                        api.del(root + "/jobs/" + j.draft.id),
                                      )
                                    }
                                  >
                                    Cancel task
                                  </button>
                                ) : (
                                  t && (
                                    <button
                                      className="link"
                                      onClick={() => visit(t.id)}
                                    >
                                      Open
                                    </button>
                                  )
                                )}
                              </div>
                            </div>
                          );
                        })}
                      </>
                    )}
                  </div>
                )}
                {page === "Alerts" && (
                  <div className="kc-page">
                    <div className="kc-between">
                      <h2>Alerts</h2>
                      {unread > 0 && (
                        <button
                          className="link"
                          onClick={() => run(() => api.post(root + "/seen"))}
                        >
                          Mark all read
                        </button>
                      )}
                    </div>
                    {!data.alerts.length && (
                      <p className="muted">
                        No alerts. I’ll flag approvals, errors, quiet runs and
                        replies here.
                      </p>
                    )}
                    {[...data.alerts].reverse().map((a, i) => (
                      <div className="kc-alert" key={i}>
                        <div>
                          <div className="small muted">
                            {stamp(a.at)}
                            {!a.read && <b> · New</b>}
                          </div>
                          {a.text}
                        </div>
                        {find(data, a.target) && (
                          <button
                            className="link"
                            onClick={() => visit(a.target)}
                          >
                            Open
                          </button>
                        )}
                      </div>
                    ))}
                  </div>
                )}
              </div>
            )}
          </div>,
        )}
    </>
  );
}

function Crew({
  data,
  visit,
  assign,
}: {
  data: Desk;
  visit: Visit;
  assign: Visit;
}) {
  const [filter, setFilter] = useState("");
  const visible = data.signals.filter((s) =>
    s.name.toLowerCase().includes(filter.toLowerCase()),
  );
  return (
    <div className="kc-crew">
      <h2>Crew status</h2>
      {data.signals.length > 6 && (
        <input
          type="search"
          placeholder="Find a workspace or agent"
          aria-label="Find a workspace or agent"
          value={filter}
          onChange={(e) => setFilter(e.target.value)}
        />
      )}
      {!visible.length && (
        <p className="muted">
          {data.signals.length
            ? "No match"
            : "Create a workspace or agent to see its status."}
        </p>
      )}
      {[false, true].map((agent) => {
        const items = visible.filter((s) => s.agent === agent);
        return (
          !!items.length && (
            <section key={String(agent)}>
              <h3>
                {agent ? "Agents" : "Workspaces"} <span>{items.length}</span>
              </h3>
              {items.map((s) => (
                <div key={s.id} className="kc-member">
                  <button
                    className="kc-target"
                    onClick={() => visit(s.id)}
                    title={"Open " + s.name + " · " + s.id}
                  >
                    <span
                      className={
                        "kc-dot " +
                        (s.state === "verified"
                          ? "pass"
                          : s.state === "working" && !s.quiet
                            ? "work"
                            : ["replied", "idle", "stopped", "paused"].includes(
                                  s.state,
                                )
                              ? ""
                              : "warn")
                      }
                    />
                    <span>
                      <strong>{s.name}</strong>
                      <span className="kc-line">
                        {s.quiet ? "No recent activity" : statusText(s)}
                        {s.total > 0 &&
                          " · " + (s.total - s.open) + "/" + s.total}
                      </span>
                      {!!s.last && <time>{stamp(s.last)}</time>}
                    </span>
                  </button>
                  <button
                    className="icon-btn"
                    title={"Assign to " + s.name}
                    aria-label={"Assign to " + s.name}
                    onClick={() => assign(s.id)}
                  >
                    <Plus />
                  </button>
                </div>
              ))}
            </section>
          )
        );
      })}
    </div>
  );
}

function choices(data: Desk) {
  return data.signals.map((s) => (
    <option key={s.id} value={s.id}>
      {s.name} · {s.agent ? "Agent" : "Workspace"}
      {data.signals.some((x) => x.name === s.name && x.id !== s.id)
        ? " · " + s.id
        : ""}
    </option>
  ));
}
function Editor({
  data,
  draft,
  change,
  confirm,
  busy,
}: {
  data: Desk;
  draft: Draft;
  change: (d?: Draft) => void;
  confirm: (d: Draft) => void;
  busy: boolean;
}) {
  const p = draft.plan;
  const target = find(data, p.target);
  const source = find(data, p.after);
  const changed =
    !target ||
    target.request !== draft.target_request ||
    (p.condition !== "now" && source?.request !== draft.request);
  const noRequest = p.condition !== "now" && !draft.request;
  const patch = (v: Partial<Plan>) => {
    const plan = { ...p, ...v };
    change({
      ...draft,
      plan,
      target_request: find(data, plan.target)?.request ?? 0,
      request: find(data, plan.after)?.request ?? 0,
    });
  };
  return (
    <div className="kc-form">
      <h2>Review task</h2>
      <label>
        Send to
        <select
          value={p.target}
          onChange={(e) => {
            const target = e.target.value;
            const after =
              data.settings.links.find((l) => l.project === target)?.needs ||
              "";
            patch({ target, after, condition: after ? "verified" : "now" });
          }}
        >
          {!target && <option value={p.target}>Unavailable</option>}
          {choices(data)}
        </select>
      </label>
      <label>
        When
        <select
          value={p.condition}
          onChange={(e) =>
            patch({
              condition: e.target.value as Plan["condition"],
              after: e.target.value === "now" ? "" : p.after || p.target,
            })
          }
        >
          <option value="now">Now</option>
          <option value="verified">After verification passes</option>
          <option value="reply">After a reply, even if unverified</option>
        </select>
      </label>
      {p.condition !== "now" && (
        <label>
          Wait for
          <select
            value={p.after}
            onChange={(e) => patch({ after: e.target.value })}
          >
            {!source && <option value={p.after}>Unavailable</option>}
            {choices(data)}
          </select>
          <span className="muted small">
            {!source?.request
              ? "Select a project with a current request."
              : "Latest request · " +
                statusText(source) +
                ". A new request will block this task."}
          </span>
        </label>
      )}
      <label>
        Instruction
        <textarea
          rows={5}
          value={p.message}
          onChange={(e) =>
            change({ ...draft, plan: { ...p, message: e.target.value } })
          }
          placeholder="Describe the work for this agent…"
        />
      </label>
      <div className="small muted">
        This sends the text above as your message. The target’s usual
        permissions and approvals apply.
      </div>
      {changed && (
        <div className="error">
          The request changed.{" "}
          <button className="link" onClick={() => patch({})}>
            Review current request
          </button>
        </div>
      )}
      <div className="kc-actions">
        <button
          className="btn primary"
          disabled={busy || changed || noRequest || !p.message.trim()}
          onClick={() => confirm(draft)}
        >
          {p.condition === "now" ? "Confirm and send" : "Confirm and queue"}
        </button>
        <button className="btn ghost" onClick={() => change(undefined)}>
          Cancel
        </button>
      </div>
    </div>
  );
}

export function KuruChoSettings({ speech }: { speech?: boolean }) {
  const [data, setData] = useState<Desk>();
  const [error, setError] = useState("");
  useEffect(() => {
    let active = true;
    api
      .get<Desk>(root)
      .then((desk) => {
        if (active) setData(desk);
      })
      .catch((e) => {
        if (active) setError(e.message);
      });
    return () => {
      active = false;
    };
  }, []);
  if (error)
    return (
      <p className="error" role="alert">
        {error}
      </p>
    );
  if (!data) return <p className="muted">Loading KuruCho settings…</p>;
  return <Preferences data={data} speech={speech} />;
}

function SourceReader({ sources }: { sources: UpdateSource[] }) {
  const [selected, setSelected] = useState("");
  const [item, setItem] = useState<{ at: number; text: string }>();
  const [error, setError] = useState("");
  const panel = useRef<HTMLSpanElement>(null);
  useEffect(() => {
    if (!selected) return;
    const controller = new AbortController();
    api.get<{ at: number; text: string }>(
      root + "/sources/" + selected,
      controller.signal,
    ).then((r) => {
      if (!controller.signal.aborted) setItem(r);
    }).catch((e) => {
      if (!controller.signal.aborted) setError((e as Error).message);
    });
    return () => controller.abort();
  }, [selected]);
  useLayoutEffect(() => {
    if (selected) panel.current?.scrollIntoView({ block: "nearest" });
  }, [selected, item, error]);
  return (
    <span className="kc-reader" ref={panel}>
      <select
        aria-label="Read a source"
        value={selected}
        onChange={(e) => {
          setSelected(e.target.value);
          setItem(undefined);
          setError("");
        }}
      >
        <option value="">Read a source…</option>
        {sources.map((s) => s.inspection?.references.map((r) => (
          <option key={s.id + "/" + r.seq} value={encodeURIComponent(s.id) + "/" + r.seq}>
            {s.name} #{r.seq} · {r.kind}
          </option>
        )))}
      </select>
      {selected && (
        <span aria-live="polite" className="kc-record" tabIndex={0}>
          {error || (item ? <><time>{stamp(item.at)}</time>{item.text}</> : "Loading source…")}
        </span>
      )}
    </span>
  );
}

function UpdateSources({ sources }: { sources: UpdateSource[] }) {
  const summary =
    sources.length === 1 ? sources[0].name : `${sources.length} chats`;
  const available = sources.some((s) => s.messages || s.checklist || s.inspection?.searched);
  const deep = sources.some((s) => s.inspection);
  const counts = sources.map(({ name, messages, checklist, inspection }) => {
    const recent = messages || checklist
      ? `${messages} message excerpt${messages === 1 ? "" : "s"} · ${checklist} checklist item${checklist === 1 ? "" : "s"}`
      : "No recent public messages or checklist items";
    if (!inspection) return `${name} · ${recent}`;
    const { searched, references, files } = inspection;
    const records = `${searched.toLocaleString()} record${searched === 1 ? "" : "s"} searched`;
    const fileCount = `${files} file excerpt${files === 1 ? "" : "s"}`;
    const excerpts = `${references.length} source${references.length === 1 ? "" : "s"}`;
    return `${name} · ${records}\n${excerpts} · ${fileCount}`;
  });
  return (
    <div className="kc-option kc-sources small muted">
      <div>
        {deep ? "Deep inspection ·" : available ? "Updates from" : "No updates from"} {summary}
      </div>
      <Help label={`updates from ${summary}`}>
        {counts.join("\n")}
        {sources.some((s) => s.inspection?.references.length) && (
          <SourceReader sources={sources} />
        )}
        {"\nEach chat still checks its own work."}
      </Help>
    </div>
  );
}

const switchModel = (engine: string) => ({
  engine, thinking: null, project_updates: false, project_history: false, delivered_files: false,
});

const permissions = [
  {
    key: "project_updates",
    label: "Read project updates",
    short: "Updates",
    shares: "recent public messages and checklist items",
    hint: "Name a chat or follow up about it. A quick check includes up to four messages and six checklist items per chat, from up to six chats. Turning this off also turns off deep inspection and file access.",
  },
  {
    key: "project_history",
    label: "Deep inspection",
    short: "Inspect",
    shares: "relevant excerpts from older public messages and project records",
    hint: "Ask what a project delivered or missed. KuruCho searches public chat, requirements, checklists and recorded checks. Each workspace still checks its own work. Turning this off also turns off file access.",
  },
  {
    key: "delivered_files",
    label: "Read delivered files",
    short: "Files",
    shares: "excerpts from delivered text files",
    hint: "During deep inspection, KuruCho can read up to two text files attached to a chat you name or follow up on. It reads current contents. It cannot browse folders, run tests or change files.",
  },
] as const;

function ProjectAccess({ options, patch, compact, disabled, modelAvailable }: {
  options: Options;
  patch: (change: Partial<Options>) => void;
  compact?: boolean;
  disabled?: boolean;
  modelAvailable: boolean;
}) {
  return (
    <section className={compact ? "kc-quick-access" : "kc-access"} aria-label="Project access">
      {permissions.map(({ key, label, short, hint, shares }, i) => {
        const previous = permissions[i - 1];
        const reason = !modelAvailable ? "Select a chat model first." :
          previous && !options[previous.key] ? "Enable “" + previous.label + "” first." :
          disabled ? "Wait for the current request to finish." : "";
        return (
          <div className="kc-option" key={key}>
            <label className="kc-check" title={reason || label}>
              <input type="checkbox" checked={options[key]} disabled={!!reason}
                aria-label={label}
                onChange={e => {
                  const checked = e.target.checked;
                  patch(key === "project_updates"
                    ? { project_updates: checked, project_history: false, delivered_files: false }
                    : key === "project_history"
                      ? { project_history: checked, delivered_files: false }
                      : { delivered_files: checked });
                }}
              />
              <span>{label}</span>
              {compact && <span className="kc-short">{short}</span>}
            </label>
            <Help label={label}>
              {reason && <strong>{reason} </strong>}
              {compact && <><strong>{label}. </strong>The selected model receives {shares}. </>}{hint}
            </Help>
            {!compact && <span className="small muted">
              The selected model receives {shares}.
              {i === 0 && " This can include other users’ projects. Hosted models receive the excerpts too. Changing the model turns off all three permissions."}
              {i === 2 && " Files can contain private information."}
            </span>}
          </div>
        );
      })}
    </section>
  );
}

function Preferences({ data, speech }: { data: Desk; speech?: boolean }) {
  const [busy, setBusy] = useState(false);
  const [saved, setSaved] = useState("");
  const [error, setError] = useState("");
  const [history, setHistory] = useState(!!data.chat.length || !!data.pending);
  const [generation, setGeneration] = useState(data.generation);
  const save = async (clear: boolean) => {
    if (busy) return;
    if (
      clear &&
      !(await confirmDialog({
        title: "Clear KuruCho chat history?",
        message:
          "This deletes your KuruCho conversation. Tasks and settings stay.",
        ok: "Delete chat",
        danger: true,
      }))
    )
      return;
    setBusy(true);
    setError("");
    setSaved("");
    try {
      if (clear) {
        const result = await api.del<{ generation: number }>(root + "/chat");
        setGeneration(result.generation);
        setHistory(false);
        setSaved("Chat history cleared.");
      } else {
        const result = await api.put<{ generation: number }>(root + "/settings", {
          settings: p,
          generation,
          destination: data.engines.find(e => e.kind === "chat" && e.id === p.engine)?.destination,
        });
        setGeneration(result.generation);
        setSaved("Settings saved.");
      }
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setBusy(false);
    }
  };
  const [p, set] = useState(data.settings);
  const patch = (v: Partial<Options>) => {
    setSaved("");
    set((prev) => ({ ...prev, ...v }));
  };
  const engines = (kind: string) =>
    data.engines
      .filter((e) => e.kind === kind)
      .map((e) => (
        <option value={e.id} key={e.id}>
          {engineName(e)}
        </option>
      ));
  return (
    <form
      className="kc-form kc-settings"
      onSubmit={(e) => {
        e.preventDefault();
        void save(false);
      }}
    >
      <h2>KuruCho</h2>
      {speech && !data.settings.stt && !saved && (
        <p className="kc-prompt" role="status">
          Select a speech input and save it before you start talking.
        </p>
      )}
      <div className="kc-option">
        <label htmlFor="kc-model">Chat model</label>
        <Help label="the chat model">
          Add a local or hosted model in Settings → Engines. You can also use
          your ChatGPT sign-in through Codex or choose Claude Code. Each
          workspace keeps its own completion check.
        </Help>
        <select
          id="kc-model"
          value={p.engine}
          onChange={e => patch(switchModel(e.target.value))}
        >
          <option value="">Local commands · no model</option>
          {p.engine &&
            !data.engines.some(
              (e) => e.kind === "chat" && e.id === p.engine,
            ) && (
              <option value={p.engine} disabled>
                {p.engine} · unavailable
              </option>
            )}
          {engines("chat")}
        </select>
        <span className="small muted">
          {p.engine
            ? "This model receives your KuruCho chat, instructions, notes, project links, crew names and status."
            : "Use simple commands for status and tasks. Select a model for conversation."}
        </span>
      </div>
      {p.engine && (
        <ProjectAccess options={p} patch={patch}
          modelAvailable={data.engines.some(e => e.kind === "chat" && e.id === p.engine)} />
      )}
      <label>
        Speech input
        <select value={p.stt} onChange={(e) => patch({ stt: e.target.value })}>
          <option value="">Off</option>
          <option disabled={!recognition} value="@browser">
            Browser speech recognition{!recognition ? " · unavailable" : ""}
          </option>
          {p.stt &&
            p.stt !== "@browser" &&
            !data.engines.some((e) => e.kind === "stt" && e.id === p.stt) && (
              <option value={p.stt} disabled>
                {p.stt} · unavailable
              </option>
            )}
          {engines("stt")}
        </select>
        <span className="small muted">
          {p.stt === "@browser"
            ? "Your browser may send audio to its speech service."
            : p.stt
              ? "KodoKuru sends recordings to this engine for transcription and keeps no audio."
              : "For a local speech server, add an stt engine under Settings → Engines → Advanced."}
          {p.stt &&
            " Tap the mic or use Alt + Shift + K. Spoken questions go directly to chat. Review tasks before sending."}
        </span>
      </label>
      <label className="kc-check">
        <input
          type="checkbox"
          checked={p.speak}
          onChange={(e) => patch({ speak: e.target.checked })}
        />
        Read replies aloud with a local device voice
      </label>
      <label>
        Instructions for the chat model
        <textarea
          rows={2}
          maxLength={4000}
          placeholder="Keep reports short. Flag blockers first."
          value={p.instructions}
          onChange={(e) => patch({ instructions: e.target.value })}
        />
      </label>
      <label>
        Project notes
        <textarea
          rows={3}
          maxLength={8000}
          placeholder="What should KuruCho remember?"
          value={p.memory}
          onChange={(e) => patch({ memory: e.target.value })}
        />
      </label>
      <div className="kc-option">
        <label htmlFor="kc-quiet">
          Workspace and agent inactivity alert (minutes)
        </label>
        <Help label="inactivity alerts">
          KuruCho alerts you when a running workspace or agent records no
          activity for this long. Each new event resets its timer. Idle chats
          and pending approvals are excluded.
        </Help>
        <input
          id="kc-quiet"
          type="number"
          min={1}
          max={1440}
          required
          value={p.quiet_minutes || ""}
          onChange={(e) => patch({ quiet_minutes: Number(e.target.value) })}
        />
      </div>
      <div>
        <strong>Project links</strong>
        <p className="small muted">
          Set a default dependency for a task. Links give no access to files.
        </p>
        {p.links.map((l, i) => {
          const update = (project: string, needs: string) =>
            patch({
              links: p.links.map((v, n) => (n === i ? { project, needs } : v)),
            });
          return (
            <div key={i} className="kc-link">
              <select
                aria-label="Project"
                value={l.project}
                onChange={(e) => update(e.target.value, l.needs)}
              >
                {!find(data, l.project) && (
                  <option value={l.project}>Unavailable</option>
                )}
                {choices(data)}
              </select>
              <span>depends on</span>
              <select
                aria-label="Dependency"
                value={l.needs}
                onChange={(e) => update(l.project, e.target.value)}
              >
                {!find(data, l.needs) && (
                  <option value={l.needs}>Unavailable</option>
                )}
                {choices(data)}
              </select>
              <button
                className="icon-btn"
                type="button"
                onClick={() =>
                  patch({ links: p.links.filter((_, n) => n !== i) })
                }
                aria-label="Remove link"
              >
                <Close />
              </button>
            </div>
          );
        })}
        <button
          className="btn small"
          type="button"
          disabled={data.signals.length < 2}
          onClick={() =>
            patch({
              links: [
                ...p.links,
                { project: data.signals[0].id, needs: data.signals[1].id },
              ],
            })
          }
        >
          Add link
        </button>
      </div>
      {history && (
        <div className="kc-clear">
          <button
            type="button"
            className="link danger"
            disabled={busy}
            onClick={() => void save(true)}
          >
            Clear chat history
          </button>
        </div>
      )}
      <div className="kc-save kc-actions">
        {data.pending && !saved && (
          <span className="small muted">
            Saving changes interrupts a pending reply. Your question stays in chat.
          </span>
        )}
        <button className="btn primary" disabled={busy} type="submit">
          Save settings
        </button>
        {error && (
          <span className="error" role="alert">
            {error}
          </span>
        )}
        {saved && (
          <span className="small muted" role="status">
            {saved}
          </span>
        )}
      </div>
    </form>
  );
}
