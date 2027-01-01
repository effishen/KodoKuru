import assert from "node:assert/strict";
import { test } from "node:test";
import { chatProgress } from "./src/chatDisplay.ts";

const text = (seq, content, count = 0) => ({
  type: "assistant", seq, content,
  tool_calls: Array.from({ length: count }, (_, i) => ({ id: seq + "-" + i })),
});
const state = state => ({ type: "run_state", state: { state } });
const user = { type: "message", from: { kind: "user" } };
const check = { type: "message", from: { kind: "harness" } };
const progress = { type: "notice", seq: 4, level: "progress", text: "Reading the rules" };

test("three progress messages stay with 35 calls and the final reply stays visible", () => {
  const events = [user, text(1, "First", 16), text(2, "Second", 15), text(3, "Third", 4)];
  assert.deepEqual(chatProgress(events, true), { updates: new Set([1, 2, 3]), preview: 3 });
  const result = chatProgress([...events, text(5, "The walkthrough"), state("idle")], false);
  assert.deepEqual(result, { updates: new Set([1, 2, 3]), preview: undefined });
});

test("group separate tool events and preserve the full local reply in any language", () => {
  const events = [text(1, "調べます"), text(2, "", 1), text(3, "", 1)];
  assert.deepEqual(chatProgress(events, true), { updates: new Set([1]), preview: 1 });
  const answer = text(5, "I'll check. Here is the complete answer.");
  assert.deepEqual([...chatProgress([...events, answer], false).updates], [1]);
  assert.equal(chatProgress([answer], false).updates.size, 0);
});

test("wait for a replacement before folding a response after a check", () => {
  const tentative = [user, text(1, "Progress", 1), text(2, "First result"), check];
  assert.deepEqual([...chatProgress(tentative, true).updates], [1]);
  const next = [...tentative, text(3, "Which file?"), { type: "verification", status: "needs_input" }];
  assert.deepEqual([...chatProgress([...next, user, text(6, "Here.")], false).updates], [1, 2]);
});

test("leave the last text visible on interruption and keep requests separate", () => {
  const events = [user, text(1, "Start", 1), text(2, "Last update", 1)];
  assert.deepEqual([...chatProgress(events, false).updates], [1]);
  for (const boundary of [
    state("stopped"), state("error"), state("paused"), state("locked"), state("idle"),
    user, { type: "message", from: { kind: "workspace" } }, { type: "time_taken" },
    { type: "shutdown" }, { type: "rewind" }, { type: "verification", status: "needs_input" },
  ]) {
    const result = chatProgress([...events, boundary, text(8, "Later", 1)], true);
    assert.deepEqual(result, { updates: new Set([1, 8]), preview: 8 });
  }
});

test("keep partial answers and questions separate from tool activity", () => {
  const part = { ...text(2, "Part one"), cut_off: { reason: "length", dropped_calls: [] } };
  const events = [text(1, "Start", 1), part, check, text(3, "Part two"), text(4, "Which file?")];
  assert.deepEqual([...chatProgress(events, false).updates], [1]);
});

test("preview the newest progress across waits and tool-only events", () => {
  const events = [text(1, "First", 1), state("waiting_approval"), state("running"), progress, text(5, "", 1)];
  assert.equal(chatProgress(events, true).preview, 4);
  assert.equal(chatProgress([...events, text(6, "Answer")], true).preview, undefined);
  assert.equal(chatProgress(events, false).preview, undefined);
});
