import type { KEvent } from "./types";

export type ChatDisplay = "compact" | "detailed";

// Inspect one agent's visible history. The words alone cannot tell us whether
// an engine sent an update or combined its explanation and answer.
export function chatProgress(events: KEvent[], active: boolean) {
  const updates = new Set<number>();
  let lastText: number | undefined;
  let tools = false;
  let retry = false;
  let preview: number | undefined;

  for (const e of events) {
    if (e.type === "message" && e.from.kind === "harness") {
      // A check can request another answer. Keep the first one until it arrives.
      retry = true;
    } else if (
      e.type === "message" || e.type === "verification" || e.type === "time_taken" ||
      e.type === "shutdown" || e.type === "rewind" ||
      (e.type === "run_state" && ["idle", "stopped", "paused", "error", "locked"].includes(e.state.state))
    ) {
      // Leave the last text visible if the request ended without a separate answer.
      lastText = preview = undefined;
      tools = retry = false;
    } else if (e.type === "assistant") {
      if (e.content.trim()) {
        if (lastText !== undefined && (tools || retry)) updates.add(lastText);
        lastText = e.cut_off ? undefined : e.seq;
        tools = retry = false;
        preview = undefined;
      }
      // Engines can send the call together with the text or in the next event.
      if (e.tool_calls.length) {
        tools = true;
        preview ??= lastText;
      }
    } else if (e.type === "notice" && e.level === "progress" && !e.link) {
      preview = e.seq;
    }
  }
  if (active && tools && lastText !== undefined) updates.add(lastText);
  return { updates, preview: active ? preview : undefined };
}
