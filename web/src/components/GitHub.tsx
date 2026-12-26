import { useEffect, useState } from "react";
import { api } from "../api";
import { confirmDialog } from "./Dialog";
import { Field, Check } from "./Field";

type Choice = { id: string; name: string; agent: boolean; readers: string[] };
type Connection = {
  revision: string;
  workspace: string;
  name: string | null;
  repository: string;
  account: string;
  private: boolean;
  write: boolean;
  merge: boolean;
  active: boolean;
  editable: boolean;
};
type Inventory = { choices: Choice[]; connections: Connection[] };
type Probe = { branch: string; account: string; repository: string };

const empty = { workspace: "", repository: "", token: "", write: false, merge: false, revision: "" };

// Accept the address copied from GitHub's Code button or just owner/name.
// The server accepts only owner/name and never follows a supplied URL.
function repoName(input: string) {
  const trimmed = input.trim();
  if (!/^(https:\/\/github\.com\/|git@github\.com:)/i.test(trimmed)) return trimmed.replace(/\/$/, "");
  return trimmed.replace(/^(https:\/\/github\.com\/|git@github\.com:)/i, "").replace(/\/$/, "").replace(/\.git$/i, "");
}

function access(c: Connection) {
  if (c.merge) return "Ask to write and merge";
  return c.write ? "Ask to write" : "Read only";
}

