import { useEffect, useState } from "react";
import { api } from "../api";
import { confirmDialog } from "./Dialog";
import { Field } from "./Field";

type Choice = { id: string; name: string; agent: boolean; readers: string[]; binding: string };
type Grant = {
  revision: string;
  workspace: string;
  name: string | null;
  repository: string;
  repo_id: number;
  private: boolean;
  write: boolean;
  merge: boolean;
  active: boolean;
};
type Kind = "app" | "token" | "public";
type Connection = {
  revision: string;
  kind: Kind;
  account: string;
  client_id: string;
  mine: boolean;
  here: boolean;
  grants: Grant[];
};
type Inventory = { choices: Choice[]; connections: Connection[] };
type Repo = { id: number; name: string; private: boolean; archived: boolean };
type Connected = { revision: string; account: string };
type Login = { id: string; code: string; interval: number; expires_in: number };
type Selection = { workspace: string; binding: string; write: boolean; merge: boolean };
const methods = { app: "GitHub App", token: "Fine-grained token", public: "Public read only" };
const register = "https://github.com/settings/apps/new?public=false&webhook_active=false&contents=read&url=https%3A%2F%2Fgithub.com%2Feffishen%2FKodoKuru";

// Accept the address copied from GitHub's Code button or just owner/name.
// The server accepts only owner/name and never follows a supplied URL.
function repoName(input: string) {
  const trimmed = input.trim();
  if (!/^(https:\/\/github\.com\/|git@github\.com:)/i.test(trimmed)) return trimmed.replace(/\/$/, "");
  return trimmed.replace(/^(https:\/\/github\.com\/|git@github\.com:)/i, "").replace(/\/$/, "").replace(/\.git$/i, "");
}

function accountName(c: Connection) {
  return c.account ? "@" + c.account : "Public repositories";
}

