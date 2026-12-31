import assert from "node:assert/strict";
import { beforeEach, test } from "node:test";
import { ChatDrafts } from "./src/drafts.ts";

class TabStorage {
  getItem(key) { return this[key] ?? null; }
  setItem(key, value) { this[key] = value; }
  removeItem(key) { delete this[key]; }
}

beforeEach(() => {
  Object.defineProperty(globalThis, "sessionStorage", { configurable: true, value: new TabStorage() });
});

const open = () => new ChatDrafts("server", "alice");
const done = { path: "notes.txt", total: 5, loaded: 5, state: "done", mtime: 17 };
const pending = { path: done.path, total: 5, loaded: 2, state: "uploading" };

test("each account, server, workspace and KuruCho has its own draft", () => {
  const drafts = open();
  const a = drafts.get("a");
  a.setText("  first\nline 🐾  ");
  a.progress(done);
  drafts.get().setText("ask KuruCho");
  const reload = open();
  assert.deepEqual(reload.get("a").snapshot(), a.snapshot());
  assert.equal(reload.get().snapshot().text, "ask KuruCho");
  for (const d of [reload.get("b"), new ChatDrafts("server", "bob").get("a"), new ChatDrafts("other", "alice").get("a")]) {
    assert.equal(d.snapshot().text, "");
    assert.deepEqual(d.snapshot().attachments, []);
  }
});

test("the upload finishes in its own draft even after the composer closes", () => {
  const drafts = open();
  const a = drafts.get("a");
  let updates = 0;
  const close = a.subscribe(() => updates++);
  a.progress(pending);
  close();
  assert.equal(open().get("a").snapshot().attachments[0].state, "error");
  const b = drafts.get("b");
  b.setText("new chat");
  a.progress(done);
  assert.equal(updates, 1);
  assert.deepEqual(drafts.get("a").snapshot().attachments, [done]);
  assert.deepEqual(open().get("a").snapshot().attachments, [done]);
  assert.deepEqual(b.snapshot().attachments, []);
  a.remove(done);
  assert.deepEqual(open().get("a").snapshot().attachments, []);
});

test("a failed send keeps the draft and a late success keeps subsequent edits", () => {
  const draft = open().get("a");
  draft.setText("first");
  draft.progress(done);
  draft.update({ sending: true });
  draft.update({ sending: false, error: "failed" });
  const restored = open().get("a").snapshot();
  assert.equal(restored.text, "first");
  assert.deepEqual(restored.attachments, [done]);
  assert.equal(restored.sending, false);
  assert.equal(restored.error, null);
  const second = { ...done, path: "notes (2).txt" };
  draft.update({ sending: true });
  draft.setText("second");
  draft.progress(second);
  draft.sent("first", [done]);
  assert.equal(open().get("a").snapshot().text, "second");
  assert.deepEqual(open().get("a").snapshot().attachments, [second]);
  draft.sent("second", [second]);
  assert.deepEqual(Object.keys(sessionStorage), []);
});

test("logout and workspace deletion discard late callbacks and unopened drafts", () => {
  const a = open().get("a");
  a.setText("not reopened after refresh");
  const drafts = open();
  const b = drafts.get("b");
  b.progress(pending);
  drafts.delete("b");
  b.progress(done);
  assert.deepEqual(open().get("b").snapshot().attachments, []);
  const chief = drafts.get();
  chief.setText("pending");
  sessionStorage.setItem("other-setting", "keep");
  drafts.clear();
  chief.setText("late response");
  assert.deepEqual(Object.keys(sessionStorage), ["other-setting"]);
});

test("storage failures keep a usable in-memory draft and discard stale data", () => {
  const drafts = open();
  const a = drafts.get("a");
  a.setText("old");
  const [key] = Object.keys(sessionStorage);
  sessionStorage.setItem(key, "{");
  assert.equal(open().get("a").snapshot().text, "");
  sessionStorage.setItem = () => { throw Error("quota"); };
  a.setText("new");
  a.progress(done);
  assert.equal(drafts.get("a").snapshot().text, "new");
  assert.deepEqual(drafts.get("a").snapshot().attachments, [done]);
  assert.equal(a.snapshot().memoryOnly, true);
  assert.equal(sessionStorage.getItem(key), null);
});
