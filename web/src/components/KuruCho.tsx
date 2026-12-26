import { useCallback, useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { api } from "../api";
import { Close, Gear, Plus, Send, StopIcon } from "./Icons";
import { listen, recognition } from "./KuruVoice";
import "./KuruCho.css";

type Signal = {
  id: string;
  name: string;
  agent: boolean;
  state: string;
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
type Turn = { at: number; question: string; answer: string; drafts: Draft[] };
type Options = {
  engine: string;
  stt: string;
  speak: boolean;
  instructions: string;
  memory: string;
  quiet_minutes: number;
  links: { project: string; needs: string }[];
};
type Desk = {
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
  engines: { id: string; kind: string; model: string }[];
};
type Page = "Chat" | "Crew" | "Tasks" | "Alerts" | "Settings";
const pages: Page[] = ["Chat", "Crew", "Tasks", "Alerts"];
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
export function KuruCho({ visit }: { visit: Visit }) {
  const [open, setOpen] = useState<"desk" | "voice" | null>(null);
  const [count, setCount] = useState(0);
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
        setOpen("voice");
      }
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, []);
  useEffect(() => {
    if (open) return;
    let active = true;
    const refresh = () => {
      if (!document.hidden)
        api
          .get<{ count: number }>(root + "/badge")
          .then((r) => {
            if (active) setCount(r.count);
          })
          .catch(() => {});
    };
    refresh();
    const timer = setInterval(refresh, 15000);
    document.addEventListener("visibilitychange", refresh);
    return () => {
      active = false;
      clearInterval(timer);
      document.removeEventListener("visibilitychange", refresh);
    };
  }, [open]);
  return (
    <div className="kc-launch">
      <button className="kc-open" onClick={() => setOpen("desk")}>
        <Mark />
        <span>KuruCho</span>
        {count > 0 && (
          <span className="kc-count" aria-label={count + " unread alerts"}>
            {count}
          </span>
        )}
      </button>
      <button
        className="icon-btn"
        title="Talk to KuruCho (Alt + Shift + K)"
        aria-label="Talk to KuruCho"
        onClick={() => setOpen("voice")}
      >
        <Mic />
      </button>
      {open &&
        createPortal(
          <Chief
            voice={open === "voice"}
            close={() => setOpen(null)}
            visit={(id) => {
              setOpen(null);
              visit(id);
            }}
          />,
          document.body,
        )}
    </div>
  );
}

