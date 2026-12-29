import { useEffect, useState } from "react";
import { api } from "../api";
import { MonitorSwitch, Sender, useMonitorControls, type MonitorControls } from "./Agents";
import { confirmDialog } from "./Dialog";
import { Help } from "./Field";
import { TerminalButton } from "./Terminal";
import "./RemoteMachines.css";

type Choice = { id: string; name: string; agent: boolean; binding: string; readers: string[] };
type Level = "monitor" | "read_only" | "operator" | "admin";
type Grant = { workspace: string; binding: string; level: Level };
type Machine = {
  id: string; revision: string; name: string; host: string; port: number; user: string;
  auth: "key" | "protected_key" | "password";
  monitor_id?: string | null;
  jump?: string; fingerprint: string; public_key: string;
  access: { terminal: boolean; commands: string[]; grants: Grant[] };
  history: { at: string; event: string; workspace?: string }[];
};
type Inventory = { machines: Machine[]; choices: Choice[]; diagnostics: string[] };
type Action = (fn: () => Promise<unknown>, success: string) => Promise<boolean>;

function AddMachine({ machines, run, cancel }: {
  machines: Machine[]; run: Action; cancel: () => void;
}) {
  const [method, setMethod] = useState("generate");
  return (
    <form className="ssh-card" autoComplete="off" onSubmit={async e => {
      e.preventDefault();
      const data = new FormData(e.currentTarget);
      const input = (key: string) => String(data.get(key) ?? "").trim();
      const body = {
        name: input("name"), host: input("host"), port: Number(input("port")),
        user: input("user"), host_key: input("host_key"), jump: input("jump") || null,
        ...(method === "password"
          ? { password: String(data.get("password") ?? "") }
          : method === "key" ? { private_key: input("private_key"), passphrase: String(data.get("passphrase") ?? "") } : {}),
      };
      const ok = await run(() => api.post("/remote", body),
        method === "password" ? "Machine added. Check the host fingerprint before you test."
          : "Machine added. Check the host fingerprint and install the public key before you test.");
      if (ok) cancel();
    }}>
      <h3>Add an SSH machine</h3>
      <p className="muted small">Use a dedicated remote account with the permissions you need.</p>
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
        <label htmlFor="ssh-method">SSH login</label>{" "}
        <Help label="SSH login">KodoKuru saves the credentials in the encrypted vault. Approved commands can use them while you are away. Your KodoKuru admin password opens the terminal.</Help>
        <select id="ssh-method" value={method} onChange={e => setMethod(e.target.value)}>
          <option value="generate">Generate a key pair</option>
          <option value="key">Use an existing OpenSSH key</option>
          <option value="password">Use an SSH password</option>
        </select>
        {method === "password" && <label>SSH password
          <input name="password" required type="password" autoComplete="new-password" maxLength={511} />
        </label>}
        {method === "key" && <>
          <label>SSH private key
            <textarea name="private_key" required rows={4} spellCheck={false}
              autoComplete="off" autoCapitalize="none" placeholder="-----BEGIN OPENSSH PRIVATE KEY-----" />
          </label>
          <label>Key passphrase (if required)
            <input name="passphrase" type="password" autoComplete="new-password" maxLength={511} />
          </label>
        </>}
        <p className="muted small">KodoKuru stores the login credentials in the encrypted vault.</p>
      </div>
      <div className="ssh-buttons">
        <button type="submit" className="btn primary">Save machine</button>
        <button type="button" className="btn ghost" onClick={cancel}>Cancel</button>
      </div>
    </form>
  );
}

function MonitoringLink({ machine: m, controls, data, run }: {
  machine: Machine; controls: MonitorControls; data: Inventory; run: Action;
}) {
  const [selected, select] = useState("");
  const devices = controls.data?.machines.filter(d => !d.local) ?? [];
  const linked = devices.find(d => d.id === m.monitor_id);
  const available = devices.filter(d => !data.machines.some(x => x.monitor_id === d.id));
  const choice = available.find(d => d.id === selected);
  const link = (monitor_id: string, linked: boolean) => run(
    () => api.put("/remote/" + m.revision + "/monitor", { monitor_id, linked }),
    (linked ? "Linked" : "Unlinked") + " monitoring for " + m.name + ".",
  );
  if (!controls.data) return null;
  return (
    <details className="ssh-monitor">
      <summary>Monitoring · {linked ? linked.name + (linked.enabled ? " · Allowed" : " · Disabled")
        : m.monitor_id ? "Sender unavailable" : "No link"}</summary>
      <p className="muted small">A link shows both settings together. Each keeps its own permissions.</p>
      {m.monitor_id ? <>
        {linked ? <Sender device={linked} controls={controls} /> : <code>{m.monitor_id}</code>}
        <button className="btn small" onClick={() => link(m.monitor_id!, false)}>Unlink monitoring</button>
      </> : available.length ? <>
        <label>Monitoring sender
          <select value={choice?.id ?? ""} onChange={e => select(e.target.value)}>
            <option value="">Choose a registered sender</option>
            {available.map(d => <option key={d.id} value={d.id}>{d.name} · {d.id.slice(0, 12)}…</option>)}
          </select>
        </label>
        {choice && <p className="small">Check the sender certificate <code>{choice.id}</code></p>}
        <button className="btn small" disabled={!choice} onClick={() => choice && link(choice.id, true)}>Link monitoring</button>
      </> : <p className="muted small">To link reports, enable remote monitoring and add a sender above.</p>}
    </details>
  );
}

