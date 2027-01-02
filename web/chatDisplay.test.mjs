import assert from "node:assert/strict";
import { test } from "node:test";
import { chatProgress, earlierChatPages } from "./src/chatDisplay.ts";

test("one read crosses tool-only pages and stops at an earlier request", async () => {
  const calls = [];
  const pages = await earlierChatPages(500, async before => {
    calls.push(before);
    return { before: before - 100, requests: before === 300 ? 1 : 0 };
  });
  assert.deepEqual(calls, [500, 400, 300]);
  assert.equal(pages.at(-1).before, 200);
  const end = await earlierChatPages(200, async () => ({ before: null, requests: 0 }));
  assert.equal(end.length, 1);
});

test("limit each history read and reject a stalled cursor or failed page", async () => {
  const pages = await earlierChatPages(100, async before => ({ before: before - 1, requests: 0 }));
  assert.equal(pages.length, 4);
  await assert.rejects(earlierChatPages(80, async before => ({ before, requests: 0 })), /cursor/);
  await assert.rejects(earlierChatPages(80, async before => {
    if (before < 80) throw new Error("offline");
    return { before: 50, requests: 0 };
  }), /offline/);
});

const text = (seq, content, count = 0) => ({
  type: "assistant", seq, content,
  tool_calls: Array.from({ length: count }, (_, i) => ({ id: seq + "-" + i })),
});
const state = state => ({ type: "run_state", state: { state } });
const user = { type: "message", from: { kind: "user" } };
const check = { type: "message", from: { kind: "harness" } };
const progress = { type: "notice", seq: 4, level: "progress", text: "Reading the rules" };

test("show all three updates during 35 calls and fold them at completion", () => {
  const events = [user, text(1, "First", 16), text(2, "Second", 15), text(3, "Third", 4)];
  assert.deepEqual(chatProgress(events, true), { updates: new Set(), live: new Set([1, 2, 3]) });
  const draft = [...events, text(5, "The walkthrough")];
  assert.equal(chatProgress(draft, true).updates.size, 0);
  for (const end of [{ type: "verification" }, { type: "time_taken" }, state("idle")]) {
    // The workspace detail can still say "running" after the answer arrives.
    assert.deepEqual(chatProgress([...draft, end], true), {
      updates: new Set([1, 2, 3]), live: new Set(),
    });
  }
});

test("group separate tool events and preserve the full local reply in any language", () => {
  const events = [text(1, "調べます"), text(2, "", 1), text(3, "", 1)];
  assert.deepEqual(chatProgress(events, true), { updates: new Set(), live: new Set([1]) });
  const answer = text(5, "I'll check. Here is the complete answer.");
  assert.deepEqual([...chatProgress([...events, answer], false).updates], [1]);
  assert.equal(chatProgress([answer], false).updates.size, 0);
});

test("wait for a replacement before folding a response after a check", () => {
  const tentative = [user, text(1, "Progress", 1), text(2, "First result"), check];
  assert.deepEqual(chatProgress(tentative, true), { updates: new Set(), live: new Set([1, 2]) });
  const retry = [...tentative, text(5, "Another check", 1)];
  assert.deepEqual(chatProgress(retry, true), { updates: new Set(), live: new Set([1, 2, 5]) });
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
    assert.deepEqual(result, { updates: new Set([1]), live: new Set([8]) });
  }
});

test("keep partial answers and questions separate from tool activity", () => {
  const part = { ...text(2, "Part one"), cut_off: { reason: "length", dropped_calls: [] } };
  const events = [text(1, "Start", 1), part, check, text(3, "Part two"), text(4, "Which file?")];
  assert.deepEqual([...chatProgress(events, false).updates], [1]);
});

test("show engine thinking and progress through waits, with tools kept separate", () => {
  const thinking = { ...text(1, ""), reasoning: "Checking the rules" };
  const events = [user, state("running"), thinking, text(2, "First", 1), state("waiting_approval"),
    progress, text(5, "", 1), state("waiting_engine")];
  // A live state event can precede the workspace refresh.
  assert.deepEqual(chatProgress(events, false), { updates: new Set(), live: new Set([1, 2, 4]) });
  const end = [...events, text(6, "Answer"), state("idle")];
  assert.deepEqual(chatProgress(end, false), { updates: new Set([2]), live: new Set() });
  const next = [...end, user, state("running"), text(8, "Next", 1)];
  assert.deepEqual(chatProgress(next, true), { updates: new Set([2]), live: new Set([8]) });
});

test("a partial answer stays visible during continuation and after the final reply", () => {
  const partial = { ...text(2, "Partial answer"), cut_off: { reason: "length", dropped_calls: [] } };
  const events = [user, text(1, "Check", 1), partial, check];
  assert.deepEqual(chatProgress(events, true), { updates: new Set(), live: new Set([1, 2]) });
  assert.deepEqual([...chatProgress([...events, text(3, "End"), state("idle")], false).updates], [1]);
});
