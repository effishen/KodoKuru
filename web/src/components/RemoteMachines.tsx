import { useEffect, useState } from "react";
import { api } from "../api";
import { confirmDialog } from "./Dialog";
import { Help } from "./Field";
import { TerminalButton } from "./Terminal";
import "./RemoteMachines.css";

type Choice = { id: string; name: string; agent: boolean; binding: string; readers: string[] };
type Level = "monitor" | "read_only" | "operator" | "admin";
type Grant = { workspace: string; binding: string; level: Level };
type Machine = {
  id: string; revision: string; name: string; host: string; port: number; user: string;
  jump?: string; fingerprint: string; public_key: string;
  access: { terminal: boolean; commands: string[]; grants: Grant[] };
  history: { at: string; event: string; workspace?: string }[];
};
type Inventory = { machines: Machine[]; choices: Choice[]; diagnostics: string[] };
type Action = (fn: () => Promise<unknown>, success: string) => Promise<boolean>;

function AddMachine({ machines, run, cancel }: {
  machines: Machine[]; run: Action; cancel: () => void;
}) {
  const [useKey, setUseKey] = useState(false);
  return (
    <form className="ssh-card" autoComplete="off" onSubmit={async e => {
      e.preventDefault();
      const data = new FormData(e.currentTarget);
      const input = (key: string) => String(data.get(key) ?? "").trim();
      const body = {
        name: input("name"), host: input("host"), port: Number(input("port")),
        user: input("user"), host_key: input("host_key"), jump: input("jump") || null,
        private_key: input("private_key"),
      };
      const ok = await run(() => api.post("/remote", body),
        "Machine added. Check the host fingerprint and install the public key before you test.");
      if (ok) cancel();
    }}>
      <h3>Add an SSH machine</h3>
      <div className="ssh-fields">
        <label>Machine name<input name="name" required maxLength={64} placeholder="Build server" /></label>
        <label>Host or IP address<input name="host" required placeholder="server.example.org" /></label>
        <label>SSH user<input name="user" required autoComplete="off" placeholder="deploy" /></label>
        <label>Port<input name="port" type="number" min={1} max={65535} defaultValue={22} required /></label>
      </div>
      <div>
        <label htmlFor="ssh-jump">Jump host</label>{" "}
        <Help label="jump host">Select a saved machine to reach a private network. Both machines must pass host key checks.</Help>
        <select name="jump" id="ssh-jump">
          <option value="">Direct connection</option>
          {machines.filter(m => !m.jump).map(m => <option key={m.id} value={m.id}>{m.name}</option>)}
        </select>
      </div>
      <div>
        <label htmlFor="ssh-host-key">Host public key</label>{" "}
        <Help label="host public key">Use the machine console to get the server identity. KodoKuru rejects connections if the key changes.</Help>
        <p className="muted small">Copy the output of <code>cat /etc/ssh/ssh_host_ed25519_key.pub</code> from a trusted console.</p>
        <textarea id="ssh-host-key" name="host_key" required rows={2} spellCheck={false} placeholder="ssh-ed25519 AAAA…" />
      </div>
      <div>
        <label className="check"><input type="checkbox" checked={useKey} onChange={e => setUseKey(e.target.checked)} />
          Use an existing OpenSSH private key</label>
        {useKey ? <>
          <p className="muted small">Use a dedicated service key without a passphrase. KodoKuru saves it in the encrypted vault.</p>
          <textarea aria-label="SSH private key" name="private_key" required rows={4} spellCheck={false}
            autoComplete="off" autoCapitalize="none" placeholder="-----BEGIN OPENSSH PRIVATE KEY-----" />
        </> : <p className="muted small">KodoKuru will generate a key pair and keep the private key in the encrypted vault.</p>}
      </div>
      <div className="ssh-buttons">
        <button type="submit" className="btn primary">Save machine</button>
        <button type="button" className="btn ghost" onClick={cancel}>Cancel</button>
      </div>
    </form>
  );
}

