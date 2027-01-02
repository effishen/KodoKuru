import { useCallback, useEffect, useRef, useState } from "react";
import { api, live } from "./api";
import { earlierChatPages } from "./chatDisplay";
import type { EngineHealth, KEvent, WorkspaceDetail } from "./types";

export interface Stream {
  text: string;
  reasoning: string;
}

const DETAIL_EVENTS = new Set([
  "agent_created",
  "task_upsert",
  "run_state",
  "approval_requested",
  "approval_resolved",
  "env_state",
  "checklist",
  "skill_saved",
  "checkpoint",
  "rewind",
  "ledger_entry",
  "verification",
]);

const PAGE_SIZE = 80;
type HistoryPage = {
  requests: number;
  events: KEvent[];
  before: number | null;
  pending: KEvent[];
  attachments?: KEvent[];
};
type HistoryState = {
  events: KEvent[];
  ready: boolean;
  before: number | null;
  loadingOlder: boolean;
  olderError: boolean;
  syncError: boolean;
};
const initialHistory: HistoryState = {
  events: [], ready: false, before: null, loadingOlder: false,
  olderError: false, syncError: false,
};

// Live delivery can overlap either an initial snapshot or reconnect replay.
function mergeEvents(current: KEvent[], incoming: KEvent[]) {
  if (!incoming.length) return current;
  if (!current.length || current.at(-1)!.seq < incoming[0].seq) return [...current, ...incoming];
  if (incoming.at(-1)!.seq < current[0].seq) return [...incoming, ...current];
  const bySeq = new Map(current.map((e) => [e.seq, e]));
  for (const event of incoming) bySeq.set(event.seq, event);
  return Array.from(bySeq.values()).sort((a, b) => a.seq - b.seq);
}

// Earlier downloads can accompany the first reply on a page. A later
// history load can include the same events. Keep one copy per sequence.
function pageEvents(page: HistoryPage) {
  return mergeEvents(mergeEvents(page.attachments ?? [], page.events), page.pending);
}

// Keep the older-page boundary independent of live delivery. In particular,
// a pending approval outside the loaded window must not skip a whole page.
function openHistory(
  id: string,
  signal: AbortSignal,
  update: (f: (prev: HistoryState) => HistoryState) => void,
) {
  const path = `/workspaces/${id}/events?`;
  const chatPage = (range: string) => api.get<HistoryPage>(path + range + "&chat=true", signal);
  let before: number | null = null;
  let through: number | null = null;
  let loadingOlder = false;
  let syncing = false;
  let replay = false;

  const sync = async () => {
    if (signal.aborted) return;
    if (syncing) {
      replay = true;
      return;
    }
    syncing = true;
    update((prev) => prev.syncError ? { ...prev, syncError: false } : prev);
    try {
      do {
        replay = false;
        if (through === null) {
          const page = await chatPage("latest=true");
          if (signal.aborted) return;
          before = page.before;
          through = page.events.at(-1)?.seq ?? 0;
          const first = pageEvents(page);
          update((prev) => ({ ...prev, ready: true, before: page.before, events: mergeEvents(first, prev.events) }));
          // Show the answer immediately. If the newest request filled the
          // page, get the previous conversation without waiting for a scroll.
          if (page.requests < 2) void older();
        } else {
          const page = await api.get<{ events: KEvent[] }>(path + `after=${through}&limit=${PAGE_SIZE}`, signal);
          if (signal.aborted) return;
          if (page.events.length) {
            through = page.events.at(-1)!.seq;
            update((prev) => ({ ...prev, events: mergeEvents(prev.events, page.events) }));
            if (page.events.length === PAGE_SIZE) replay = true;
          }
        }
      } while (replay);
    } catch {
      if (!signal.aborted) update((prev) => ({ ...prev, syncError: true }));
    } finally {
      syncing = false;
    }
  };

  const older = async () => {
    if (loadingOlder || before === null || signal.aborted) return;
    loadingOlder = true;
    update((prev) => ({ ...prev, loadingOlder: true, olderError: false }));
    try {
      const pages = await earlierChatPages(before, cursor => chatPage(`before=${cursor}`));
      if (signal.aborted) return;
      const next = pages.at(-1)!.before;
      const earlier = pages.reverse().reduce<KEvent[]>((rows, page) => mergeEvents(rows, pageEvents(page)), []);
      before = next;
      update((prev) => ({
        ...prev, events: mergeEvents(earlier, prev.events),
        before: next, loadingOlder: false,
      }));
    } catch {
      if (!signal.aborted) update((prev) => ({ ...prev, loadingOlder: false, olderError: true }));
    } finally {
      loadingOlder = false;
    }
  };

  const receive = (event: KEvent) => {
    if (through !== null && event.seq <= through) return;
    update((prev) => ({ ...prev, events: mergeEvents(prev.events, [event]) }));
    // Do not advance past missing events, including those in a pending GET.
    if (through !== null && event.seq === through + 1 && !syncing) through = event.seq;
    else void sync();
  };
  return { sync, older, receive };
}

export type History = Omit<HistoryState, "events"> & {
  loadOlder: () => void;
  retry: () => void;
};