export function GitHub() {
  const [inventory, setInventory] = useState<Inventory | null>(null);
  const [form, setForm] = useState(empty);
  const [busy, setBusy] = useState("");
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const choices = inventory?.choices ?? [];
  const links = inventory?.connections ?? [];
  const selected = choices.find((w) => w.id === form.workspace);
  const editing = links.find((c) => c.revision === form.revision);
  const repository = repoName(form.repository);
  const hasToken = !!(editing?.account || form.token.trim());

  const refresh = async () => {
    const data = await api.get<Inventory>("/github");
    setInventory(data);
  };

  const perform = async (key: string, task: () => Promise<void>) => {
    setBusy(key);
    setError("");
    setNotice("");
    try {
      await task();
    } catch (e: any) {
      setError(e.message || "Could not complete the GitHub request.");
    } finally {
      setBusy("");
    }
  };

  useEffect(() => {
    void perform("refresh", refresh);
  }, []);

  const edit = (c?: Connection) => {
    setNotice("");
    setError("");
    setForm(c ? {
      workspace: c.workspace, repository: c.repository, revision: c.revision,
      token: "", write: c.write, merge: c.merge,
    } : empty);
  };

  const save = async () => {
    if (busy || !selected || !repository || (form.write && !hasToken)) return;
    const payload = { ...form, repository, token: form.token.trim(), merge: form.write && form.merge };
    setForm({ ...form, token: "" });
    await perform("connect", async () => {
      const result = await api.put<Probe>("/github", payload);
      setForm(empty);
      setNotice(`Connected ${repository} to ${selected.name}. Default branch is ${result.branch}.`);
      await refresh();
    });
  };

  const test = (c: Connection) => perform(c.revision, async () => {
    const result = await api.post<Probe>(`/github/${c.revision}/test`);
    setNotice(`Read access verified for ${result.repository} (${result.branch})${result.account ? " as " + result.account : ""}. No changes sent.`);
  });

  const remove = async (c: Connection) => {
    if (!(await confirmDialog({
      title: `Disconnect ${c.repository}?`,
      message: `Remove access for ${c.name ?? "this workspace"} and forget its saved credential. Existing chats and files stay. Revoke the token separately on GitHub if you no longer need it.`,
      ok: "Disconnect",
      danger: true,
    }))) return;
    await perform(c.revision, async () => {
      await api.del(`/github/${c.revision}`);
      if (form.revision === c.revision) setForm(empty);
      setNotice(`Disconnected ${c.repository}.`);
      await refresh();
    });
  };

  return (
    <section className="github-settings" aria-label="GitHub connections">
      <div className="github-head">
        <h2>GitHub</h2>
        <button className="btn ghost small" disabled={!!busy} onClick={() => {
          setForm(empty);
          void perform("refresh", refresh);
        }}>Refresh</button>
      </div>
      <p className="muted">
        Connect a repository to one workspace or General Agent. Ask about files,
        issues, pull requests and workflow runs in chat. No VM or Git install is needed.
      </p>
      {busy === "refresh" && <p role="status">Loading connections…</p>}
      {notice && <p className="ok" role="status">{notice}</p>}
      {error && <p className="error" role="alert">{error}</p>}
      {links.map((c) => (
        <div key={c.revision} className="github-link">
          <div>
            <a href={`https://github.com/${c.repository}`} target="_blank" rel="noreferrer">
              <b>{c.repository}</b>
            </a>
            <div>{c.name ?? "Workspace unavailable"} · {access(c)}</div>
            <div className="small muted">
              {c.private ? "Private" : "Public"} · {c.account ? `@${c.account}` : "No token"}
              {!c.active && <span className="error"> · Inactive</span>}
            </div>
          </div>
          <div className="row-actions">
            {c.active && <button className="btn small ghost" disabled={!!busy} onClick={() => test(c)}>
              {busy === c.revision ? "Working…" : "Test"}
            </button>}
            {c.editable && <button className="btn small ghost" disabled={!!busy} onClick={() => {
              edit(c);
              document.getElementById("github-editor")?.scrollIntoView({ block: "nearest" });
            }}>{c.active ? "Edit" : "Reconnect"}</button>}
            <button className="btn small danger" disabled={!!busy} onClick={() => remove(c)}>Disconnect</button>
          </div>
        </div>
      ))}
      {inventory && !choices.length && (
        <p>Create an admin-owned workspace or activate a General Agent to connect a repository.</p>
      )}
      {choices.length > 0 && (
        <fieldset id="github-editor" className="form" disabled={!!busy}>
          <legend>{editing ? "Edit connection" : "Connect a repository"}</legend>
          <div className="github-pair">
            <Field label="Workspace or General Agent">
              <select value={form.workspace} disabled={!!editing}
                onChange={(e) => setForm({ ...empty, workspace: e.target.value })}>
                <option value="">Select a workspace</option>
                {choices.map((w) => <option key={w.id} value={w.id}>
                  {w.name}{w.agent ? " · General Agent" : ""} · {w.id}
                </option>)}
              </select>
            </Field>
            <Field label="Repository">
              <input value={form.repository} disabled={!!editing} autoCapitalize="none" spellCheck={false}
                placeholder="owner/name or GitHub URL"
                onChange={(e) => setForm({ ...form, repository: e.target.value })} />
            </Field>
          </div>
          <Field label="Fine-grained token" hint="Only this server uses the token. KodoKuru encrypts it in the vault. Never paste a token in chat.">
            <input type="password" value={form.token} autoComplete="new-password" spellCheck={false}
              placeholder={editing?.account ? "Leave blank to keep the saved token" : "Optional for public read access"}
              onChange={(e) => setForm({ ...form, token: e.target.value })} />
          </Field>
          <details>
            <summary>How to get a token</summary>
            <ol>
              <li><a href="https://github.com/settings/personal-access-tokens/new" target="_blank" rel="noreferrer">Create a fine-grained token on GitHub</a>. Set an expiry date and choose the repository owner.</li>
              <li>Choose <b>Only select repositories</b> and select this repository.</li>
              <li>Give <b>Contents</b> read access. Add read access to <b>Issues</b>, <b>Pull requests</b> or <b>Actions</b> if you need them.</li>
              <li>For changes, give write access only to the features you use. Publishing and merging need Contents write access. Opening a pull request needs Pull requests write access.</li>
              <li>Generate the token and paste it in the field above.</li>
            </ol>
          </details>
          <Check label="Allow requests to write to GitHub"
            hint="The agent can ask to publish selected text files on a kodokuru/ branch, open an issue or pull request, and post a comment. Each request needs an admin's approval."
            checked={form.write} onChange={(write) => setForm({ ...form, write, merge: write && form.merge })} />
          {form.write && <Check label="Also allow requests to merge pull requests"
            hint="An admin must approve the exact pull request from a kodokuru/ branch into the default branch. GitHub branch rules still apply."
            checked={form.merge} onChange={(merge) => setForm({ ...form, merge })} />}
          {form.write && !hasToken && <span className="error small">Add a token to request writes.</span>}
          <div className="github-note small">
            The selected model can receive repository data. Anyone who can read this
            workspace can see its chat and imported files. An admin must approve
            each import and each GitHub change.
            {!!selected?.readers.length && <div><b>Other workspaces with read access</b> · {selected.readers.join(", ")}</div>}
          </div>
          <div className="row-actions">
            <button className="btn primary" onClick={save}
              disabled={!selected || !repository || (form.write && !hasToken)}>
              {busy === "connect" ? "Checking…" : editing ? "Test and save" : "Test and connect"}
            </button>
            {editing && <button className="btn ghost" onClick={() => edit()}>Cancel</button>}
          </div>
        </fieldset>
      )}
      {!!links.length && <p className="muted small">
        Try asking “List my connected repositories and show the latest open pull requests.”
        Test checks read access only. To remove a token from GitHub, open{" "}
        <a href="https://github.com/settings/personal-access-tokens" target="_blank" rel="noreferrer">your token settings</a>.
      </p>}
    </section>
  );
}