function Connection({ machine: m, data, run, refresh }: {
  machine: Machine; data: Inventory; run: Action; refresh: () => void;
}) {
  const path = "/remote/" + m.revision;
  const [terminal, setTerminal] = useState(m.access.terminal);
  const [commands, setCommands] = useState(m.access.commands.join("\n"));
  const [grants, setGrants] = useState(m.access.grants.filter(g =>
    data.choices.some(c => c.id === g.workspace && c.binding === g.binding)));
  const [copy, setCopy] = useState("");
  const grant = (c: Choice, level: Level | "") => {
    const next = grants.filter(g => g.workspace !== c.id);
    if (level) next.push({ workspace: c.id, level, binding: c.binding });
    setGrants(next);
  };
  const save = async () => {
    const body = { terminal, commands: commands.split("\n").map(x => x.trim()).filter(Boolean), grants };
    if (grants.some(g => g.level === "admin") && !await confirmDialog({
      title: "Allow any SSH command on " + m.name + "?",
      message: "The remote user sets the limits. An active KuruCho watch can approve these requests automatically.",
      ok: "Save access", danger: true,
    })) return;
    await run(() => api.put(path, body), "Saved access for " + m.name + ".");
  };
  const remove = async () => {
    if (await confirmDialog({
      title: "Remove " + m.name + "?",
      message: "This deletes the saved key, access and history. The remote machine will keep running. Remove the public key from its authorized_keys file.",
      ok: "Remove machine", danger: true,
    })) await run(() => api.del(path), "Removed " + m.name + ".");
  };
  const address = m.user + "@" + m.host + " · " + m.port;
  return (
    <article className="ssh-card">
      <header>
        <h3>{m.name}</h3>
        <div className="muted">{address}{m.jump && " via " + data.machines.find(x => x.id === m.jump)?.name}</div>
      </header>
      <div className="small">Host fingerprint <code>{m.fingerprint}</code></div>
      <div>
        <b>Client public key</b>{" "}
        <Help label="client public key">Add this line to ~/.ssh/authorized_keys for the remote user. Keep the private key in the vault.</Help>
        <code className="ssh-key">{m.public_key}</code>
        <div className="ssh-buttons">
          <button className="btn small" onClick={async () => {
            try { await navigator.clipboard.writeText(m.public_key); setCopy("Copied"); }
            catch { setCopy("Select the key and copy it manually."); }
          }}>Copy public key</button>
          <span role="status" className="small">{copy}</span>
          <button className="btn small" onClick={() => run(() => api.post(path + "/test"), m.name + " passed the connection test.")}>
            Test connection
          </button>
          {m.access.terminal && <TerminalButton target={{ kind: "remote", machine: m.name + " · " + address, revision: m.revision }} />}
        </div>
      </div>
      <details>
        <summary>Access · {m.access.grants.length} assigned{m.access.terminal && " · Terminal on"}</summary>
        <div className="ssh-permissions">
          <label className="check"><input type="checkbox" checked={terminal} onChange={e => setTerminal(e.target.checked)} />
            Allow my manual SSH terminal</label>
          <div>
            <b>Workspace and agent access</b>{" "}
            <Help label="SSH access levels">Monitor can run uptime. Read-only can run {data.diagnostics.join(", ")}. Operator can run exact commands you list. Admin can run any command as the remote user.</Help>
            <p className="muted small">Each command needs approval. An active KuruCho watch can approve it. Other workspaces with read access can see command results.</p>
          </div>
          {!data.choices.length && <p className="muted">No eligible workspaces or agents on this host.</p>}
          {data.choices.map(c => (
            <label className="ssh-assignment" key={c.id}>
              <span>{c.name}{c.agent && " · Agent"}
                {!!c.readers.length && <small>Readers · {c.readers.join(", ")}</small>}
              </span>
              <select value={grants.find(g => g.workspace === c.id)?.level ?? ""}
                onChange={e => grant(c, e.target.value as Level | "")}>
                <option value="">No access</option><option value="monitor">Monitor</option>
                <option value="read_only">Read-only</option><option value="operator">Operator</option>
                <option value="admin">Admin · full shell</option>
              </select>
            </label>
          ))}
          {(grants.some(g => g.level === "operator") || commands) && <label>Operator commands
            <textarea rows={3} value={commands} onChange={e => setCommands(e.target.value)}
              placeholder="One exact command per line. Do not include secrets." spellCheck={false} />
          </label>}
          <button className="btn primary" onClick={save}>Save access</button>
        </div>
      </details>
      <details>
        <summary>Recent activity</summary>
        <button className="btn small" onClick={refresh}>Refresh activity</button>
        <ol>{m.history.map((entry, i) => <li key={i}>
          <time className="small muted">{new Date(entry.at).toLocaleString()}</time>{" "}{entry.event}
          {entry.workspace && " · " + (data.choices.find(c => c.id === entry.workspace)?.name ?? entry.workspace)}
        </li>)}</ol>
      </details>
      <button className="btn ghost small" onClick={remove}>Remove machine</button>
    </article>
  );
}

export function RemoteMachines({ enabled }: { enabled: boolean }) {
  const [data, setData] = useState<Inventory>();
  const [adding, setAdding] = useState(false);
  const [busy, setBusy] = useState(false);
  const [status, setStatus] = useState("");
  const [error, setError] = useState("");
  const load = () => api.get<Inventory>("/remote").then(setData);
  useEffect(() => {
    if (enabled) void load().catch(e => setError(String(e)));
  }, [enabled]);
  const run: Action = async (fn, success) => {
    setBusy(true);
    setStatus("Working…");
    setError("");
    try {
      await fn();
      await load();
      setStatus(success);
      return true;
    } catch (e) {
      setStatus("");
      setError(String(e));
      await load().catch(() => {});
      return false;
    } finally { setBusy(false); }
  };
  return (
    <section className="ssh-settings">
      <h2>Remote machines</h2>
      <p className="muted">Connect to an existing machine with SSH. Use a dedicated remote user with the permissions you need.</p>
      {!enabled && <p className="error">Use HTTPS and run KodoKuru as a regular Linux user to manage SSH connections.</p>}
      {status && <p className="ssh-notice" role="status">{status}</p>}
      {error && <p className="ssh-notice error" role="alert">{error}</p>}
      {data && <fieldset disabled={busy}>
        {adding
          ? <AddMachine machines={data.machines} run={run} cancel={() => setAdding(false)} />
          : <button className="btn primary" onClick={() => { setAdding(true); setStatus(""); }}>Add machine</button>}
        {[...data.machines].reverse().map(m => <Connection key={m.revision} machine={m} data={data}
          run={run} refresh={() => void run(async () => {}, "Activity updated.")} />)}
      </fieldset>}
    </section>
  );
}