function Chief({
  voice,
  close,
  visit,
}: {
  voice: boolean;
  close: () => void;
  visit: Visit;
}) {
  const modal = useRef<HTMLDialogElement>(null);
  const log = useRef<HTMLDivElement>(null);
  const input = useRef<HTMLTextAreaElement>(null);
  const [data, setData] = useState<Desk>();
  const [page, setPage] = useState<Page>("Chat");
  const [question, setQuestion] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [pending, setPending] = useState("");
  const [recording, setRecording] = useState("");
  const [speaking, setSpeaking] = useState(false);
  const [draft, setDraft] = useState<Draft>();
  const [erase, setErase] = useState(false);
  const serial = useRef(0);
  const mic = useRef<ReturnType<typeof listen>>();
  const auto = useRef(voice);
  const busyRef = useRef(false);
  const refresh = useCallback(async () => {
    const n = ++serial.current;
    const snapshot = await api.get<Desk>(root);
    if (n === serial.current) setData(snapshot);
  }, []);
  const run = async (action: () => Promise<void>) => {
    if (busyRef.current) return;
    setError("");
    setBusy(true);
    busyRef.current = true;
    try {
      await action();
      await refresh();
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setBusy(false);
      busyRef.current = false;
      setPending("");
    }
  };
  useEffect(() => {
    const el = modal.current!;
    el.showModal();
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
    return () => {
      active = false;
      serial.current++;
      clearTimeout(start);
      clearInterval(timer);
      el.close();
      mic.current?.cancel();
      window.speechSynthesis?.cancel();
    };
  }, [refresh]);
  const speak = (text: string) => {
    if (!modal.current?.open) return;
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
    if (!text.trim() || busyRef.current) return;
    setPending(text);
    setQuestion("");
    setPage("Chat");
    void run(async () => {
      try {
        const r = await api.post<{ answer: string }>(root + "/chat", {
          text,
          briefing,
        });
        if (data?.settings.speak) speak(r.answer);
      } catch (e) {
        setQuestion(text);
        throw e;
      }
    });
  };
  const begin = () => {
    if (!data || busyRef.current) return;
    if (!data.settings.stt) {
      setPage("Settings");
      setError("Select a speech input and save it before you start talking.");
      return;
    }
    setPage("Chat");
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
  useEffect(() => {
    if (!data || !auto.current) return;
    auto.current = false;
    begin();
  }, [data]);
  useEffect(() => {
    if (log.current) log.current.scrollTop = log.current.scrollHeight;
    if (page === "Chat" && !busy && !recording && window.innerWidth > 660)
      input.current?.focus();
  }, [data?.chat.length, pending, page, busy, recording]);
  const go = (to: Page) => {
    mic.current?.cancel();
    setRecording("");
    setError("");
    setErase(false);
    setPage(to);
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
  const waiting = data?.jobs.filter((j) => j.status === "waiting").length || 0;
  const crew = data && <Crew data={data} visit={visit} assign={newTask} />;
  return (
    <dialog
      ref={modal}
      className="kc-dialog"
      aria-label="KuruCho"
      onKeyDown={(e) => e.stopPropagation()}
      onCancel={(e) => {
        e.preventDefault();
        close();
      }}
    >
      <header className="kc-header">
        <div className="kc-brand">
          <Mark size={29} />
          <b>KuruCho</b>
          <span>Crew Chief</span>
        </div>
        <div className="kc-actions">
          {speaking && (
            <button
              className="btn small"
              onClick={() => {
                speechSynthesis.cancel();
                setSpeaking(false);
              }}
            >
              Stop voice
            </button>
          )}
          <button
            className={"icon-btn" + (page === "Settings" ? " on" : "")}
            onClick={() => go("Settings")}
            title="KuruCho settings"
            aria-label="KuruCho settings"
          >
            <Gear size={18} />
          </button>
          <button
            className="icon-btn"
            onClick={close}
            aria-label="Close KuruCho"
          >
            <Close size={18} />
          </button>
        </div>
      </header>
      <nav className="kc-nav" aria-label="KuruCho sections">
        {pages.map((p) => (
          <button
            key={p}
            aria-current={page === p ? "page" : undefined}
            className={"kc-tab-" + p}
            onClick={() => go(p)}
          >
            {p}
            {p === "Alerts" && unread > 0
              ? " · " + unread
              : p === "Tasks" && waiting > 0
                ? " · " + waiting
                : ""}
          </button>
        ))}
      </nav>
      {error && (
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
      )}
      {!data ? (
        <div className="kc-page">{!error && "Checking status…"}</div>
      ) : (
        <div
          className={"kc-shell" + (page === "Crew" ? " kc-mobile-crew" : "")}
        >
          <div className="kc-primary">
            {page === "Chat" && (
              <>
                <div className="kc-log" ref={log} role="log">
                  {!data.chat.length && !pending && (
                    <div className="kc-empty">
                      <Mark size={46} />
                      <h2>What’s happening across the crew?</h2>
                      <p>
                        I can check progress, flag problems and prepare a task
                        for your review.
                      </p>
                      <div className="kc-actions">
                        <button
                          className="btn"
                          onClick={() => ask("Give me a crew briefing", true)}
                        >
                          Get a briefing
                        </button>
                        {data.signals.length > 0 && (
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
                      <div className="kc-user">{t.question}</div>
                      <div className="kc-by">
                        <Mark size={18} />
                        <b>KuruCho</b>
                        <time>{stamp(t.at)}</time>
                      </div>
                      <div className="kc-answer">{t.answer}</div>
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
                      <div className="kc-user">{pending}</div>
                      <span className="muted">Checking with KuruCho…</span>
                    </div>
                  )}
                </div>
                <div className="kc-compose">
                  <div className="kc-entry">
                    <textarea
                      ref={input}
                      aria-label="Message KuruCho"
                      rows={2}
                      value={question}
                      placeholder={
                        recording ||
                        "Ask about a project, or tell an agent what to do…"
                      }
                      readOnly={!!recording}
                      onChange={(e) => setQuestion(e.target.value)}
                      onKeyDown={(e) => {
                        if (
                          e.key === "Enter" &&
                          !e.shiftKey &&
                          !e.nativeEvent.isComposing
                        ) {
                          e.preventDefault();
                          ask(question);
                        }
                      }}
                    />
                    <div className="kc-actions">
                      <button
                        className={"icon-btn" + (recording ? " on" : "")}
                        disabled={
                          busy || (!!recording && recording !== "Listening…")
                        }
                        title={
                          recording ? "Finish recording" : "Talk to KuruCho"
                        }
                        aria-label={
                          recording ? "Finish recording" : "Start voice input"
                        }
                        onClick={() =>
                          recording ? mic.current?.stop() : begin()
                        }
                      >
                        {recording ? <StopIcon /> : <Mic />}
                      </button>
                      <button
                        className="btn primary"
                        aria-label="Send to KuruCho"
                        disabled={!question.trim() || busy || !!recording}
                        onClick={() => ask(question)}
                      >
                        <Send size={18} />
                      </button>
                    </div>
                  </div>
                  <div className="kc-between small muted">
                    {recording ? (
                      <>
                        <span role="status">{recording}</span>
                        <button
                          className="link"
                          onClick={() => {
                            mic.current?.cancel();
                            setRecording("");
                          }}
                        >
                          Cancel recording
                        </button>
                      </>
                    ) : (
                      <>
                        <button className="link" onClick={() => go("Settings")}>
                          {data.settings.engine || "Local commands"}
                        </button>
                        <span>Tasks need your confirmation</span>
                      </>
                    )}
                  </div>
                </div>
              </>
            )}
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
                          <p className="kc-answer">{j.draft.plan.message}</p>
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
                      <button className="link" onClick={() => visit(a.target)}>
                        Open
                      </button>
                    )}
                  </div>
                ))}
              </div>
            )}
            {page === "Settings" && (
              <div className="kc-page">
                <Preferences
                  data={data}
                  busy={busy}
                  save={(p) =>
                    run(async () => {
                      await api.put(root + "/settings", p);
                      go("Chat");
                    })
                  }
                />
                {!!data.chat.length && (
                  <div className="kc-actions kc-clear">
                    {erase ? (
                      <>
                        <span>Delete this chat? Tasks and settings stay.</span>
                        <button
                          className="btn small"
                          onClick={() => setErase(false)}
                        >
                          Keep
                        </button>
                        <button
                          className="link danger"
                          disabled={busy}
                          onClick={() =>
                            run(async () => {
                              await api.del(root + "/chat");
                              setErase(false);
                            })
                          }
                        >
                          Delete chat
                        </button>
                      </>
                    ) : (
                      <button
                        className="link danger"
                        onClick={() => setErase(true)}
                      >
                        Clear chat history
                      </button>
                    )}
                  </div>
                )}
              </div>
            )}
          </div>
          {page !== "Crew" && crew}
        </div>
      )}
    </dialog>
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
    <aside className="kc-crew">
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
                        {s.quiet
                          ? "No recent activity"
                          : s.state === "replied"
                            ? "Replied · unverified"
                            : s.state}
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
    </aside>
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
              : "Request #" +
                source.request +
                " · " +
                source.state +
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