/** Everything about one open workspace, kept live over the WebSocket. */
export function useWorkspace(id: string | null) {
  const [detail, setDetail] = useState<WorkspaceDetail | null>(null);
  const [historyState, setHistory] = useState<HistoryState>(initialHistory);
  const feed = useRef<(ReturnType<typeof openHistory> & { refresh: () => void }) | null>(null);
  const [streams, setStreams] = useState<Record<string, Stream>>({});
  const [envLogs, setEnvLogs] = useState<Record<string, string[]>>({});
  /** Per agent: "waiting" (prompt being processed) or "generating". */
  const [phases, setPhases] = useState<Record<string, string>>({});
  const [error, setError] = useState<string | null>(null);
  const refresh = useCallback(() => feed.current?.refresh(), []);

  useEffect(() => {
    setDetail(null);
    setHistory(initialHistory);
    setStreams({});
    setEnvLogs({});
    setPhases({});
    setError(null);
    if (!id) return;
    const controller = new AbortController();
    const { signal } = controller;
    const history = openHistory(id, signal, setHistory);
    // Finish the first request even when the workspace is busy. Coalesce
    // changes during a slow request into one follow-up, not a series of aborts.
    let timer: number | undefined;
    let reading = false;
    let refreshAgain = false;
    const readDetail = async () => {
      if (reading) {
        refreshAgain = true;
        return;
      }
      reading = true;
      try {
        const value = await api.get<WorkspaceDetail>(`/workspaces/${id}`, signal);
        if (signal.aborted) return;
        setDetail(value);
        setError(null);
      } catch (e) {
        if (!signal.aborted) setError(String(e));
      } finally {
        reading = false;
        if (refreshAgain && !signal.aborted) {
          refreshAgain = false;
          refresh();
        }
      }
    };
    const refresh = () => {
      window.clearTimeout(timer);
      timer = window.setTimeout(readDetail, 120);
    };
    feed.current = { ...history, refresh };
    void history.sync();
    void readDetail();
    const unsubscribe = live.subscribe((m) => {
      if (m.live === "disconnected" || m.live === "resync") {
        setStreams({});
        setPhases({});
      }
      if (m.live === "connected" || m.live === "resync") {
        void history.sync();
        refresh();
        return;
      }
      if (m.live === "workspaces_changed") {
        // Ownership and pinned agent settings can change in another tab.
        refresh();
        return;
      }
      if (m.workspace_id !== id) return;
      if (m.live === "settings_changed") {
        refresh();
      } else if (m.live === "event") {
        const ev: KEvent = m.event;
        history.receive(ev);
        if ((ev.type === "assistant" || ev.type === "run_state") && ev.agent_id) {
          setStreams((s) => {
            if (!s[ev.agent_id!]) return s;
            const n = { ...s };
            delete n[ev.agent_id!];
            return n;
          });
        }
        if (ev.type === "env_state" && ["starting", "rebuilding", "removing", "removed"].includes(ev.state)) {
          setEnvLogs((logs) => {
            const next = { ...logs };
            delete next[ev.name];
            return next;
          });
        }
        if (DETAIL_EVENTS.has(ev.type)) refresh();
      } else if (m.live === "delta") {
        setStreams((s) => {
          const cur = s[m.agent_id] ?? { text: "", reasoning: "" };
          return {
            ...s,
            [m.agent_id]: { text: cur.text + (m.text ?? ""), reasoning: cur.reasoning + (m.reasoning ?? "") },
          };
        });
      } else if (m.live === "phase") {
        if (m.phase === "steering" || m.phase === "waiting") {
          // An interrupted request has no final Assistant event.
          setStreams((s) => {
            if (!s[m.agent_id]) return s;
            const next = { ...s };
            delete next[m.agent_id];
            return next;
          });
        }
        setPhases((p) => ({ ...p, [m.agent_id]: m.phase }));
      } else if (m.live === "env_log") {
        setEnvLogs((l) => ({ ...l, [m.name]: [...(l[m.name] ?? []), m.line].slice(-300) }));
      }
    });
    return () => {
      controller.abort();
      feed.current = null;
      window.clearTimeout(timer);
      unsubscribe();
    };
  }, [id]);

  const { events, ...state } = historyState;
  const history: History = {
    ...state,
    loadOlder: () => void feed.current?.older(),
    retry: () => void feed.current?.sync(),
  };
  return { detail: detail?.manifest.id === id ? detail : null, events, history, streams, envLogs, phases, error, refresh };
}

/** Engine health and lock state from the live socket. */
export function useGlobalLive(onLocked: () => void, onWorkspaces: () => void) {
  const [health, setHealth] = useState<EngineHealth[]>([]);
  const [connected, setConnected] = useState(live.connected);
  const [vmChecked, setVmChecked] = useState<boolean | null | undefined>(undefined);
  useEffect(() => {
    return live.subscribe((m) => {
      if (m.live === "vm_check" && m.result) setVmChecked(m.result.ok);
      else if (m.live === "hello") setHealth(m.health ?? []);
      else if (m.live === "engine_health") setHealth(m.health);
      else if (m.live === "engine_activity") {
        setHealth(list => list.map(h => h.id === m.id ? { ...h, busy: m.busy } : h));
      }
      else if (m.live === "lock" && m.locked) onLocked();
      else if (m.live === "workspaces_changed") onWorkspaces();
      else if (m.live === "connected") setConnected(true);
      else if (m.live === "disconnected") {
        setConnected(false);
        setHealth(list => list.map(h => ({ ...h, busy: 0 })));
      }
    });
  }, [onLocked, onWorkspaces]);
  return { health, setHealth, connected, vmChecked };
}
