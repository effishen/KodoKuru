import type { UploadProgress } from "./upload";

interface DraftState {
  text: string;
  attachments: UploadProgress[];
  sending: boolean;
  error: string | null;
  memoryOnly: boolean;
}

function restore(key: string): DraftState {
  const empty: DraftState = { text: "", attachments: [], sending: false, error: null, memoryOnly: false };
  try {
    const raw = sessionStorage.getItem(key);
    if (!raw) return empty;
    const saved = JSON.parse(raw);
    if (typeof saved?.text !== "string" || !Array.isArray(saved.attachments)) return empty;
    const attachments: UploadProgress[] = [];
    for (const file of saved.attachments) {
      if (typeof file?.path !== "string" || !file.path || !Number.isSafeInteger(file.total) || file.total < 0)
        continue;
      const { path, total, mtime } = file;
      // A reload interrupts the transfer. Only a server receipt marks a file ready.
      attachments.push(Number.isSafeInteger(mtime)
        ? { path, total, loaded: total, mtime, state: "done" }
        : { path, total, loaded: 0, state: "error", error: "Upload incomplete" });
    }
    return { ...empty, text: saved.text, attachments };
  } catch {
    return empty;
  }
}

// The tab owns the draft. A chat only subscribes while it is on screen.
export class ChatDraft {
  private key: string;
  private state: DraftState;
  private listeners = new Set<() => void>();
  active = true;

  constructor(key: string) {
    this.key = key;
    this.state = restore(key);
  }

  snapshot = () => this.state;
  subscribe = (notify: () => void) => {
    this.listeners.add(notify);
    return () => this.listeners.delete(notify);
  };

  private save() {
    const { text, attachments } = this.state;
    try {
      if (text || attachments.length) {
        sessionStorage.setItem(this.key, JSON.stringify({
          text,
          attachments: attachments.map(({ path, total, mtime }) => ({ path, total, mtime })),
        }));
      } else {
        sessionStorage.removeItem(this.key);
      }
      return true;
    } catch {
      // Do not restore an older draft if the new one exceeded the quota.
      try { sessionStorage.removeItem(this.key); } catch { /* Storage is disabled. */ }
      return false;
    }
  }

  update(change: Partial<DraftState>, persist = true) {
    if (!this.active) return;
    this.state = { ...this.state, ...change };
    if (persist && (change.text !== undefined || change.attachments)) {
      this.state.memoryOnly = !this.save();
    }
    this.listeners.forEach(notify => notify());
  }

  setText = (value: string | ((old: string) => string)) => {
    this.update({ text: typeof value === "function" ? value(this.state.text) : value });
  };

  progress = (file: UploadProgress) => {
    const attachments = this.state.attachments.slice();
    const index = attachments.findIndex(f => f.path === file.path);
    if (index < 0) attachments.push(file);
    else attachments[index] = file;
    this.update({ attachments }, index < 0 || file.state !== "uploading");
  };

  remove(file: UploadProgress) {
    this.update({ attachments: this.state.attachments.filter(f => f !== file), error: null });
  }

  sent(text: string, files: UploadProgress[]) {
    // A slow response must leave any new edits and uploads alone.
    this.update({
      text: this.state.text === text ? "" : this.state.text,
      attachments: this.state.attachments.filter(f => !files.includes(f)),
      sending: false,
      error: null,
    });
  }

  discard() {
    this.update({ text: "", attachments: [] });
    this.active = false;
  }
}

export class ChatDrafts {
  private prefix: string;
  private chats = new Map<string, ChatDraft>();

  constructor(instance: string, user: string) {
    this.prefix = "kk.draft." + JSON.stringify([instance, user]) + ".";
  }

  get(workspace = "") {
    let draft = this.chats.get(workspace);
    if (!draft) {
      draft = new ChatDraft(this.prefix + workspace);
      this.chats.set(workspace, draft);
    }
    return draft;
  }

  delete(workspace: string) {
    this.get(workspace).discard();
    this.chats.delete(workspace);
  }

  clear() {
    this.chats.forEach(draft => draft.discard());
    this.chats.clear();
    // Include chats that have not been opened since the last reload.
    try {
      for (const key of Object.keys(sessionStorage)) {
        if (key.startsWith(this.prefix)) sessionStorage.removeItem(key);
      }
    } catch { /* Storage is disabled. */ }
  }
}
