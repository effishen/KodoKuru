import { useCallback, useEffect, useRef, useState } from "react";
import { api, live } from "./api";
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

/** Everything about one open workspace, kept live over the WebSocket. */
export function useWorkspace(id: string | null) {
  const [detail, setDetail] = useState<WorkspaceDetail | null>(null);
  const [events, setEvents] = useState<KEvent[]>([]);
  const [streams, setStreams] = useState<Record<string, Stream>>({});
  const [envLogs, setEnvLogs] = useState<Record<string, string[]>>({});
  /** Per agent: "waiting" (prompt being processed) or "generating". */
  const [phases, setPhases] = useState<Record<string, string>>({});
  const [error, setError] = useState<string | null>(null);
  const lastSeq = useRef(0);
  const timer = useRef<number | null>(null);
  // Late responses from a different workspace must never enter this chat.
  const generation = useRef(0);
  const latestDetail = useRef(0);

  const refresh = useCallback(() => {
    if (!id) return;
    if (timer.current) window.clearTimeout(timer.current);
    const request = generation.current;
    const detailRequest = ++latestDetail.current;
    timer.current = window.setTimeout(() => {
      api
        .get<WorkspaceDetail>(`/workspaces/${id}`)
        .then((value) => {
          if (request === generation.current && detailRequest === latestDetail.current) setDetail(value);
        })
        .catch((e) => {
          if (request === generation.current && detailRequest === latestDetail.current) setError(String(e.message ?? e));
        });
    }, 120);
  }, [id]);

  const catchUp = useCallback(async () => {
    if (!id) return;
    const request = generation.current;
    const r = await api.get<{ events: KEvent[] }>(`/workspaces/${id}/events?after=${lastSeq.current}&limit=20000`);
    if (request !== generation.current) return;
    if (r.events.length) {
      lastSeq.current = Math.max(lastSeq.current, r.events[r.events.length - 1].seq);
      setEvents((prev) => {
        const known = new Set(prev.map((e) => e.seq));
        return [...prev, ...r.events.filter((e) => !known.has(e.seq))];
      });
    }
  }, [id]);

  useEffect(() => {
    setDetail(null);
    setEvents([]);
    setStreams({});
    setEnvLogs({});
    setPhases({});
    setError(null);
    lastSeq.current = 0;
    if (!id) return;
    refresh();
    const request = generation.current;
    catchUp().catch((e) => {
      if (request === generation.current) setError(String(e.message ?? e));
    });
    const unsubscribe = live.subscribe((m) => {
      if (m.live === "connected" || m.live === "resync") {
        catchUp().catch(() => {});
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
        if (ev.seq <= lastSeq.current) return;
        lastSeq.current = ev.seq;
        setEvents((prev) => [...prev, ev]);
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
      generation.current++;
      if (timer.current) window.clearTimeout(timer.current);
      unsubscribe();
    };
  }, [id, refresh, catchUp]);

  return { detail: detail?.manifest.id === id ? detail : null, events, streams, envLogs, phases, error, refresh };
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
      else if (m.live === "lock" && m.locked) onLocked();
      else if (m.live === "workspaces_changed") onWorkspaces();
      else if (m.live === "connected") setConnected(true);
      else if (m.live === "disconnected") setConnected(false);
    });
  }, [onLocked, onWorkspaces]);
  return { health, setHealth, connected, vmChecked };
}