function SignIn({ previous, client, onConnected, onClose }: {
  previous?: Connection;
  client: string;
  onConnected: (result: Connected) => void;
  onClose: () => void;
}) {
  const [kind, setKind] = useState<Kind>(previous?.kind ?? "app");
  const [clientId, setClientId] = useState(previous?.client_id ?? client);
  const [token, setToken] = useState("");
  const [login, setLogin] = useState<Login | null>(null);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const revision = previous?.revision ?? "";

  useEffect(() => {
    if (!login) return;
    let stopped = false;
    let timer = 0;
    const path = "/github/device/" + login.id;
    const poll = async () => {
      try {
        const result = await api.post<Connected | { interval: number }>(path);
        if (stopped) return;
        if ("interval" in result) timer = window.setTimeout(poll, result.interval * 1000);
        else {
          stopped = true;
          setLogin(null);
          onConnected(result);
        }
      } catch (e) {
        if (stopped) return;
        setLogin(null);
        setError(String(e));
      }
    };
    timer = window.setTimeout(poll, login.interval * 1000);
    return () => {
      window.clearTimeout(timer);
      if (!stopped) void api.del(path).catch(() => {});
      stopped = true;
    };
  }, [login]);

  const start = async () => {
    setError("");
    setBusy(true);
    setToken("");
    try {
      if (kind === "app") {
        setLogin(await api.post<Login>("/github/device", { client_id: clientId.trim(), revision }));
      } else {
        const result = await api.put<Connected>("/github", {
          token: kind === "token" ? token.trim() : "", public: kind === "public", revision,
        });
        onConnected(result);
      }
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <fieldset className="github-connect" disabled={busy}>
      <legend>{previous ? "Reconnect " + accountName(previous) : "Connect GitHub"}</legend>
      {login ? (
        <div className="github-note">
          <b>Enter this code on GitHub</b>
          <code className="github-code">{login.code}</code>
          <a className="btn primary" href="https://github.com/login/device" target="_blank" rel="noreferrer">Open GitHub</a>
          <p role="status">Waiting for you to authorize the app. This code expires in {Math.ceil(login.expires_in / 60)} minutes.</p>
          <span className="small muted">Check the app name. Use only the code shown here. Keep this tab open.</span>
        </div>
      ) : (
        <>
          {!previous && <div className="github-methods" role="group" aria-label="Connection method">
            {(["app", "token", "public"] as Kind[]).map((method) => (
              <button key={method} className="btn small" aria-pressed={kind === method}
                onClick={() => { setKind(method); setToken(""); setError(""); }}>{methods[method]}</button>
            ))}
          </div>}
          {kind === "app" && (
            <>
              <details open={!previous && !client}>
                <summary>Set up your GitHub App once</summary>
                <ol>
                  <li><a href={register} target="_blank" rel="noreferrer">Create a private GitHub App</a>. Give it a unique name and enable <b>Device Flow</b>. Leave webhooks off.</li>
                  <li>Start with read access to Contents. Add Issues, Pull requests or Actions as needed.</li>
                  <li>Choose <b>Install App</b> on GitHub and select the repositories. Copy the app’s public client ID from General.</li>
                </ol>
              </details>
              <Field label="GitHub App client ID">
                <input autoComplete="off" value={clientId} readOnly={!!previous}
                  onChange={(e) => setClientId(e.target.value)} placeholder="Client ID" />
              </Field>
              <div className="small muted">Keep your client secret and private key out of this form.</div>
            </>
          )}
          {kind === "token" && (
            <>
              <div><a href="https://github.com/settings/personal-access-tokens/new" target="_blank" rel="noreferrer">Create a fine-grained token</a> with access to selected repositories. Give it at least read access to Contents.</div>
              <Field label="Fine-grained personal access token">
                <input type="password" autoComplete="new-password" value={token} placeholder="github_pat_…"
                  onChange={(e) => setToken(e.target.value)} />
              </Field>
            </>
          )}
          {kind === "public" && <div>Read public repositories without a GitHub account. GitHub applies a lower request limit.</div>}
          <div className="small muted">{previous
            ? "Use the same account. Review inactive assignments again after moving to a new host."
            : "No workspace gets access until you choose a repository and save its assignments."}</div>
        </>
      )}
      {error && <div className="error" role="alert">{error}</div>}
      <div className="row-actions">
        {!login && <button className="btn primary" disabled={busy || (kind === "app" && !clientId.trim()) || (kind === "token" && !token.trim())}
          onClick={start}>{busy ? "Connecting…" : kind === "app" ? "Continue with GitHub" : "Connect"}</button>}
        <button className="btn ghost" onClick={onClose}>Cancel</button>
      </div>
    </fieldset>
  );
}

function selections(choices: Choice[], existing: Grant[]): Selection[] {
  return choices.flatMap((w) => {
    const g = existing.find((g) => g.active && g.workspace === w.id);
    return g ? [{ workspace: w.id, binding: w.binding, write: g.write, merge: g.merge }] : [];
  });
}

function WorkspaceAccess({ c, choices, name, repo, onSaved }: {
  c: Connection;
  choices: Choice[];
  name: string;
  repo?: Repo;
  onSaved: (revision: string, notice: string) => void;
}) {
  const existing = c.grants.filter((g) => g.repository.toLowerCase() === name.toLowerCase());
  const [selected, setSelected] = useState(() => selections(choices, existing));
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const available = c.kind !== "app" || !!repo;
  const assign = (w: Choice, enabled: boolean, write = false, merge = false) => {
    const rest = selected.filter((item) => item.workspace !== w.id);
    setSelected(enabled ? [...rest, { workspace: w.id, binding: w.binding, write, merge: write && merge }] : rest);
  };

  const save = async (items: Selection[]) => {
    const removed = existing.filter((g) => !items.some((a) => a.workspace === g.workspace));
    if (removed.length && !(await confirmDialog({
      title: "Remove repository access?",
      message: "Remove " + name + " from " + removed.map((g) => g.name ?? g.workspace).join(", ") + "? Existing chats and files stay.",
      ok: "Remove access", danger: true,
    }))) return;
    setError("");
    setBusy(true);
    try {
      const result = await api.put<{ revision: string }>("/github/" + c.revision + "/access", {
        repository: name, repo_id: items.length ? repo?.id ?? existing[0]?.repo_id ?? 0 : existing[0]?.repo_id,
        workspaces: items,
      });
      onSaved(result.revision, items.length ? "Saved access to " + name + "." : "Removed access to " + name + ".");
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="github-assign">
      <div><b>Workspace access</b> · {name}</div>
      {repo?.archived && <div className="muted small">This repository is archived. Clear write permissions to save.</div>}
      {!available && <div className="error">Select this repository on GitHub and refresh the repository list, or remove access below.</div>}
      {existing.some((g) => !g.active) && <div className="github-note">Inactive assignments are unchecked. Review them before saving.</div>}
      {!choices.length && <div className="muted">Create an admin workspace or activate a General Agent to assign access.</div>}
      {choices.map((w) => {
        const item = selected.find((s) => s.workspace === w.id);
        return (
          <div className="github-choice" key={w.id}>
            <label className="check"><input type="checkbox" checked={!!item} disabled={busy || !available}
              onChange={(e) => assign(w, e.target.checked)} />{w.name}{w.agent ? " · General Agent" : ""}</label>
            {item && <div className="github-rights">
              {c.kind !== "public" && <>
                <label className="check"><input type="checkbox" checked={item.write} disabled={busy || !available || (repo?.archived && !item.write)}
                  onChange={(e) => assign(w, true, e.target.checked)} />Request writes</label>
                <label className="check"><input type="checkbox" checked={item.merge} disabled={busy || !available || !item.write}
                  onChange={(e) => assign(w, true, true, e.target.checked)} />Request merges</label>
              </>}
              {!item.write && <span className="small muted">Read only</span>}
              {!!w.readers.length && <div className="small github-note">Other workspaces that can read these chats and files · {w.readers.join(", ")}</div>}
            </div>}
          </div>
        );
      })}
      <p className="small muted">The selected model can see repository content. An admin must approve each import and each change in chat.</p>
      {error && <p role="alert" className="error">{error}</p>}
      <div className="row-actions">
        <button className="btn primary" disabled={busy || !available || !selected.length}
          onClick={() => save(selected)}>{busy ? "Saving…" : "Save access"}</button>
        {!!existing.length && <button className="btn ghost danger" disabled={busy} onClick={() => save([])}>Remove all access to this repository</button>}
      </div>
    </div>
  );
}

function RepositoryPicker({ c, choices, initial, onSaved, onClose }: {
  c: Connection;
  choices: Choice[];
  initial: string;
  onSaved: (revision: string, notice: string) => void;
  onClose: () => void;
}) {
  const [repos, setRepos] = useState<Repo[]>([]);
  const [name, setName] = useState(initial);
  const [filter, setFilter] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(c.kind !== "public");
  const [reload, setReload] = useState(0);
  useEffect(() => {
    if (c.kind === "public") return;
    let cancelled = false;
    setBusy(true);
    setError("");
    api.get<{ repositories: Repo[] }>("/github/" + c.revision + "/repositories").then((result) => {
      if (!cancelled) setRepos(result.repositories);
    }).catch((e) => {
      if (!cancelled) { setRepos([]); setError(String(e)); }
    }).finally(() => { if (!cancelled) setBusy(false); });
    return () => { cancelled = true; };
  }, [c.revision, reload]);
  const repository = repoName(name);
  const repo = repos.find((r) => r.name.toLowerCase() === repository.toLowerCase());
  const byName = new Map(repos.map((r) => [r.name, r]));
  const options = Array.from(new Set([...byName.keys(), ...c.grants.map((g) => g.repository)]));
  const visible = options.filter((s) => s === repository || s.toLowerCase().includes(filter.trim().toLowerCase()));

  return (
    <fieldset className="github-connect">
      <legend>Manage access · {accountName(c)}</legend>
      {c.kind !== "public" && (
        <div className="github-head">
          {c.kind === "app" ? <a href="https://github.com/settings/installations" target="_blank" rel="noreferrer">Choose repositories on GitHub</a>
            : <a href="https://github.com/settings/personal-access-tokens" target="_blank" rel="noreferrer">Manage token on GitHub</a>}
          <button className="btn small ghost" disabled={busy} onClick={() => setReload(reload + 1)}>{busy ? "Loading…" : "Refresh repositories"}</button>
        </div>
      )}
      {error && <div role="alert" className="error">{error}</div>}
      {!busy && !error && !repos.length && c.kind === "app" &&
        <p>Install the app on the GitHub account that owns the repositories. Select repositories there, then refresh.</p>}
      {!!options.length && <div className="github-pair">
        {options.length > 10 && <Field label="Filter repositories"><input value={filter} onChange={(e) => setFilter(e.target.value)} placeholder="Search by owner or name" /></Field>}
        <Field label="Repository"><select value={repo?.name ?? (options.includes(repository) ? repository : "")} onChange={(e) => setName(e.target.value)}>
          <option value="">Choose a repository</option>
          {visible.map((s) => <option key={s} value={s}>{s}{byName.get(s)?.private ? " · Private" : ""}</option>)}
        </select></Field>
      </div>}
      {c.kind !== "app" && <Field label={options.length ? "Or enter a repository" : "Repository"}>
        <input autoComplete="off" value={name} placeholder="owner/name or GitHub URL" onChange={(e) => setName(e.target.value)} />
      </Field>}
      {/^[^/\s]+\/[^/\s]+$/.test(repository) && <WorkspaceAccess key={repository.toLowerCase()}
        c={c} choices={choices} name={repository} repo={repo} onSaved={onSaved} />}
      <div className="row-actions"><button className="btn ghost" onClick={onClose}>Close</button></div>
    </fieldset>
  );
}

export function GitHub() {
  const [inventory, setInventory] = useState<Inventory | null>(null);
  const [connect, setConnect] = useState<Connection | null | undefined>(undefined);
  const [editor, setEditor] = useState({ revision: "", name: "" });
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [busy, setBusy] = useState("");
  const connections = inventory?.connections ?? [];
  const editing = connections.find((c) => c.revision === editor.revision);
  const clear = () => { setError(""); setNotice(""); };
  const close = () => { setConnect(undefined); setEditor({ revision: "", name: "" }); };
  const refresh = async () => {
    setBusy("refresh");
    setError("");
    try {
      setInventory(await api.get<Inventory>("/github"));
    } catch (e) {
      setInventory(null);
      setError(String(e));
    } finally {
      setBusy("");
    }
  };
  useEffect(() => { void refresh(); }, []);

  const saved = (revision: string, message: string) => {
    setConnect(undefined);
    setEditor({ revision, name: "" });
    setNotice(message);
    void refresh();
  };
  const manage = (c: Connection, name = "") => {
    clear();
    setConnect(undefined);
    setEditor({ revision: c.revision, name });
  };
  const test = async (c: Connection) => {
    clear();
    setBusy(c.revision);
    try {
      const result = await api.post<{ checked: number }>("/github/" + c.revision + "/test");
      setNotice(result.checked ? "Read access verified for " + result.checked + " active assignments." : "Account verified. No active assignments.");
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy("");
    }
  };
  const remove = async (c: Connection) => {
    if (!(await confirmDialog({
      title: "Disconnect " + accountName(c) + "?",
      message: "Forget this connection and remove all " + c.grants.length + " assignments. Chats and files stay. Revoke authorization separately on GitHub.",
      ok: "Disconnect", danger: true,
    }))) return;
    close();
    clear();
    setBusy(c.revision);
    try {
      await api.del("/github/" + c.revision);
      setNotice("Disconnected " + accountName(c) + ".");
      await refresh();
    } catch (e) {
      setBusy("");
      setError(String(e));
    }
  };
  const inForm = connect !== undefined || !!editing;

  return (
    <section className="github-settings" aria-label="GitHub connections">
      <div className="github-head">
        <h2>GitHub</h2>
        <div className="row-actions">
          <button className="btn ghost small" disabled={!!busy || inForm} onClick={() => { clear(); void refresh(); }}>Refresh</button>
          <button className="btn primary" disabled={!!busy || inForm || !inventory} onClick={() => { clear(); setConnect(null); }}>Connect GitHub</button>
        </div>
      </div>
      <p className="muted">Connect an account once. Choose a repository, then select the workspaces that can use it.</p>
      {busy === "refresh" && <p role="status">Loading connections…</p>}
      {notice && <p role="status" className="ok">{notice}</p>}
      {error && <p role="alert" className="error">{error}</p>}
      {connect !== undefined && <SignIn previous={connect ?? undefined}
        client={connections.find((c) => c.mine && c.client_id)?.client_id ?? ""}
        onConnected={(result) => saved(result.revision, connect ? "Reconnected. Review assignments below." : "Connected. No workspaces assigned yet.")}
        onClose={close} />}
      {editing && <RepositoryPicker key={editing.revision} c={editing} choices={inventory?.choices ?? []}
        initial={editor.name} onSaved={saved} onClose={close} />}
      {connections.map((c) => (
        <div className="github-account" key={c.revision}>
          <div className="github-head">
            <div>
              <b>{accountName(c)}</b> · {methods[c.kind]}
              <div className="small muted">{c.grants.length ? c.grants.length + (c.grants.length === 1 ? " assignment" : " assignments") : "No workspaces assigned"}
                {!c.mine && " · Connected by another admin"}
                {!c.here && " · Reconnect on this host"}</div>
            </div>
            <div className="row-actions">
              {c.mine && c.here && <>
                <button className="btn small" disabled={!!busy || inForm} onClick={() => manage(c)}>Manage access</button>
                {(c.kind !== "public" || c.grants.length > 0) &&
                  <button className="btn ghost small" disabled={!!busy || inForm} onClick={() => test(c)}>{busy === c.revision ? "Checking…" : "Test"}</button>}
              </>}
              {c.mine && (c.kind !== "public" || !c.here) && <button className="btn small ghost" disabled={!!busy || inForm}
                onClick={() => { clear(); setConnect(c); }}>Reconnect</button>}
              <button className="btn small ghost danger" disabled={!!busy || inForm} onClick={() => remove(c)}>Disconnect</button>
            </div>
          </div>
          {Array.from(new Set(c.grants.map((g) => g.repository))).map((name) => {
            const grants = c.grants.filter((g) => g.repository === name);
            return (
              <div className="github-link" key={name}>
                <div>
                  <a href={"https://github.com/" + name} target="_blank" rel="noreferrer">{name}</a>
                  <span className="small muted">{grants[0].private ? " · Private" : " · Public"}</span>
                  {grants.map((g) => (
                    <div className="small" key={g.revision}>{g.name ?? "Workspace unavailable"} · {g.merge ? "Request writes and merges" : g.write ? "Request writes" : "Read only"}
                      {!g.active && <span className="error"> · Inactive</span>}
                    </div>
                  ))}
                </div>
                {c.mine && c.here && <button className="btn ghost small" disabled={!!busy || inForm} onClick={() => manage(c, name)}>Edit access</button>}
              </div>
            );
          })}
        </div>
      ))}
      {!!connections.length && <p className="small muted">
        Try asking “List my connected repositories and open pull requests.” Manage{" "}
        <a href="https://github.com/settings/applications" target="_blank" rel="noreferrer">app authorizations</a> or{" "}
        <a href="https://github.com/settings/personal-access-tokens" target="_blank" rel="noreferrer">tokens</a> on GitHub.
      </p>}
    </section>
  );
}
