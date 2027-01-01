import type { KEvent } from "./types";

export type ChatDisplay = "compact" | "detailed";

// Inspect one agent's visible history. Use events, not the wording of a reply.
export function chatProgress(events: KEvent[], active: boolean) {
  const updates = new Set<number>();
  const live = new Set<number>();
  let working = active;
  let lastText: number | undefined;
  let continued = false;

  for (const e of events) {
    if (e.type === "run_state" && ["running", "waiting_engine", "waiting_approval"].includes(e.state.state)) {
      // A live event can arrive before the workspace refresh.
      working = true;
    } else if (e.type === "message" && e.from.kind === "harness") {
      // A check can request another answer. Wait for it before folding the first.
      continued = true;
    } else if (
      e.type === "message" || e.type === "verification" || e.type === "time_taken" ||
      e.type === "shutdown" || e.type === "rewind" || e.type === "run_state"
    ) {
      live.clear();
      working = active;
      lastText = undefined;
      continued = false;
    } else if (e.type === "assistant") {
      if (e.content.trim()) {
        // Leave the last text visible if the agent stops without a separate answer.
        if (lastText !== undefined && continued) updates.add(lastText);
        lastText = e.cut_off ? undefined : e.seq;
        continued = false;
        if (working) live.add(e.seq);
      } else if (working && e.reasoning?.trim()) {
        live.add(e.seq);
      }
      // Engines can send a call with the text or in the next event.
      if (e.tool_calls.length) continued = true;
    } else if (working && e.type === "notice" && e.level === "progress" && !e.link) {
      live.add(e.seq);
    }
  }
  // The current request stays readable through tool calls and completion checks.
  for (const seq of live) updates.delete(seq);
  return { updates, live };
}