function MonitoringSetup({ controls }: { controls: MonitorControls }) {
  const { data, busy, error, action } = controls;
  return (
    <div className="ssh-card">
      <MonitorSwitch controls={controls} setting="remote" />
      {error && <p role="alert" className="error">{error}</p>}
      {data?.switches.remote && (
        <details>
          <summary>Add a monitoring sender</summary>
          <p className="muted small">Start the private receiver and sender with the monitor command. Use the sender certificate from a trusted console.</p>
          <form className="ssh-permissions" onSubmit={e => {
            e.preventDefault();
            const form = e.currentTarget;
            const body = new FormData(form);
            const name = String(body.get("name")).trim();
            const fingerprint = String(body.get("fingerprint")).trim().replaceAll(":", "").toLowerCase();
            void action(async () => {
              if (data.machines.some(m => m.id === fingerprint)) throw new Error("This sender is already registered.");
              await api.post("/monitoring/enrol", { name, fingerprint, enabled: true });
              form.reset();
              form.closest("details")?.removeAttribute("open");
            });
          }}>
            <label>Sender name<input required name="name" maxLength={64} /></label>
            <label>SHA-256 certificate fingerprint<input required name="fingerprint" autoComplete="off" spellCheck={false} /></label>
            <button className="btn" disabled={busy}>Register sender</button>
          </form>
        </details>
      )}
    </div>
  );
}

function Connection({ machine: m, data, run, refresh, controls }: {
  controls: MonitorControls;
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
      message: "This deletes the SSH credentials, access and SSH history. Monitoring and the remote machine stay active."
        + (m.public_key ? " Remove the client key from the remote authorized_keys file." : ""),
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
      <div className="small">SSH login · {{ key: "OpenSSH key", protected_key: "OpenSSH key with passphrase", password: "Password" }[m.auth]}</div>
      <div className="small">Host fingerprint <code>{m.fingerprint}</code></div>
      <div>
        {m.public_key && <>
        <b>Client public key</b>{" "}
        <Help label="client public key">Add this line to ~/.ssh/authorized_keys for the remote user. Keep the private key in the vault.</Help>
        <code className="ssh-key">{m.public_key}</code>
        <div className="ssh-buttons">
          <button className="btn small" onClick={async () => {
            try { await navigator.clipboard.writeText(m.public_key); setCopy("Copied"); }
            catch { setCopy("Select the key and copy it manually."); }
          }}>Copy public key</button>
          <span role="status" className="small">{copy}</span>
        </div>
        </>}
        <div className="ssh-buttons">
          <button className="btn small" onClick={() => run(() => api.post(path + "/test"), m.name + " passed the connection test.")}>
            Test connection
          </button>
          {m.access.terminal && <TerminalButton target={{ kind: "remote", machine: m.name + " · " + address, revision: m.revision }} />}
        </div>
      </div>
      <MonitoringLink machine={m} controls={controls} data={data} run={run} />
      <details>
        <summary>Access · {m.access.grants.length} assigned{m.access.terminal && " · Terminal on"}</summary>
        <div className="ssh-permissions">
          <label className="check"><input type="checkbox" checked={terminal} onChange={e => setTerminal(e.target.checked)} />
            Allow my manual SSH terminal</label>
          <div>
            <b>Workspace and agent access</b>{" "}
            <Help label="SSH access levels">Monitor can run uptime over SSH. It gives no access to monitoring reports. Read-only can run {data.diagnostics.join(", ")}. Operator can run exact commands you list. Admin can run any command as the remote user.</Help>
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
                <option value="">No access</option><option value="monitor">Monitor · uptime</option>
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
  const controls = useMonitorControls();
  const [data, setData] = useState<Inventory>();
  const senders = controls.data?.machines.filter(d => !d.local && !data?.machines.some(m => m.monitor_id === d.id)) ?? [];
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
      <p className="muted">Use SSH for commands and a monitoring sender for reports. You can use either one or link both on a machine.</p>
      <MonitoringSetup controls={controls} />
      {!enabled && <p className="error">Use HTTPS and run KodoKuru as a regular Linux user to manage SSH connections.</p>}
      {status && <p className="ssh-notice" role="status">{status}</p>}
      {error && <p className="ssh-notice error" role="alert">{error}</p>}
      {data && <fieldset disabled={busy}>
        {adding
          ? <AddMachine machines={data.machines} run={run} cancel={() => setAdding(false)} />
          : <button className="btn primary" onClick={() => { setAdding(true); setStatus(""); }}>Add SSH machine</button>}
        {[...data.machines].reverse().map(m => <Connection key={m.revision} machine={m} data={data} controls={controls}
          run={run} refresh={() => void run(async () => {}, "Activity updated.")} />)}
      </fieldset>}
      {!!senders.length && <>
        <h3>Monitoring senders</h3>
        {data && <p className="muted small">To link a sender, open Monitoring on its SSH machine.</p>}
        {senders.map(d => <article className="ssh-card" key={d.id}>
          <Sender controls={controls} device={d} />
        </article>)}
      </>}
    </section>
  );
}