function Preferences({
  data,
  busy,
  save,
}: {
  data: Desk;
  busy: boolean;
  save: (p: Options) => void;
}) {
  const [p, set] = useState(data.settings);
  const patch = (v: Partial<Options>) => set((prev) => ({ ...prev, ...v }));
  const engines = (kind: string) =>
    data.engines
      .filter((e) => e.kind === kind)
      .map((e) => (
        <option value={e.id} key={e.id}>
          {e.id}
          {e.model ? " · " + e.model : ""}
        </option>
      ));
  return (
    <form
      className="kc-form"
      onSubmit={(e) => {
        e.preventDefault();
        save(p);
      }}
    >
      <h2>KuruCho settings</h2>
      <label>
        Chat model
        <select
          value={p.engine}
          onChange={(e) => patch({ engine: e.target.value })}
        >
          <option value="">Local commands · no model</option>
          {engines("chat")}
        </select>
        <span className="small muted">
          {p.engine
            ? "The selected API model gets your question, recent KuruCho chat, notes, project links, names and status. Workspace files and transcripts stay out."
            : "Ask for status or say “Tell [name] to [task]”. Choose an API model for free-form requests."}
        </span>
      </label>
      <label>
        Speech input
        <select value={p.stt} onChange={(e) => patch({ stt: e.target.value })}>
          <option value="">Off</option>
          <option disabled={!recognition} value="@browser">
            Browser speech recognition{!recognition ? " · unavailable" : ""}
          </option>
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
      <label>
        Alert after this many minutes without activity
        <input
          type="number"
          min={1}
          max={1440}
          required
          value={p.quiet_minutes || ""}
          onChange={(e) => patch({ quiet_minutes: Number(e.target.value) })}
        />
      </label>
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
      <div className="kc-save">
        <button className="btn primary" disabled={busy} type="submit">
          Save settings
        </button>
      </div>
    </form>
  );
}
