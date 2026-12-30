import interLicense from "@fontsource-variable/inter/LICENSE?raw";
import { effortLabel, effortLevels } from "./ModelPicker";
import { useEffect, useRef, useState } from "react";
import { api, live } from "../api";
import { HostLabel } from "./Auth";
import { KuruChoSettings } from "./KuruCho";
import { MonitoringSettings, SkillPublishingField } from "./Agents";
import { VmCheck } from "./VmCheck";
import { Download, Menu, Pencil } from "./Icons";
import { confirmDialog } from "./Dialog";
import { WorkspaceReferences } from "./References";
import { WorkspaceExport } from "./WorkspaceExport";
import { SkillTransfer } from "./SkillTransfer";
import { ReplySettings, type NotificationSettings } from "./ReplyNotifications";
import { Appearance, type AppearanceProps } from "./Appearance";
import { GitHub } from "./GitHub";
import { RemoteMachines } from "./RemoteMachines";
import { TerminalButton } from "./Terminal";
import { SoftwareUpdate, type Updater } from "./SoftwareUpdate";
import { Check, Field, FieldGroup, InfoTip } from "./Field";
import {
  Engines,
  workspaceEngines,
  type EngineEntry,
  typeLabel,
  useEngineCatalog,
} from "./Engines";
import type {
  AppState,
  EngineHealth,
  EvalActions,
  EvalCase,
  RunResult,
  EvalReport,
  PromptProfile,
  Skill,
  SkillReport,
  User,
  WorkspaceSettings,
  WorkspaceSummary,
} from "../types";

type Tab =
  | "notifications"
  | "appearance"
  | "monitoring"
  | "users"
  | "engines"
  | "github"
  | "remote"
  | "terminal"
  | "kurucho"
  | "secrets"
  | "prompts"
  | "skills"
  | "evals"
  | "security"
  | "export"
  | "updates"
  | "about";

type SettingsGroup<T extends string> = [string, T[]];

function SettingsPage<T extends string>({
  title, identity, openNav, onClose, groups, labels, tab, setTab, readyTab, children,
}: {
  title: string;
  identity: React.ReactNode;
  openNav: () => void;
  onClose: () => void;
  groups: SettingsGroup<T>[];
  labels: Record<T, string>;
  tab: T;
  setTab: (tab: T) => void;
  readyTab?: T;
  children: React.ReactNode;
}) {
  const activeButton = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    activeButton.current?.scrollIntoView({ block: "nearest" });
  }, [tab]);
  return (
    <section className="settings" aria-label={title}>
      <header className="settings-head">
        <button className="icon-btn menu-btn" aria-label="Workspaces" onClick={openNav}><Menu /></button>
        <div className="settings-title">
          <h1>{title}</h1>
          {identity}
        </div>
        <button className="btn ghost" onClick={onClose}>Done</button>
      </header>
      <div className="settings-layout">
        <nav className="settings-nav" aria-label={title + " sections"}>
          {groups.map(([heading, items]) => (
            <div key={heading}>
              <h2>{heading}</h2>
              {items.map(t => (
                <button key={t} ref={tab === t ? activeButton : undefined}
                  aria-current={tab === t ? "page" : undefined} onClick={() => setTab(t)}>
                  {labels[t]}
                  {t === readyTab && <span className="update-pill">Ready</span>}
                </button>
              ))}
            </div>
          ))}
        </nav>
        <label className="settings-picker">
          Section
          <select value={tab} onChange={e => setTab(e.target.value as T)}>
            {groups.map(([heading, items]) => (
              <optgroup key={heading} label={heading}>
                {items.map(t => <option value={t} key={t}>{labels[t]}{t === readyTab ? " · Ready" : ""}</option>)}
              </optgroup>
            ))}
          </select>
        </label>
        {children}
      </div>
    </section>
  );
}

/** KodoKuru-wide settings (the cogwheel). A workspace's own settings open
 *  from the sidebar instead: see WorkspaceSettingsPage. */
export function Settings({
  app,
  health,
  openNav,
  onClose,
  initial,
  updater,
  fonts,
  onFonts,
  notifications,
}: AppearanceProps & {
  notifications: NotificationSettings;
  updater: Updater;
  app: AppState;
  health: EngineHealth[];
  openNav: () => void;
  onClose: () => void;
  /** Open on this tab (e.g. "export"), optionally for one workspace. */
  initial?: { tab?: string; ws?: string; speech?: boolean };
}) {
  const isAdmin = app.user?.role === "admin";
  const ready = isAdmin && updater.status?.phase === "ready";
  // Members manage only their own workspaces and password.
  const groups: SettingsGroup<Tab>[] = isAdmin
    ? [
        ["Personal", ["appearance", "notifications"]],
        ["Connections", ["engines", "monitoring", "github", "remote", "terminal"]],
        ["Agent tools", ["kurucho", "skills", "prompts", "evals"]],
        ["Administration", ["users", "secrets", "security", "export", "updates", "about"]],
      ]
    : [["Account", ["appearance", "notifications", "security", "export", "about"]]];
  const tabs = groups.flatMap(([, items]) => items);
  const [tab, setTab] = useState<Tab>(
    tabs.includes(initial?.tab as Tab)
      ? (initial!.tab as Tab)
      : isAdmin
        ? "engines"
        : "security",
  );
  useEffect(() => {
    if (initial?.tab && tabs.includes(initial.tab as Tab)) setTab(initial.tab as Tab);
  }, [initial]);
  return (
    <SettingsPage title="Settings" identity={<HostLabel />} openNav={openNav} onClose={onClose}
      groups={groups} labels={TAB_LABELS} tab={tab} setTab={setTab} readyTab={ready ? "updates" : undefined}>
      <div className="settings-body" key={tab}>
        {ready && tab !== "updates" && (
          <button className={tab === "about" ? "update-shortcut" : "update-shortcut compact"}
            onClick={() => setTab("updates")}>Update ready · Open Updates →</button>
        )}
        {tab === "notifications" && <ReplySettings {...notifications} />}
        {tab === "appearance" && <Appearance fonts={fonts} onFonts={onFonts} />}
        {tab === "engines" && <Engines health={health} />}
        {isAdmin && tab === "monitoring" && <MonitoringSettings onRemote={() => setTab("remote")} />}
        {isAdmin && tab === "github" && <GitHub />}
        {isAdmin && tab === "remote" && <RemoteMachines enabled={!!app.terminal} />}
        {isAdmin && tab === "kurucho" && <KuruChoSettings speech={initial?.speech} />}
        {isAdmin && tab === "terminal" && (
          <section className="term-settings">
            <h2>Host terminal</h2>
            <div className="term-host-card">
              <div className="term-host-title">
                <svg width="32" height="32" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round" aria-hidden>
                  <rect x="2" y="4" width="20" height="16" rx="3" />
                  <path d="m6 9 3 3-3 3m6 0h5" />
                </svg>
                <div><strong>{app.machine}</strong><div className="small muted">KodoKuru server · Admin only</div></div>
              </div>
              <p>Commands run as the Linux user that runs KodoKuru. They can change the server and any workspace this user can access.</p>
              {app.terminal
                ? <TerminalButton target={{ kind: "host", machine: app.machine }} />
                : <p role="alert" className="error">Use HTTPS and run KodoKuru as a regular Linux user to open a terminal.</p>}
              <p className="small muted">Enter your KodoKuru admin password each time. The shell closes after 15 minutes without input. Terminal input and output stay out of chat and diagnostics.</p>
            </div>
            <p className="term-hint">To update KodoKuru, open <button className="link" onClick={() => setTab("updates")}>Updates</button>. Restarting here closes this shell and can leave KodoKuru offline.</p>
            <p className="term-hint">To work inside a VM, open the workspace and select <b>VMs → Terminal</b>.</p>
          </section>
        )}
        {tab === "secrets" && <Secrets />}
        {tab === "prompts" && <Prompts />}
        {tab === "skills" && <Skills />}
        {tab === "evals" && <Evals />}
        {tab === "users" && <Users app={app} />}
        {tab === "security" && <Security app={app} />}
        {tab === "export" && <Export isAdmin={isAdmin} only={initial?.ws} />}
        {isAdmin && tab === "updates" && <>
          <h2>Updates</h2>
          <SoftwareUpdate app={app} updater={updater} />
        </>}
        {tab === "about" && <About app={app} />}
      </div>
    </SettingsPage>
  );
}

const TAB_LABELS: Record<Tab, string> = {
  appearance: "Appearance",
  notifications: "Notifications",
  engines: "Engines",
  monitoring: "Monitoring",
  github: "GitHub",
  remote: "Remote machines",
  terminal: "Host terminal",
  kurucho: "KuruCho",
  secrets: "Secrets",
  skills: "Skills",
  prompts: "Working styles",
  evals: "Evals",
  users: "Users",
  security: "Security",
  export: "Export",
  updates: "Updates",
  about: "About",
};

type Part = {
  id: string;
  label: string;
  what: string;
  sensitive?: boolean;
  admin?: boolean;
  under?: string;
};
const PARTS: Part[] = [
  {
    id: "calls",
    label: "Model-call record",
    what: "The time, engine, token counts and outcome of each call. Error messages stay local.",
  },
  {
    id: "conversation",
    label: "Conversations",
    what: "Messages, replies, tool calls and checks, including rewound events. These can contain file contents.",
    sensitive: true,
  },
  {
    id: "thinking",
    label: "The models' thinking",
    what: "The text in the Thought process sections.",
    under: "conversation",
  },
  {
    id: "tool_results",
    label: "Tool results",
    what: "The output of commands and the text that agents read. This can include file contents.",
    sensitive: true,
    under: "conversation",
  },
  {
    id: "prompts",
    label: "Working styles and instructions",
    what: "The working styles, and the extra instructions of each workspace.",
  },
  {
    id: "skills",
    label: "Skills",
    what: "The skill library, and the skills of each workspace.",
  },
  {
    id: "ledger",
    label: "Ledger, tasks and checklists",
    what: "The requirements, decisions, known failures and tests that the agents recorded.",
  },
  {
    id: "evals",
    label: "Evals",
    what: "The eval cases and their results.",
    admin: true,
  },
];
const PRESETS: Record<string, string[]> = {
  review: [
    "calls",
    "conversation",
    "thinking",
    "tool_results",
    "prompts",
    "skills",
    "ledger",
    "evals",
  ],
  diagnostics: ["calls"],
};

/** One .zip to share for review or a bug report; the user picks what goes in. */
function Export({ isAdmin, only }: { isAdmin: boolean; only?: string }) {
  const [spaces, setSpaces] = useState<{ id: string; name: string }[]>([]);
  const [all, setAll] = useState(!only);
  const [chosen, setChosen] = useState<Set<string>>(
    new Set(only ? [only] : []),
  );
  const [inc, setInc] = useState<Set<string>>(new Set(PRESETS.diagnostics));
  useEffect(() => {
    api
      .get<{ workspaces: { id: string; name: string }[] }>("/workspaces")
      .then((r) => setSpaces(r.workspaces));
  }, []);
  const parts = PARTS.filter((p) => isAdmin || !p.admin);
  const on = (id: string) =>
    inc.has(id) &&
    (!PARTS.find((p) => p.id === id)?.under ||
      inc.has(PARTS.find((p) => p.id === id)!.under!));
  const toggle = (id: string) => {
    const n = new Set(inc);
    if (n.has(id)) n.delete(id);
    else n.add(id);
    setInc(n);
  };
  const known = (v: Iterable<string>) =>
    new Set([...v].filter((x) => parts.some((p) => p.id === x)));
  const same = (v: string[]) => {
    const x = known(v);
    const y = known(inc);
    return x.size === y.size && [...x].every((k) => y.has(k));
  };
  const preset = Object.keys(PRESETS).find((k) => same(PRESETS[k]));
  const ids = all ? "all" : [...chosen].join(",");
  const effective = parts.filter((p) => on(p.id)).map((p) => p.id);
  const href = `/api/export?${new URLSearchParams({ ws: ids, inc: effective.join(",") })}`;
  const none = !all && !chosen.size;
  return (
    <div className="form export">
      <p className="muted">
        Diagnostics include versions, engine and workspace settings, and model
        call statistics. For a review, select the other data to include.
      </p>
      <div className="seg export-presets" role="group" aria-label="Presets">
        <button
          className={preset === "review" ? "on" : ""}
          onClick={() => setInc(new Set(PRESETS.review))}
        >
          Everything for review
        </button>
        <button
          className={preset === "diagnostics" ? "on" : ""}
          onClick={() => setInc(new Set(PRESETS.diagnostics))}
        >
          Diagnostics only
        </button>
      </div>
      <fieldset className="export-box">
        <legend>Workspaces</legend>
        <label className="check">
          <input type="radio" checked={all} onChange={() => setAll(true)} /> All
          the workspaces that you can see ({spaces.length})
        </label>
        <label className="check">
          <input type="radio" checked={!all} onChange={() => setAll(false)} />{" "}
          Only the workspaces below:
        </label>
        {!all && (
          <div className="export-ws">
            {spaces.map((w) => (
              <label key={w.id} className="check">
                <input
                  type="checkbox"
                  checked={chosen.has(w.id)}
                  onChange={() => {
                    const n = new Set(chosen);
                    if (n.has(w.id)) n.delete(w.id);
                    else n.add(w.id);
                    setChosen(n);
                  }}
                />{" "}
                {w.name}
              </label>
            ))}
          </div>
        )}
      </fieldset>
      <fieldset className="export-box">
        <legend>Contents</legend>
        {parts.map((p) => (
          <label
            key={p.id}
            className={`check export-part ${p.under ? "sub" : ""}`}
          >
            <input
              type="checkbox"
              checked={on(p.id)}
              disabled={!!p.under && !inc.has(p.under)}
              onChange={() => toggle(p.id)}
            />
            <span>
              <span>
                {p.label}
                {p.sensitive && (
                  <span className="pill warn-pill">sensitive</span>
                )}
              </span>
              <span className="muted small">{p.what}</span>
            </span>
          </label>
        ))}
      </fieldset>
      <p className="muted small">
        Saved model requests stay on this machine. Review exports can contain
        file contents, command output and private messages. Check the ZIP before
        you share it. KodoKuru can only hide secrets that it knows.
        {!isAdmin && " As a member, you can export only your own workspaces."}
      </p>
      <div className="row-actions">
        <a
          className={`btn primary ${none ? "disabled" : ""}`}
          href={none ? undefined : href}
          aria-disabled={none}
        >
          <Download size={15} /> Download .zip
        </a>
        {none && (
          <span className="muted small">Select one or more workspaces.</span>
        )}
      </div>
    </div>
  );
}

function Secrets() {
  const [names, setNames] = useState<string[]>([]);
  const [name, setName] = useState("");
  const [value, setValue] = useState("");
  const [err, setErr] = useState<string | null>(null);
  const load = () =>
    api.get<{ names: string[] }>("/secrets").then((r) => setNames(r.names));
  useEffect(() => {
    load();
  }, []);
  const add = async () => {
    try {
      await api.put(`/secrets/${encodeURIComponent(name)}`, { value });
      setName("");
      setValue("");
      setErr(null);
      load();
    } catch (e: any) {
      setErr(e.message);
    }
  };
  return (
    <div>
      <p className="muted">
        A secret is a value such as an API key. KodoKuru keeps it encrypted in
        the vault in the home folder. Only an admin password or the recovery key
        can unlock the vault. KodoKuru never shows a value again, and agents
        never see it. To use a secret in an engine, write{" "}
        <code>secret:NAME</code> in its API key (the engine form does this for
        you).
      </p>
      <ul className="secret-list">
        {names.map((n) => (
          <li key={n}>
            <code>secret:{n}</code>
            <button
              className="btn small ghost danger"
              onClick={async () =>
                (await confirmDialog({
                  title: `Delete the secret ${n}?`,
                  message:
                    "Engines and VMs that use it stop until you add it again.",
                  ok: "Delete",
                  danger: true,
                })) && api.del(`/secrets/${n}`).then(load)
              }
            >
              Delete
            </button>
          </li>
        ))}
        {!names.length && <li className="muted">No secrets yet.</li>}
      </ul>
      <div className="inline-form">
        <input
          placeholder="Name, for example omlx"
          value={name}
          onChange={(e) => setName(e.target.value)}
        />
        <input
          placeholder="Value"
          type="password"
          value={value}
          onChange={(e) => setValue(e.target.value)}
        />
        <button
          className="btn primary"
          disabled={!name || !value}
          onClick={add}
        >
          Save
        </button>
      </div>
      {err && <div className="error">{err}</div>}
    </div>
  );
}

type Activation = "always" | "on_demand" | "disabled";
interface SkillRules {
  instructions: string;
  modes: Record<string, Activation>;
}

function StandingInstructions({
  value, busy, save,
}: {
  value: string;
  busy: boolean;
  save: (text: string) => Promise<boolean>;
}) {
  const [draft, setDraft] = useState<string | null>(null);
  const current = draft ?? value;
  return (
    <section className="global-instructions">
      <h3>Global standing instructions</h3>
      <p className="muted small">
        These instructions go to every workspace and agent, including helpers.
        Evals use their own instructions. Keep private information out.
      </p>
      <textarea
        rows={3}
        aria-label="Global standing instructions"
        placeholder="For example, include a brief test summary with every code change."
        value={current}
        disabled={busy}
        onChange={(e) => setDraft(e.target.value)}
      />
      <div className="row-actions">
        <button
          className="btn small primary"
          disabled={busy || current === value}
          onClick={async () => { if (await save(current)) setDraft(null); }}
        >
          Save instructions
        </button>
        {draft !== null && (
          <button className="btn small ghost" disabled={busy} onClick={() => setDraft(null)}>
            Cancel
          </button>
        )}
      </div>
    </section>
  );
}

function Skills() {
  const [skills, setSkills] = useState<SkillReport[]>([]);
  const [groups, setGroups] = useState<[string, string][]>([]);
  const [rules, setRules] = useState<SkillRules | null>(null);
  const [saving, setSaving] = useState(false);
  const [feedback, setFeedback] = useState<{ name: string; error: boolean; text: string } | null>(null);
  const [edit, setEdit] = useState<Skill | null>(null);
  const [isNew, setIsNew] = useState(false);
  const [expected, setExpected] = useState("");
  const [err, setErr] = useState<string | null>(null);
  const load = () =>
    api
      .get<{ skills: SkillReport[]; groups: [string, string][]; rules: SkillRules }>("/skills")
      .then((r) => {
        setSkills(r.skills);
        setGroups(r.groups);
        setRules(r.rules);
      })
      .catch((e) => setErr(e.message));
  const changeRules = async (next: SkillRules, name = "") => {
    if (!rules || saving) return false;
    setSaving(true);
    setFeedback(null);
    try {
      const r = await api.put<{ rules: SkillRules }>("/skill-rules", {
        expected: rules,
        rules: next,
        revisions: Object.fromEntries(skills.map((s) => [s.skill.name, s.revision])),
      });
      setRules(r.rules);
      setFeedback({ name, error: false, text: "Saved. Applies from the next run." });
      return true;
    } catch (e: any) {
      setFeedback({ name, error: true, text: e.message });
      await load();
      return false;
    } finally {
      setSaving(false);
    }
  };
  const feedbackFor = (name: string) => feedback?.name === name && (
    <span role="status" className={feedback.error ? "small error" : "small ok"}>
      {feedback.text}
    </span>
  );
  useEffect(() => {
    load();
    return live.subscribe((m) => {
      if (m.live === "skills_changed" || m.live === "connected") load();
    });
  }, []);
  const save = async () => {
    if (!edit) return;
    try {
      await api.put(`/skills/${encodeURIComponent(edit.name)}`, {
        expected,
        description: edit.description,
        body: edit.body,
        tools: edit.tools,
      });
      setEdit(null);
      setErr(null);
      load();
    } catch (e: any) {
      setErr(e.message);
    }
  };
  if (edit) {
    const set = (k: keyof Skill, v: any) => setEdit({ ...edit, [k]: v });
    return (
      <div className="form role-form">
        <Field
          label="Name"
          hint="Lowercase letters, digits and -. You cannot change the name later."
        >
          <input
            value={edit.name}
            disabled={!isNew}
            onChange={(e) => set("name", e.target.value)}
          />
        </Field>
        <Field
          label="Description"
          hint='The agent reads only this to decide when to load the skill. Start with "Use when…", and name the kind of work.'
        >
          <input
            value={edit.description}
            onChange={(e) => set("description", e.target.value)}
          />
        </Field>
        <FieldGroup
          label="Tools that the skill adds"
          hint="When the agent loads the skill, it also gets these groups of tools. Most skills need none. Point to a group to see what it contains."
        >
          <div className="checks-inline">
            {groups.map(([g, d]) => (
              <label key={g} className="check" title={d}>
                <input
                  type="checkbox"
                  checked={edit.tools.includes(g)}
                  onChange={(e) =>
                    set(
                      "tools",
                      e.target.checked
                        ? [...edit.tools, g]
                        : edit.tools.filter((x) => x !== g),
                    )
                  }
                />{" "}
                {g}
              </label>
            ))}
          </div>
        </FieldGroup>
        <Field
          label="Instructions (Markdown)"
          hint="The steps that the agent follows when it uses the skill."
        >
          <textarea
            rows={16}
            value={edit.body}
            onChange={(e) => set("body", e.target.value)}
          />
        </Field>
        <div className="muted small">
          About {Math.round((edit.body.length * 2) / 7)} tokens. Keep skills
          short, because local models have small contexts.
        </div>
        {!isNew && (
          <SkillHistory
            name={edit.name}
            onRestore={(version) => setEdit({ ...version, name: edit.name })}
          />
        )}
        {err && <div className="error">{err}</div>}
        <div className="row-actions">
          <button className="btn primary" onClick={save}>
            Save to library
          </button>
          <button className="btn ghost" onClick={() => setEdit(null)}>
            Cancel
          </button>
        </div>
      </div>
    );
  }
  return (
    <div>
      {rules && <SkillTransfer busy={saving} refresh={load} />}
      {rules && (
        <StandingInstructions
          busy={saving}
          value={rules.instructions}
          save={(instructions) => changeRules({ ...rules, instructions })}
        />
      )}
      {feedbackFor("")}
      {err && <p role="alert" className="error">{err}</p>}
      <h3>Skill activation</h3>
      <p className="muted small">
        Everyone can use this library. Always active adds the shared instructions
        to every run. Load when relevant uses the local copy first. Disabled
        blocks new loads and keeps existing copies. Permissions stay the same.
      </p>
      <button
        className="btn"
        onClick={() => {
          setIsNew(true);
          setErr(null);
          setExpected("");
          setEdit({ name: "", description: "Use when ", tools: [], body: "" });
        }}
      >
        New skill
      </button>
      <div className="role-list">
        {skills.map((r) => (
          <div
            key={r.skill.name}
            className="role-card"
            onClick={() => {
              setIsNew(false);
              setErr(null);
              setExpected(r.revision);
              setEdit({ ...r.skill });
            }}
          >
            <div>
              <b>{r.skill.name}</b>{" "}
              {r.source && (
                <span className={`pill src-${r.source}`}>{r.source}</span>
              )}
            </div>
            <div className="muted small">{r.skill.description}</div>
            {rules && (
              <div className="skill-activation" onClick={(e) => e.stopPropagation()}>
                <select
                  aria-label={`Activation for ${r.skill.name}`}
                  value={Object.prototype.hasOwnProperty.call(rules.modes, r.skill.name) ? rules.modes[r.skill.name] : "on_demand"}
                  disabled={saving}
                  onChange={(e) => {
                    const modes = { ...rules.modes, [r.skill.name]: e.target.value as Activation };
                    void changeRules({ ...rules, modes }, r.skill.name);
                  }}
                >
                  <option value="always">Always active</option>
                  <option value="on_demand">Load when relevant</option>
                  <option value="disabled">Disabled</option>
                </select>
                {feedbackFor(r.skill.name)}
              </div>
            )}
            <div className="small">
              Used {r.uses}× · in {r.workspaces} workspace
              {r.workspaces === 1 ? "" : "s"} · about {r.tokens} tokens ·{" "}
              {r.evals} eval{r.evals === 1 ? "" : "s"}
            </div>
            {r.flags.length > 0 && (
              <div className="flags">
                {r.flags.map((f) => (
                  <span
                    key={f}
                    className={`pill ${f === "never used" || f === "no evals" || f === "only in this workspace" ? "info" : "warn"}`}
                  >
                    {f}
                  </span>
                ))}
              </div>
            )}
            {r.source && r.source !== "builtin" && (
              <button
                className="btn small ghost danger"
                onClick={async (e) => {
                  e.stopPropagation();
                  if (
                    await confirmDialog(
                      r.source === "override"
                        ? {
                            title: `Use the built-in ${r.skill.name} again?`,
                            message:
                              "KodoKuru deletes your version of this skill.",
                            ok: "Reset to built-in",
                            danger: true,
                          }
                        : {
                            title: `Delete ${r.skill.name}?`,
                            message:
                              "KodoKuru removes it from the skill library. Workspaces that use it keep their copy.",
                            ok: "Delete",
                            danger: true,
                          },
                    )
                  )
                    api.del(`/skills/${r.skill.name}`).then(load);
                }}
              >
                {r.source === "override" ? "Reset to built-in" : "Delete"}
              </button>
            )}
          </div>
        ))}
      </div>
    </div>
  );
}

/** Pass rate over runs that ran; skipped runs don't count. */
type EvalEntry = {
  case: EvalCase;
  skip_reason?: string | null;
  source: string;
  default_engine: string | null;
  allowed: string[];
};
type EvalEngine = { id: string; can_judge: boolean };
type PreviousActions = { id: string; run: number; actions: EvalActions };

function needsJudge(entry: EvalEntry) {
  return entry.case.checks.some((c) => c.kind === "judge");
}

function incompatibleJudge(k: RunResult["checks"][number]) {
  return (
    k.check.kind === "judge" &&
    k.detail.includes("the judge needs an OpenAI-compatible engine")
  );
}

function verdict(run: RunResult) {
  if (run.skipped) return "Skipped";
  if (run.error) return /^cancelled/i.test(run.error) ? "Cancelled" : "Error";
  if (run.passed) return "Passed";
  // A missing deliverable can fail a check even if the judge cannot grade it.
  if (run.checks.some((k) => !k.passed && !k.ungraded && !incompatibleJudge(k)))
    return "Failed";
  return "Ungraded";
}

function scored(run: RunResult) {
  return ["Passed", "Failed"].includes(verdict(run));
}

function reportStats(rep: EvalReport) {
  const all = rep.cases.flatMap((c) => c.runs);
  const runs = all.filter((r) => !r.skipped);
  const graded = runs.filter(scored);
  const known =
    rep.scoped_usage && runs.length &&
    runs.every((r) => r.prompt_tokens != null && r.completion_tokens != null);
  return {
    planned: rep.cases.reduce((n, c) => n + (c.planned_runs ?? 0), 0),
    finished: all.length,
    skipped: all.length - runs.length,
    ungraded: runs.filter((r) => verdict(r) === "Ungraded").length,
    errors: runs.filter((r) => verdict(r) === "Error").length,
    cancelled: runs.filter((r) => verdict(r) === "Cancelled").length,
    graded: graded.length,
    avgSeconds: runs.length
      ? Math.round(
          runs.reduce((n, r) => n + r.duration_ms, 0) / runs.length / 1000,
        )
      : 0,
    passed: graded.filter((r) => r.passed).length,
    input: known ? runs.reduce((n, r) => n + (r.prompt_tokens ?? 0), 0) : null,
    output: known
      ? runs.reduce((n, r) => n + (r.completion_tokens ?? 0), 0)
      : null,
  };
}

function ActionSummary({
  run,
  actions,
}: {
  run: RunResult;
  actions?: EvalActions;
}) {
  if (!actions)
    return (
      <div className="muted">
        Tool calls recorded: {run.tool_calls}. Details unavailable.
      </div>
    );
  const tools = Object.entries(actions);
  const errors = tools.reduce((n, [, t]) => n + t.failed, 0);
  const needsFile = run.checks.some(
    (k) =>
      !k.passed &&
      [
        "file_exists",
        "file_contains",
        "file_equals",
        "text_equals",
        "json_equals",
        "file_not_contains",
      ].includes(k.check.kind),
  );
  const blocked = tools.some(([, t]) => t.checklist_blocked);
  const changed = tools.some(
    ([name, t]) =>
      t.succeeded &&
      [
        "write_file",
        "edit_file",
        "apply_patch",
        "move_path",
        "Write",
        "Edit",
        "MultiEdit",
      ].includes(name),
  );
  if (!tools.length && !needsFile) return null;
  return (
    <details className="eval-activity">
      <summary className={errors ? "eval-hint" : "muted"}>
        Tool activity
        {errors > 0 &&
          ` · ${errors} unsuccessful attempt${errors === 1 ? "" : "s"}`}
        {errors > 0 && run.passed && " · All result checks passed"}
      </summary>
      <div className="eval-actions">
        {tools.map(([name, t]) => (
          <span key={name}>
            {name}{" "}
            {t.succeeded > 0 && <span className="ok">{t.succeeded} OK</span>}{" "}
            {t.failed > 0 && (
              <span className="eval-hint">{t.failed} failed</span>
            )}
          </span>
        ))}
      </div>
      {!!actions.propose_environments?.failed && (
        <div className="eval-hint">
          Eval tasks cannot request a new VM. A command needs a VM in the case
          definition.
        </div>
      )}
      {blocked ? (
        <div className="eval-hint">
          KodoKuru blocked a change because the agent had no checklist step in
          progress.
        </div>
      ) : needsFile && !changed ? (
        <div className="eval-hint">
          {actions.apply_patch?.failed
            ? "The patch tool failed. Codex must use KodoKuru’s write_file or edit_file tool."
            : "No successful file write or edit was recorded."}
        </div>
      ) : null}
    </details>
  );
}

type ReplyInfo = { reply: string | null; code_mode_blocked?: boolean };

function SavedReply({ path }: { path: string }) {
  const [data, setData] = useState<ReplyInfo>();
  const [error, setError] = useState("");
  const [escaped, setEscaped] = useState(false);
  useEffect(() => {
    let active = true;
    api
      .get<ReplyInfo>(path)
      .then((result) => active && setData(result))
      .catch(
        (e) => active && setError(e.message || "Could not load the reply."),
      );
    return () => {
      active = false;
    };
  }, [path]);
  if (error)
    return (
      <div className="eval-hint" role="status">
        {error}
      </div>
    );
  if (!data) return <div role="status">Loading reply…</div>;
  const { reply } = data;
  return (
    <>
      {data.code_mode_blocked && (
        <div className="eval-hint">
          Codex could not start Code Mode in this run. Check Settings → Engines
          and run the case again.
        </div>
      )}
      {reply === null ? (
        <div className="muted">No final reply was recorded.</div>
      ) : reply === "" ? (
        <div className="muted">The reply was empty.</div>
      ) : (
        <>
          <pre className="eval-reply" tabIndex={0} dir="auto">
            {escaped ? JSON.stringify(reply) : reply}
          </pre>
          <label className="muted">
            <input
              type="checkbox"
              checked={escaped}
              onChange={(e) => setEscaped(e.target.checked)}
            />{" "}
            Show as a JSON string to see spaces and line breaks
          </label>
        </>
      )}
    </>
  );
}

function ReplyDetails({
  reportId,
  caseId,
  run,
}: {
  reportId: string;
  caseId: string;
  run: RunResult;
}) {
  const [open, setOpen] = useState(false);
  const graded = run.checks.some(
    ({ check, ungraded }) =>
      !ungraded && (check.kind.startsWith("reply_") || check.kind === "judge"),
  );
  const path = `/evals/reports/${encodeURIComponent(reportId)}/${encodeURIComponent(caseId)}/${run.run}/reply`;
  return (
    <details
      className="eval-activity"
      onToggle={(e) => setOpen(e.currentTarget.open)}
    >
      <summary className="muted">
        {graded ? "View graded reply" : "View task reply"}
      </summary>
      {open && <SavedReply key={path} path={path} />}
    </details>
  );
}

function CheckSummary({ run }: { run: RunResult }) {
  if (run.error && run.checks.every((k) => k.ungraded)) return null;
  return (
    <>
      {run.checks.map(({ check, passed, ungraded, detail }, i) => {
        const oldJudgeError = incompatibleJudge(run.checks[i]);
        const skipped = ungraded || oldJudgeError;
        const number =
          check.kind === "reply_contains" && !skipped
            ? check.pattern.match(/^\^\\s\*(\d+)\\s\*\$$/)?.[1]
            : undefined;
        if (number) {
          return (
            <div key={i} className={passed ? "ok" : "error"}>
              {passed ? "✓ Reply matched" : "✗ Expected only"}{" "}
              <code>{number}</code>
              {!passed && ". Surrounding whitespace is allowed."}
            </div>
          );
        }
        const label =
          check.kind === "command"
            ? check.label || "VM command"
            : check.kind === "file_set"
              ? "Expected files only"
              : check.kind === "judge"
                ? "Judge"
                : check.kind.replaceAll("_", " ");
        const reason = oldJudgeError
          ? "This run used an agent program for grading. Choose a compatible judge."
          : detail || ("path" in check ? check.path : "");
        return (
          <div
            key={i}
            className={passed ? "ok" : skipped ? "eval-hint" : "error"}
          >
            {passed ? "✓" : skipped ? "–" : "✗"} {label}
            {reason && ` · ${reason}`}
          </div>
        );
      })}
    </>
  );
}

function caseScore(runs: RunResult[]) {
  const graded = runs.filter(scored);
  if (graded.length < 2) return "";
  return ` · ${Math.round((graded.filter((r) => r.passed).length / graded.length) * 100)}% passed`;
}

type ResultSort = "newest" | "model" | "test";

function testNames(rep: EvalReport) {
  const cases = rep.cases.map((c) => c.id);
  return (cases.length ? cases : rep.options.cases).join(", ") || "Eval";
}

function taskModels(rep: EvalReport) {
  const names = rep.cases.map((c) => c.model || c.engine || "").filter(Boolean);
  return [...new Set(names)].join(", ") || rep.options.engine || "Default engine";
}

function sortedReports(reports: EvalReport[], sort: ResultSort) {
  const key = sort === "model" ? taskModels : testNames;
  const collator = new Intl.Collator(undefined, { numeric: true, sensitivity: "base" });
  return [...reports].sort((a, b) => {
    const byName = sort === "newest" ? 0 : collator.compare(key(a), key(b));
    return byName || Date.parse(b.started_at) - Date.parse(a.started_at) || b.id.localeCompare(a.id);
  });
}

function EvalResults({
  rep,
  open,
  toggle,
  activeRun,
  deleting,
  remove,
}: {
  rep: EvalReport;
  open: boolean;
  toggle: () => void;
  activeRun: boolean;
  deleting: boolean;
  remove: () => void;
}) {
  const [history, setHistory] = useState<PreviousActions[] | null>(null);
  const legacy = rep.cases.some((c) =>
    c.runs.some((r) => !r.actions && !!r.workspace),
  );
  useEffect(() => {
    if (!open || !legacy || history) return;
    let active = true;
    api
      .get<PreviousActions[]>(
        `/evals/reports/${encodeURIComponent(rep.id)}/actions`,
      )
      .then((data) => active && setHistory(data))
      .catch(() => active && setHistory([]));
    return () => {
      active = false;
    };
  }, [open, legacy, history, rep.id]);
  const st = reportStats(rep);
  const scores = [
    st.graded && `${st.passed}/${st.graded} passed`,
    st.errors && `${st.errors} error${st.errors > 1 ? "s" : ""}`,
    st.ungraded && `${st.ungraded} ungraded`,
    st.cancelled && `${st.cancelled} cancelled`,
    st.skipped && `${st.skipped} skipped`,
  ].filter(Boolean);
  const active =
    activeRun &&
    rep.cases.find((c) => c.runs.length < (c.planned_runs ?? 0));
  const tasks = [...new Set(rep.cases.map((c) => c.engine).filter(Boolean))];
  const model = taskModels(rep);
  const tests = testNames(rep);
  const judges = [
    ...new Set(rep.cases.map((c) => c.judge_engine).filter(Boolean)),
  ];
  return (
    <div className="report">
      <div className="report-summary">
        <button className="report-head" aria-expanded={open} onClick={toggle}>
          <b>
            {open ? "▾ " : "▸ "}
            {tests}
          </b>
          <span className="muted small">
            {!activeRun && rep.status === "running" ? "interrupted" : rep.status}
            {!!st.planned &&
              ` · ${st.finished}/${st.planned} ${st.planned === 1 ? "run" : "runs"} finished`}
          </span>
          <span className="report-score">{scores.join(" · ")}</span>
          <span className="muted small eval-meta" title={rep.id}>
            {rep.options.label && <b>{rep.options.label} · </b>}
            {new Date(rep.started_at).toLocaleString()}
            {open && ` · ${rep.id}`}
          </span>
          {active && (
            <span className="eval-meta small" role="status">
              {active.id} · Run {active.runs.length + 1} of {active.planned_runs}
              {rep.phase && ` · ${rep.phase}`}
            </span>
          )}
          <span className="muted small eval-meta">
            Model: {model}
            {!!tasks.length && tasks.join(", ") !== model && ` · Engine: ${tasks.join(", ")}`}
            {judges.length > 0 && ` · Judge: ${judges.join(", ")}`}
            {" · "}Agent check:{" "}
            {rep.options.verification?.replace("_", " ") ?? "template default"}
          </span>
          {st.graded + st.ungraded > 0 && (
            <span className="muted small eval-meta">
              {st.finished - st.skipped > 1 &&
                `Average task time: ${st.avgSeconds} s · `}
              {st.input == null || st.output == null
                ? rep.scoped_usage
                  ? "Task tokens unavailable for one or more calls"
                  : "Earlier report · token totals unverified"
                : `Task tokens across runs · ${st.input.toLocaleString()} in · ${st.output.toLocaleString()} out`}
              {rep.limits &&
                !legacy &&
                Object.entries(rep.limits).map(([id, l]) => (
                  <span key={id}>
                    {" "}
                    · {id} limits: {l.context_window.toLocaleString()} context /{" "}
                    {l.max_output_tokens.toLocaleString()} output
                  </span>
                ))}
            </span>
          )}
        </button>
        {!activeRun && (
          <button
            type="button"
            className="link danger small"
            aria-label={`Delete result for ${tests}, ${rep.options.label || rep.id}`}
            disabled={deleting}
            onClick={remove}
          >
            Delete
          </button>
        )}
      </div>
      {open &&
        rep.cases.map((c) => (
          <section className="eval-detail" key={c.id}>
            <b>
              {c.id}
              {caseScore(c.runs)}
              {c.mode && (
                <span className="pill info">
                  {" "}
                  {c.mode === "vm" ? "VM" : "Files"}{" "}
                </span>
              )}
            </b>
            {(tasks.length > 1 || judges.length > 1) && (
              <span className="muted small">
                {" "}
                · {c.engine}
                {c.judge_engine && ` · Judge: ${c.judge_engine}`}
              </span>
            )}
            {!c.runs.length && (
              <span className="muted small">
                {" "}
                · {activeRun ? "Waiting for result" : "Not run"}
              </span>
            )}
            {c.runs.map((r) => (
              <div className="eval-run small" key={r.run}>
                {r.skipped ? (
                  <span className="muted">
                    Run {r.run} skipped · {r.skipped}
                  </span>
                ) : (
                  <>
                    <b
                      className={
                        r.passed ? "ok" : scored(r) ? "error" : "eval-hint"
                      }
                    >
                      Run {r.run} · {verdict(r)}
                    </b>
                    <span className="muted">
                      {" "}
                      · {Math.round(r.duration_ms / 1000)} s · Engine calls:{" "}
                      {r.llm_calls} · Tool calls: {r.tool_calls} · Helpers:{" "}
                      {r.helpers}
                      {rep.scoped_usage && r.prefill_ms != null &&
                        ` · First output wait ${(r.prefill_ms / 1000).toFixed(1)} s total`}
                      {r.skills_loaded.length > 0 &&
                        ` · Skills: ${r.skills_loaded.join(", ")}`}
                    </span>
                    {r.error && <div className="error">{r.error}</div>}
                    <CheckSummary run={r} />
                    {r.workspace && (
                      <ReplyDetails reportId={rep.id} caseId={c.id} run={r} />
                    )}
                    {legacy && !history ? (
                      <div className="muted">Checking saved tool results…</div>
                    ) : (
                      <ActionSummary
                        run={r}
                        actions={
                          r.actions ??
                          history?.find((a) => a.id === c.id && a.run === r.run)
                            ?.actions
                        }
                      />
                    )}
                  </>
                )}
              </div>
            ))}
          </section>
        ))}
    </div>
  );
}

const NEW_EVAL = `id = "my-case"
description = "Read a value without changing the project."
template = "general"
prompt = "Read build.txt. Reply with only the build number. Leave all files unchanged."
runs = 2

[files]
"build.txt" = "Build 42"

[[checks]]
kind = "reply_contains"
pattern = '^\\s*42\\s*$'

[[checks]]
kind = "file_unchanged"
path = "build.txt"

[[checks]]
kind = "file_set"
paths = ["build.txt"]
`;

/** Edit one eval case as TOML. */
function EvalEditor({
  id,
  onClose,
}: {
  id: string;
  onClose: (changed: boolean) => void;
}) {
  const isNew = id === "";
  const [text, setText] = useState(isNew ? NEW_EVAL : "");
  const [orig, setOrig] = useState(isNew ? "" : (null as string | null));
  const [source, setSource] = useState(isNew ? "new" : "");
  const [err, setErr] = useState<string | null>(null);
  useEffect(() => {
    if (isNew) return;
    api
      .get<{ toml: string; source: string }>(`/evals/${encodeURIComponent(id)}`)
      .then((r) => (setText(r.toml), setOrig(r.toml), setSource(r.source)))
      .catch((e) => setErr(e.message));
  }, [id, isNew]);
  const idInText = /^\s*id\s*=\s*"([^"]*)"/m.exec(text)?.[1] ?? "";
  const save = async () => {
    setErr(null);
    if (!idInText) return setErr('The text needs a line like: id = "my-case"');
    if (!isNew && idInText !== id)
      return setErr(
        `The id must stay "${id}". To make a copy with another id, use New case.`,
      );
    try {
      await api.put(`/evals/${encodeURIComponent(idInText)}`, { toml: text });
      onClose(true);
    } catch (e: any) {
      setErr(e.message);
    }
  };
  const remove = async () => {
    const builtin = source === "override";
    const ok = await confirmDialog({
      title: builtin ? `Reset "${id}"?` : `Delete "${id}"?`,
      message: builtin
        ? "KodoKuru deletes your version, and uses the built-in case again."
        : "KodoKuru deletes this case. Its earlier results stay.",
      ok: builtin ? "Reset" : "Delete",
      danger: true,
    });
    if (!ok) return;
    try {
      await api.del(`/evals/${encodeURIComponent(id)}`);
      onClose(true);
    } catch (e: any) {
      setErr(e.message);
    }
  };
  return (
    <div className="eval-editor">
      <h3>{isNew ? "New eval case" : `Edit ${id}`}</h3>
      <p className="muted small">
        {source === "builtin" &&
          "This is a built-in case. When you save, KodoKuru keeps your version in the home folder (evals/), and uses it in place of the built-in case. "}
        {source === "override" &&
          "This is your version of a built-in case. Reset to built-in deletes your version. "}
        Use TOML. A file-only case can inspect files and replies. Add a{" "}
        <code>[vm]</code> recipe to run commands. For text use{" "}
        <code>text_equals</code> with content or <code>file_equals</code> for
        exact bytes. Use <code>json_equals</code> with a value,{" "}
        <code>file_unchanged</code> with a fixture path, or{" "}
        <code>file_set</code> with a list of paths. The <code>command</code>{" "}
        check accepts exit_code, stdout, pattern and a label. Use{" "}
        <code>judge</code> for a rubric. See the built-in cases for examples.
      </p>
      {orig === null && !err ? (
        <p className="muted small">Loading…</p>
      ) : (
        <textarea
          className="code-edit"
          spellCheck={false}
          rows={18}
          value={text}
          onChange={(e) => (setText(e.target.value), setErr(null))}
        />
      )}
      {err && <div className="error">{err}</div>}
      <div className="row-actions">
        <button className="btn primary" disabled={text === orig} onClick={save}>
          Save
        </button>
        <button className="btn ghost" onClick={() => onClose(false)}>
          Cancel
        </button>
        <span className="grow" />
        {(source === "library" || source === "override") && (
          <button className="btn ghost danger" onClick={remove}>
            {source === "override" ? "Reset to built-in" : "Delete"}
          </button>
        )}
      </div>
    </div>
  );
}

function Evals() {
  const [cases, setCases] = useState<EvalEntry[]>([]);
  const [engines, setEngines] = useState<EvalEngine[]>([]);
  const [judge, setJudge] = useState("");
  const [reports, setReports] = useState<EvalReport[]>([]);
  const [sort, setSort] = useState<ResultSort>("newest");
  const [deleting, setDeleting] = useState(false);
  const [running, setRunning] = useState(false);
  const [sel, setSel] = useState<Set<string>>(new Set());
  const [engine, setEngine] = useState("");
  const [verification, setVerification] = useState("");
  const [runs, setRuns] = useState(0);
  const [label, setLabel] = useState("");
  const [open, setOpen] = useState<string | null>(null);
  const [err, setErr] = useState<string | null>(null);
  /** The case in the editor: an id, or "" for a new case. */
  const [editing, setEditing] = useState<string | null>(null);
  const load = () =>
    api
      .get<{
        cases: EvalEntry[];
        engines: EvalEngine[];
        reports: EvalReport[];
        running: boolean;
      }>("/evals")
      .then((r) => {
        setCases(r.cases);
        setEngines(r.engines);
        setReports(r.reports);
        setRunning(r.running);
        setSel(
          (prev) =>
            new Set(
              [...prev].filter((id) => r.cases.some((c) => c.case.id === id)),
            ),
        );
      })
      .catch((e) => setErr(e.message));
  useEffect(() => {
    load();
    return live.subscribe((m) => {
      if (m.live === "connected") {
        load();
        return;
      }
      if (m.live === "eval_failed") {
        setRunning(false);
        setErr("KodoKuru could not finish the run. Check the service log.");
        return;
      }
      if (m.live !== "eval") return;
      const rep: EvalReport = m.report;
      setReports((rs) => [rep, ...rs.filter((r) => r.id !== rep.id)]);
      setRunning(rep.status === "running");
      if (
        rep.status === "running" &&
        !rep.phase &&
        rep.cases.every((c) => !c.runs.length)
      )
        setOpen(rep.id);
    });
  }, []);
  const isActive = (rep: EvalReport) => running && rep.status === "running";
  const removable = reports.filter((rep) => !isActive(rep));
  const removeResults = async (targets: EvalReport[]) => {
    if (!targets.length || deleting) return;
    // Snapshot the exact selection before waiting for confirmation.
    const ids = new Set(targets.map((r) => r.id));
    const first = targets[0];
    const name = [
      testNames(first),
      first.options.label,
      new Date(first.started_at).toLocaleString(),
    ]
      .filter(Boolean)
      .join(" · ");
    const ok = await confirmDialog({
      title: ids.size === 1 ? "Delete this result?" : `Clear ${ids.size} results?`,
      message: (
        <>
          {ids.size === 1 && <p>{name}</p>}
          This permanently deletes the selected reports, saved replies and
          temporary eval workspaces. Your test cases, regular workspaces and
          active runs stay intact.
        </>
      ),
      ok: ids.size === 1 ? "Delete result" : "Clear results",
      danger: true,
    });
    if (!ok) return;
    setDeleting(true);
    setErr(null);
    try {
      await api.post("/evals/reports/delete", { ids: [...ids] });
      setReports((rs) => rs.filter((rep) => !ids.has(rep.id)));
      setOpen((id) => (id && ids.has(id) ? null : id));
    } catch (e: any) {
      setErr(e.message);
      await load();
    } finally {
      setDeleting(false);
    }
  };
  const selected = cases.filter((c) => sel.has(c.case.id));
  const runnable = selected.filter((c) => !c.skip_reason);
  const skipped = selected.filter((c) => c.skip_reason);
  const judged = runnable.filter(needsJudge);
  const vmRuns = runnable.reduce(
    (n, c) => n + (c.case.vm ? runs || c.case.runs : 0),
    0,
  );
  const count = runnable.reduce((n, c) => n + (runs || c.case.runs), 0);
  const groups: [string, EvalEntry[]][] = [
    ["File checks", cases.filter((c) => !c.case.vm && !needsJudge(c))],
    ["VM cases", cases.filter((c) => c.case.vm)],
    ["Judge cases", cases.filter(needsJudge)],
    ["All", cases],
  ];
  const tasks = engines.filter((e) =>
    runnable.every((c) => c.allowed.includes(e.id)),
  );
  const judges = engines.filter(
    (e) => e.can_judge && judged.every((c) => c.allowed.includes(e.id)),
  );
  const same = judged.every((c) =>
    engines.some((e) => e.id === (engine || c.default_engine) && e.can_judge),
  );
  const defaults = [...new Set(runnable.map((c) => c.default_engine))];
  const chosenJudge =
    judged.length && judges.some((e) => e.id === judge) ? judge : "";
  const warning = !runnable.length
    ? ""
    : !runnable.every((c) =>
          c.allowed.includes(engine || c.default_engine || ""),
        )
      ? "Choose a task engine that all selected cases can use."
      : !chosenJudge && !same
        ? judges.length
          ? "Choose a judge for the marked cases. Codex and Claude Code can run the task."
          : "These cases need a judge. Add an OpenAI-compatible chat engine in Settings → Engines or select cases without a judge."
        : "";
  const run = async () => {
    if (!runnable.length || warning || running) return;
    setErr(null);
    setRunning(true);
    try {
      await api.post("/evals/run", {
        cases: selected.map((c) => c.case.id),
        engine,
        judge_engine: chosenJudge,
        verification: verification || null,
        runs,
        label,
      });
    } catch (e: any) {
      setRunning(false);
      setErr(e.message);
    }
  };
  const toggle = (id: string) => {
    const n = new Set(sel);
    n.has(id) ? n.delete(id) : n.add(id);
    setSel(n);
    setErr(null);
  };
  return (
    <div>
      <p className="muted">
        Each run uses a fresh workspace. Start with File checks for a quick test
        without a VM or judge.
      </p>
      <div
        className="row-actions eval-presets"
        role="group"
        aria-label="Select cases"
      >
        {groups.map(([name, entries]) => (
          <button
            key={name}
            className="btn small"
            disabled={!entries.length}
            aria-pressed={
              entries.length > 0 &&
              entries.length === sel.size &&
              entries.every((c) => sel.has(c.case.id))
            }
            onClick={() => {
              setSel(new Set(entries.map((c) => c.case.id)));
              setErr(null);
            }}
          >
            {name} · {entries.length}
          </button>
        ))}
        <button
          className="btn small ghost"
          disabled={!sel.size}
          onClick={() => {
            setSel(new Set());
            setErr(null);
          }}
        >
          Clear
        </button>
        <button className="btn small" onClick={() => setEditing("")}>
          New case
        </button>
      </div>
      {editing !== null && (
        <EvalEditor
          id={editing}
          onClose={(changed) => (setEditing(null), changed && load())}
        />
      )}
      <table className="health evals">
        <tbody>
          {cases.map((entry) => {
            const { case: c, source } = entry;
            return (
              <tr key={c.id} className={sel.has(c.id) ? "eval-selected" : ""}>
                <td>
                  <input
                    type="checkbox"
                    aria-label={c.id}
                    id={`eval-select-${c.id}`}
                    checked={sel.has(c.id)}
                    onChange={() => toggle(c.id)}
                  />
                </td>
                <td>
                  <label htmlFor={`eval-select-${c.id}`}>
                    <b>{c.id}</b>
                  </label>{" "}
                  {source !== "builtin" && (
                    <span className="muted small">{source} </span>
                  )}
                  {c.vm && (
                    <span
                      className={entry.skip_reason ? "pill warn" : "pill info"}
                    >
                      {entry.skip_reason ? "VM unavailable" : "VM"}
                    </span>
                  )}{" "}
                  {needsJudge(entry) && (
                    <span className="pill info">Judge</span>
                  )}
                  <div className="muted small">{c.description || c.prompt}</div>
                  <div className="muted small eval-compact">
                    {c.template}
                    {c.skill && ` · ${c.skill}`} · {c.checks.length} checks ·{" "}
                    {c.runs} runs
                  </div>
                </td>
                <td className="small eval-wide">{c.template}</td>
                <td className="small eval-wide">{c.skill ?? ""}</td>
                <td className="small eval-wide">
                  {c.checks.length} checks · {c.runs} runs
                </td>
                <td>
                  <button
                    className="btn small ghost"
                    onClick={() => setEditing(c.id)}
                  >
                    Edit
                  </button>
                </td>
              </tr>
            );
          })}
        </tbody>
      </table>
      <div className="eval-plan small" role="status">
        {selected.length === 0 ? (
          "Select one or more cases above."
        ) : (
          <b>
            {selected.length} selected · {count} {count === 1 ? "run" : "runs"}{" "}
            ready
            {vmRuns > 0
              ? ` · ${vmRuns} disposable VM${vmRuns === 1 ? "" : "s"}`
              : ""}
          </b>
        )}
        {skipped.length > 0 && (
          <div className="eval-hint">
            {runnable.length
              ? `Will skip ${skipped.length} VM case${skipped.length > 1 ? "s" : ""}. `
              : "No selected VM case can run. "}
            {[...new Set(skipped.map((c) => c.skip_reason))].join(" ")}
          </div>
        )}
      </div>
      <div className="eval-selects">
        <label>
          Task engine
          <select
            value={engine}
            onChange={(e) => {
              setEngine(e.target.value);
              setErr(null);
            }}
          >
            <option value="">
              {defaults.length === 1 && defaults[0]
                ? `${defaults[0]} (default)`
                : "Workspace default"}
            </option>
            {engine && !tasks.some((e) => e.id === engine) && (
              <option value={engine} disabled>
                {engine} (unavailable)
              </option>
            )}
            {tasks.map((h) => (
              <option key={h.id} value={h.id}>
                {h.id}
              </option>
            ))}
          </select>
        </label>
        {judged.length > 0 && (
          <label>
            Judge
            <select
              value={chosenJudge}
              disabled={!judges.length}
              onChange={(e) => {
                setJudge(e.target.value);
                setErr(null);
              }}
            >
              <option value="">
                {same
                  ? "Same as task engine"
                  : judges.length
                    ? "Choose a judge"
                    : "No compatible engine"}
              </option>
              {judges.map((j) => (
                <option key={j.id} value={j.id}>
                  {j.id}
                </option>
              ))}
            </select>
          </label>
        )}
        <label>
          Agent check
          <select
            value={verification}
            onChange={(e) => setVerification(e.target.value)}
          >
            <option value="">Template default</option>
            <option value="off">None</option>
            <option value="self_check">Self-check</option>
            <option value="reviewer">Independent reviewer</option>
          </select>
        </label>
        <label>
          Runs per case
          <select value={runs} onChange={(e) => setRuns(+e.target.value)}>
            <option value={0}>Case default</option>
            {[1, 2, 3, 5, 10].map((n) => (
              <option key={n} value={n}>
                {n}
              </option>
            ))}
          </select>
        </label>
      </div>
      {warning ? (
        <p className="eval-hint small" role="status">
          {warning}
        </p>
      ) : (
        judged.length > 0 && (
          <p className="muted small">
            The judge receives the grading criteria, final reply and files named
            in each marked case. The agent check runs separately.
          </p>
        )
      )}
      <div className="inline-form wrap eval-start">
        <input
          placeholder="Run name (optional)"
          aria-label="Run name"
          value={label}
          onChange={(e) => setLabel(e.target.value)}
        />
        <button
          className="btn primary"
          disabled={running || !runnable.length || !!warning}
          onClick={run}
        >
          {running
            ? "Running…"
            : runnable.length
              ? `Run ${runnable.length} case${runnable.length > 1 ? "s" : ""}`
              : "Run cases"}
        </button>
        {running && (
          <button
            className="btn ghost"
            onClick={() =>
              api.post("/evals/cancel").catch((e) => setErr(e.message))
            }
          >
            Cancel
          </button>
        )}
      </div>
      {err && <div className="error">{err}</div>}
      <div className="row-actions eval-history">
        <h3 className="grow">Results</h3>
        {!!reports.length && (
          <>
            <label className="small">
              Sort by{" "}
              <select
                value={sort}
                onChange={(e) => setSort(e.target.value as ResultSort)}
              >
                <option value="newest">Newest first</option>
                <option value="model">Model</option>
                <option value="test">Test</option>
              </select>
            </label>
            <button
              type="button"
              className="btn small ghost danger"
              disabled={deleting || !removable.length}
              onClick={() => removeResults(removable)}
            >
              {deleting ? "Deleting…" : "Clear results"}
            </button>
          </>
        )}
      </div>
      {!!reports.length && (
        <p className="muted small">
          Only runs marked Passed or Failed count toward a score. Expand Tool
          activity to see individual attempts.
        </p>
      )}
      {!reports.length && <p className="muted small">No eval runs yet.</p>}
      {sortedReports(reports, sort).map((rep) => (
        <EvalResults
          rep={rep}
          activeRun={isActive(rep)}
          deleting={deleting}
          remove={() => removeResults([rep])}
          key={rep.id}
          open={open === rep.id}
          toggle={() => setOpen(open === rep.id ? null : rep.id)}
        />
      ))}
    </div>
  );
}

/** One workspace's settings, opened from its menu in the sidebar. */
export function WorkspaceSettingsPage({
  wsId, name, rename, tab, setTab, openNav, onClose, ...props
}: {
  wsId: string;
  name: string;
  rename?: boolean;
  tab: WsTab;
  setTab: (tab: WsTab) => void;
  openNav: () => void;
  isAdmin: boolean;
  workspaces: WorkspaceSummary[];
  onClose: () => void;
  onChanged: () => void;
}) {
  const [edit, setEdit] = useState(rename ? { previous: name, value: name } : null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const cancel = () => { setEdit(null); setError(""); };
  const saveName = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!edit || busy || !edit.value.trim()) return;
    setBusy(true);
    try {
      await api.put(`/workspaces/${wsId}/name`, { previous: edit.previous, name: edit.value.trim() });
      props.onChanged();
      cancel();
    } catch (e: any) {
      setError(e.message);
    } finally {
      setBusy(false);
    }
  };
  const identity = edit ? (
    <form className="ws-rename" onSubmit={saveName}>
      <input aria-label="Workspace name" value={edit.value} maxLength={120} autoFocus
        onFocus={e => e.target.select()} disabled={busy}
        onChange={e => { setEdit({ ...edit, value: e.target.value }); setError(""); }}
        onKeyDown={e => { if (e.key === "Escape") cancel(); }} />
      <button className="btn small primary" disabled={busy || !edit.value.trim()}>Rename</button>
      <button className="btn small ghost" type="button" disabled={busy} onClick={cancel}>Cancel</button>
      <span className={error ? "error small" : "muted small"} role="status">
        {error || "The workspace folder keeps its name."}
      </span>
    </form>
  ) : (
    <div className="ws-name-row">
      <span aria-hidden="true">|</span>
      <bdi title={name}>{name}</bdi>
      <button className="icon-btn" aria-label="Rename workspace"
        onClick={() => setEdit({ previous: name, value: name })}><Pencil /></button>
    </div>
  );
  return (
    <SettingsPage title="Workspace settings" identity={identity} openNav={openNav} onClose={onClose}
      groups={WS_GROUPS} labels={WS_LABELS} tab={tab} setTab={setTab}>
      <div className="settings-body ws-settings-body">
        <h2>{WS_LABELS[tab]}</h2>
        {tab === "markdown" && <WorkspaceExport id={wsId} name={name} />}
        <WorkspaceSettingsView wsId={wsId} tab={tab} {...props} />
      </div>
    </SettingsPage>
  );
}

export type WsTab =
  | "agent"
  | "engines"
  | "checks"
  | "permissions"
  | "refs"
  | "markdown"
  | "advanced";
const WS_GROUPS: SettingsGroup<WsTab>[] = [
  ["Workflow", ["agent", "engines", "checks"]],
  ["Workspace", ["permissions", "refs", "markdown", "advanced"]],
];
const WS_LABELS: Record<WsTab, string> = {
  agent: "Agent",
  engines: "Engines",
  checks: "Checks",
  permissions: "Permissions",
  refs: "Workspace access",
  markdown: "Export Markdown",
  advanced: "Advanced",
};

function EnginesAllowed({
  engines,
  value,
  onChange,
}: {
  engines: { id: string; kind: string }[];
  value: string[];
  onChange: (v: string[]) => void;
}) {
  const [open, setOpen] = useState(false);
  const hint = (
    <>
      This list applies to the main agent, helpers, reviewer, and voice and
      image tools. The chat menu shows only allowed chat engines. Leave all
      boxes clear to allow all engines available to the workspace owner.
    </>
  );
  const kindLabel = (k: string) =>
    k === "tts" ? "voice" : k === "image" ? "image" : "chat";
  return (
    <div className="field-group">
      <span className="field-label">
        Engines this workspace can use
        <InfoTip hint={hint} open={open} onToggle={() => setOpen(!open)} />
      </span>
      <div className="checks-inline">
        {engines.map(({ id, kind }) => (
          <label key={id} className="check">
            <input
              type="checkbox"
              checked={value.includes(id)}
              onChange={(ev) =>
                onChange(
                  ev.target.checked
                    ? [...value, id]
                    : value.filter((x) => x !== id),
                )
              }
            />{" "}
            {id} <span className="muted small">{kindLabel(kind)}</span>
          </label>
        ))}
      </div>
      {open && <span className="muted small block">{hint}</span>}
      <span className="muted small block">
        {value.length
          ? `${value.length} selected.`
          : "All available engines are allowed."}
      </span>
      {value.some((id) => !engines.some((e) => e.id === id)) && (
        <span className="muted small block">
          Some selected engines are unavailable.{" "}
          <button type="button" className="btn small" onClick={() => onChange([])}>
            Clear selection and allow all available engines
          </button>
        </span>
      )}
    </div>
  );
}

function WorkspaceSettingsView({
  wsId,
  tab,
  isAdmin,
  workspaces,
  onChanged,
}: {
  wsId: string;
  isAdmin: boolean;
  workspaces: WorkspaceSummary[];
  onChanged?: () => void;
  tab: WsTab;
}) {
  const [s, setS] = useState<WorkspaceSettings | null>(null);
  const [saved, setSaved] = useState("");
  const [root, setRoot] = useState("");
  const [confined, setConfined] = useState(false);
  const [owner, setOwner] = useState("");
  const [users, setUsers] = useState<User[]>([]);
  const [msg, setMsg] = useState<string | null>(null);
  const [profiles, setProfiles] = useState<PromptProfile[]>([]);
  const { info: engines, error: catalogError } = useEngineCatalog();
  const [vms, setVms] = useState<string[]>([]);
  const [skills, setSkills] = useState<string[]>([]);
  useEffect(() => {
    api.get<any>(`/workspaces/${wsId}`).then((r) => {
      setS(r.manifest.settings);
      setSaved(JSON.stringify(r.manifest.settings));
      setRoot(r.root);
      setConfined(!!r.confined);
      setOwner(r.manifest.owner ?? "");
      setVms((r.envs ?? []).map((e: any) => e.recipe.name));
    }).catch(e => setMsg(e.message));
    api
      .get<{
        skills: { skill: { name: string } }[];
      }>(`/workspaces/${wsId}/skills`)
      .then((r) => setSkills(r.skills.map((x) => x.skill.name)));
    if (isAdmin)
      api.get<{ users: User[] }>("/users").then((r) => setUsers(r.users));
    api
      .get<{ profiles: PromptProfile[] }>("/prompts")
      .then((r) => setProfiles(r.profiles));
  }, [wsId, isAdmin]);
  if (!s) return <p role="status">{msg || "Loading settings…"}</p>;
  const { visible, chat, inherited, only, current } = workspaceEngines(engines, s, confined);
  const levelsFor = (id: string) => {
    const engine = id ? chat.find((e) => e.id === id) : inherited;
    return engine ? effortLevels(engine) : [];
  };
  const levels = current ? effortLevels(current) : [];
  // Keep the user's draft intact while they toggle boxes. Apply corrections
  // only on Save, so reselecting an engine restores its original settings.
  const next = { ...s };
  if (only && only.id !== s.default_engine) {
    next.default_engine = only.id;
    if (s.thinking && !levels.includes(s.thinking)) next.thinking = null;
  }
  const resets: string[] = [];
  if (engines && chat.length) {
    for (const key of ["helper_engine", "reviewer_engine"] as const) {
      if (s[key] && !chat.some((e) => e.id === s[key])) {
        next[key] = null;
        resets.push(key === "helper_engine" ? "Helper" : "Reviewer");
      }
    }
  }
  const problem = !engines
    ? catalogError ?? ""
    : s.allowed_engines.length && !chat.length
      ? "Allow a chat engine in Permissions."
      : s.default_engine && !current
        ? "Choose an allowed agent engine in Engines."
        : "";
  const dirty = JSON.stringify(next) !== saved;
  const set = (k: keyof WorkspaceSettings, v: any) => (
    setS({ ...s, [k]: v }),
    setMsg(null)
  );
  const num = (v: string, min = 0) => Math.max(min, Math.floor(+v || 0));
  const policy = (
    k: "command_policy" | "paid_engine_policy" | "skill_policy" | "env_policy",
    label: string,
    hint: string,
  ) => (
    <Field label={label} hint={hint}>
      <select value={s[k]} onChange={(e) => set(k, e.target.value)}>
        <option value="ask">Ask me each time</option>
        <option value="auto">Allow without asking</option>
      </select>
    </Field>
  );
  const save = () =>
    api.put(`/workspaces/${wsId}/settings`, next).then(
      () => {
        setSaved(JSON.stringify(next));
        setS((draft) => (draft === s ? next : draft));
        setMsg("Saved.");
        onChanged?.();
      },
      (e) => setMsg(e.message),
    );

  return (
    <>
      <div className="ws-section" hidden={tab !== "refs"}>
        <WorkspaceReferences
          wsId={wsId}
          workspaces={workspaces}
          onChanged={onChanged}
        />
      </div>
      <div className="ws-section" hidden={tab === "refs" || tab === "markdown"}>
        <div className="form ws-fields" key={tab}>
          {tab === "agent" && (
            <>
              <Field
                label="Way of working"
                hint="Autonomous: the agent does the work of each request on its own. Plan first: the agent can only investigate until you approve its plan. KodoKuru enforces this. You can also change it in the chat box."
              >
                <select
                  value={s.approval_mode}
                  onChange={(e) => set("approval_mode", e.target.value)}
                >
                  <option value="autonomous">Autonomous</option>
                  <option value="plan_first">Plan first</option>
                </select>
              </Field>
              <Field
                label="Working style"
                hint="Instructions about how the agent works, for example step by step with checks (engineering), or free for stories (creative). The style never changes what the agent is allowed to do."
              >
                <select
                  value={s.prompt_profile}
                  onChange={(e) => set("prompt_profile", e.target.value)}
                >
                  {profiles.map((p) => (
                    <option key={p.name} value={p.name}>
                      {p.name} — {p.description}
                    </option>
                  ))}
                </select>
              </Field>
              <Field
                label="Writing style"
                hint="ASD-STE100: the agent writes at least 80% of its text in Simplified Technical English (short sentences, simple words). This applies to replies, reports, documents, comments and commit messages."
              >
                <select
                  value={s.writing_style ?? "ste"}
                  onChange={(e) => set("writing_style", e.target.value)}
                >
                  <option value="ste">
                    ASD-STE100 Simplified Technical English
                  </option>
                  <option value="plain">No style rule</option>
                </select>
              </Field>
              <Field
                label="Time-taken summary"
                hint="KodoKuru adds a summary of the time that a run took under the final reply, with the working time and the waiting time. KodoKuru measures this itself."
              >
                <select
                  value={s.time_summary ?? "long"}
                  onChange={(e) => set("time_summary", e.target.value)}
                >
                  <option value="long">
                    Long runs only (2 min or more, a checklist, or many tool
                    calls)
                  </option>
                  <option value="always">Every run</option>
                  <option value="off">Off</option>
                </select>
              </Field>
              <Field
                label="Extra instructions"
                hint="Text that KodoKuru adds to the agent's instructions in this workspace, for example the conventions of a project."
              >
                <textarea
                  rows={4}
                  value={s.prompt_extra ?? ""}
                  onChange={(e) => set("prompt_extra", e.target.value)}
                />
              </Field>
            </>
          )}

          {tab === "engines" && (
            <>
              <EngineSelect
                label="Agent engine"
                hint="The model that the agent of this workspace uses. You can also change it in the chat box."
                chat={chat}
                value={next.default_engine}
                onChange={(v) => {
                  setS({
                    ...s,
                    default_engine: v,
                    thinking:
                      s.thinking && levelsFor(v).includes(s.thinking)
                        ? s.thinking
                        : null,
                  });
                  setMsg(null);
                }}
                emptyLabel={only ? undefined : `Automatic (${inherited?.id ?? "none"})`}
              />
              <Field
                label="Thinking level"
                hint="This overrides the engine setting in this workspace. If a helper model does not support the level, it keeps its own setting."
              >
                <select
                  aria-label="Thinking level"
                  disabled={!levels.length}
                  value={
                    s.thinking && levels.includes(s.thinking) ? s.thinking : ""
                  }
                  onChange={(e) => set("thinking", e.target.value || null)}
                >
                  <option value="">The engine's own setting</option>
                  {levels.map((level) => (
                    <option key={level} value={level}>
                      {effortLabel(level)}
                    </option>
                  ))}
                </select>
                {!levels.length && (
                  <span className="muted small">
                    This model has no reasoning effort control.
                  </span>
                )}
              </Field>
              <EngineSelect
                label="Helper engine"
                hint="The engine of the helpers: short-lived agents that do one task for the agent (checks, exploration, parallel work). With Claude as the agent engine, select a local engine here. Then Claude directs the work, and your hardware does the helper work without your Claude quota."
                chat={chat}
                value={next.helper_engine ?? ""}
                onChange={(v) => set("helper_engine", v || null)}
                emptyLabel="The same as the agent"
              />
              <Field
                label="Helpers at the same time"
                hint="The largest number of helpers that work at the same time. The engine's own limit of requests at a time also applies."
              >
                <input
                  type="number"
                  min={1}
                  max={16}
                  value={s.max_parallel_helpers}
                  onChange={(e) =>
                    set("max_parallel_helpers", num(e.target.value, 1))
                  }
                />
              </Field>
              <Field
                label="Wait for an offline engine"
                hint="Minutes that a run waits when its engine is offline. After that, the run pauses. 0: wait until the engine is back."
              >
                <input
                  type="number"
                  min={0}
                  value={s.engine_wait_minutes}
                  onChange={(e) =>
                    set("engine_wait_minutes", num(e.target.value))
                  }
                />
              </Field>
            </>
          )}

          {tab === "checks" && (
            <>
              <Check
                label="Require a checklist before changes"
                hint="The agent must write its steps, and mark the step that it works on, before it can change anything. Until then it can only investigate. KodoKuru enforces this."
                checked={s.require_checklist ?? true}
                onChange={(v) => set("require_checklist", v)}
              />
              <Field
                label="Reminders about open checklist steps"
                hint="When the agent gives its final reply while steps are still open, KodoKuru tells it this many times to finish or update them. 0: no reminders."
              >
                <input
                  type="number"
                  min={0}
                  value={s.checklist_reminders}
                  onChange={(e) =>
                    set("checklist_reminders", num(e.target.value))
                  }
                />
              </Field>
              <Field
                label="Check before a reply counts as done"
                hint="Self-check: the model judges its own reply. Independent reviewer: a new helper, which did not see how the work was done, checks the result. Only a pass from a reviewer shows as Verified."
              >
                <select
                  value={s.verification}
                  onChange={(e) => set("verification", e.target.value)}
                >
                  <option value="off">No check</option>
                  <option value="self_check">Self-check</option>
                  <option value="reviewer">Independent reviewer</option>
                </select>
              </Field>
              {s.verification === "self_check" && (
                <Field
                  label="Self-checks in a run"
                  hint="How many times the agent can check its reply and continue the work, before the run stops."
                >
                  <input
                    type="number"
                    min={0}
                    value={s.max_self_checks}
                    onChange={(e) =>
                      set("max_self_checks", num(e.target.value))
                    }
                  />
                </Field>
              )}
              {s.verification === "reviewer" && (
                <>
                  <EngineSelect
                    label="Reviewer engine"
                    hint="The engine that checks the finished work. A different model finds different mistakes."
                    chat={chat}
                    value={next.reviewer_engine ?? ""}
                    onChange={(v) => set("reviewer_engine", v || null)}
                    emptyLabel="The same as the agent"
                  />
                  <Field
                    label="Reviewer skill"
                    hint="The instructions that the reviewer follows."
                  >
                    <select
                      value={s.reviewer_skill}
                      onChange={(e) => set("reviewer_skill", e.target.value)}
                    >
                      {!skills.includes(s.reviewer_skill) && (
                        <option value={s.reviewer_skill}>
                          {s.reviewer_skill} (not in this workspace)
                        </option>
                      )}
                      {skills.map((k) => (
                        <option key={k} value={k}>
                          {k}
                        </option>
                      ))}
                    </select>
                  </Field>
                  <Field
                    label="Reviews in a run"
                    hint="How many times the reviewer can send the work back to the agent, before the run stops."
                  >
                    <input
                      type="number"
                      min={0}
                      value={s.max_reviews}
                      onChange={(e) => set("max_reviews", num(e.target.value))}
                    />
                  </Field>
                </>
              )}
            </>
          )}

          {tab === "permissions" && (
            <>
              {isAdmin && (
                <Field
                  label="Owner"
                  hint="The user that the workspace belongs to. Admins see all workspaces. A member sees only their own workspaces."
                >
                  <select
                    value={owner}
                    onChange={(e) => {
                      const o = e.target.value;
                      api.put(`/workspaces/${wsId}/owner`, { owner: o }).then(
                        () => {
                          setOwner(o);
                          const u = users.find((x) => x.id === o);
                          setConfined(u?.role === "member");
                          setMsg(
                            `Now ${u?.name ?? "someone else"}'s workspace.`,
                          );
                        },
                        (e) => setMsg(e.message),
                      );
                    }}
                  >
                    {!users.some((u) => u.id === owner) && (
                      <option value={owner}>No owner (admins only)</option>
                    )}
                    {users.map((u) => (
                      <option key={u.id} value={u.id}>
                        {u.name} ({u.role})
                      </option>
                    ))}
                  </select>
                </Field>
              )}
              {confined ? (
                <p className="note small">
                  {isAdmin
                    ? "This workspace belongs to a member. Thus it"
                    : "This workspace"}{" "}
                  runs commands only in its own VMs, and it can use only the
                  engines that an admin shares with members.
                </p>
              ) : (
                <Check
                  label="Run commands only in this workspace's VMs"
                  hint="On: the agent runs commands only in the VMs of this workspace, isolated from your machine. Off: the agent can also run commands directly on the machine where KodoKuru runs, in the workspace folder, with your user's rights. This needs a host environment, and it is for trusted work only."
                  checked={s.vm_only}
                  onChange={(v) => set("vm_only", v)}
                />
              )}
              {policy(
                "env_policy",
                "Create the VMs that the agent proposes",
                "The agent proposes the VMs that the work needs. Ask me: you see each proposal, and you can change it before KodoKuru makes the VMs.",
              )}
              {policy(
                "command_policy",
                "Run commands",
                "Ask me: you approve each command before it runs. Allow: the agent runs commands in the environments of this workspace without asking.",
              )}
              {policy(
                "skill_policy",
                "Save new skills",
                "The agent can write new skills (instructions for a type of work). Ask me: you approve each new or changed skill.",
              )}
              {isAdmin && !confined && (
                <SkillPublishingField
                  value={s.skill_publishing}
                  onChange={(v) => set("skill_publishing", v)}
                />
              )}
              {policy(
                "paid_engine_policy",
                "Use paid engines",
                "Ask me: you approve each use of an engine that costs money (an engine with the cost set to paid).",
              )}
              {engines && (visible.length > 0 || s.allowed_engines.length > 0) && (
                <EnginesAllowed
                  engines={visible.map((e) => ({
                    id: e.id,
                    kind: e.kind ?? "chat",
                  }))}
                  value={s.allowed_engines}
                  onChange={(v) => set("allowed_engines", v)}
                />
              )}
            </>
          )}

          {tab === "advanced" && (
            <>
              <Field
                label="Tool steps in a run"
                hint="A run pauses after this number of tool rounds. Empty or 0: no limit. A run that repeats the same tool calls with the same results pauses after 6 rounds in all cases."
              >
                <input
                  type="number"
                  min={0}
                  placeholder="No limit"
                  value={s.max_steps_per_run || ""}
                  onChange={(e) =>
                    set("max_steps_per_run", num(e.target.value))
                  }
                />
              </Field>
              <Field
                label="Continue after a cut-off reply"
                hint="When the output limit cuts a reply, KodoKuru tells the agent to continue. This is how many times, before the run pauses."
              >
                <input
                  type="number"
                  min={0}
                  value={s.max_continuations}
                  onChange={(e) =>
                    set("max_continuations", num(e.target.value))
                  }
                />
              </Field>
              <Field
                label="Largest tool result in the conversation (bytes)"
                hint="A longer tool result goes to /outputs in full, and the agent gets the start, the end and how to read the rest. Make it smaller for a model with a small context."
              >
                <input
                  type="number"
                  min={2000}
                  value={s.tool_output_limit}
                  onChange={(e) =>
                    set("tool_output_limit", num(e.target.value, 2000))
                  }
                />
              </Field>
              <Field
                label="Compact the conversation at (% of the context)"
                hint="When the prompt gets to this part of the engine's context, KodoKuru makes the old part of the conversation shorter. It keeps the original text, and the agent can read it again."
              >
                <input
                  type="number"
                  min={30}
                  max={100}
                  step={5}
                  value={Math.round(s.compaction.trigger * 100)}
                  onChange={(e) =>
                    set("compaction", {
                      ...s.compaction,
                      trigger: Math.min(100, num(e.target.value, 30)) / 100,
                    })
                  }
                />
              </Field>
              <Field
                label="Keep the latest part as it is (% of the context)"
                hint="When KodoKuru compacts, it does not change the latest part of the conversation, up to this part of the context."
              >
                <input
                  type="number"
                  min={5}
                  max={80}
                  step={5}
                  value={Math.round(s.compaction.keep_recent * 100)}
                  onChange={(e) =>
                    set("compaction", {
                      ...s.compaction,
                      keep_recent: Math.min(80, num(e.target.value, 5)) / 100,
                    })
                  }
                />
              </Field>
              <Check
                label="Make a checkpoint of the files before each run"
                hint="With a checkpoint, you can go back: edit or remove one of your messages, and the files go back to the state before it."
                checked={s.auto_checkpoints}
                onChange={(v) => set("auto_checkpoints", v)}
              />
              {s.auto_checkpoints && (
                <Field
                  label="Automatic checkpoints to keep"
                  hint="KodoKuru removes older automatic checkpoints. It keeps checkpoints that you make yourself."
                >
                  <input
                    type="number"
                    min={1}
                    value={s.keep_checkpoints}
                    onChange={(e) =>
                      set("keep_checkpoints", num(e.target.value, 1))
                    }
                  />
                </Field>
              )}
              {vms.length > 1 && (
                <Field
                  label="Default VM"
                  hint="The VM where commands run when the agent does not name a VM."
                >
                  <select
                    value={s.default_environment ?? ""}
                    onChange={(e) =>
                      set("default_environment", e.target.value || null)
                    }
                  >
                    <option value="">None: the agent must name the VM</option>
                    {vms.map((v) => (
                      <option key={v} value={v}>
                        {v}
                      </option>
                    ))}
                  </select>
                </Field>
              )}
              <Check
                label="Save the full requests to the model, for debugging"
                hint={
                  <>
                    KodoKuru saves each request that it sends to the engine in
                    this workspace's <code>debug/requests</code> folder. The
                    requests contain the prompts and file contents. Export never
                    includes them. Keep this off, unless you look for a problem
                    with an engine.
                  </>
                }
                checked={s.capture_requests}
                onChange={(v) => set("capture_requests", v)}
              />
              <p className="muted small">
                Folder: <code>{root}</code>. Everything of this workspace is in
                this folder, also the VM disks. To move KodoKuru to a different
                machine, stop KodoKuru (this stops the VMs), then copy the home
                folder. To move only this workspace, stop KodoKuru, then copy
                this folder into the <code>workspaces</code> folder of the other
                home.
              </p>
            </>
          )}

          {problem && <div className="error small" role="alert">{problem}</div>}
          {only && only.id !== s.default_engine && (
            <div className="muted small">The agent will use {only.id}, the only allowed chat engine.</div>
          )}
          {resets.length > 0 && (
            <div className="muted small">
              {resets.join(" and ")} will use the agent engine when you save.
            </div>
          )}
        </div>
        <div className="row-actions ws-save">
          <button className="btn primary" disabled={!dirty || !!problem || !engines} onClick={save}>
            Save
          </button>
          {dirty && <span className="muted small">Not saved yet.</span>}
          {msg && <span className="muted small" role="status">{msg}</span>}
        </div>
      </div>
    </>
  );
}

function ConnectionSecurity({ app }: { app: AppState }) {
  const t = app.tls;
  return (
    <div className={`conn-sec ${t?.post_quantum ? "ok" : "warn"}`}>
      <h3>This connection</h3>
      {!t ? (
        <p className="small">
          Not encrypted: KodoKuru uses plain HTTP (it started with --no-tls).
        </p>
      ) : t.post_quantum ? (
        <p className="small">
          Post-quantum protection: {t.version.replace("TLSv1_3", "TLS 1.3")}{" "}
          with the hybrid key exchange <code>{t.key_exchange}</code> (X25519 +
          ML-KEM-768). A quantum computer cannot decrypt a recording of this
          traffic later.
        </p>
      ) : (
        <p className="small">
          Classical protection only: your browser uses{" "}
          <code>{t.key_exchange || "unknown"}</code>. KodoKuru offers a
          post-quantum key exchange, but this browser does not support it. For
          post-quantum protection, update the browser (Chrome 131 or later,
          Firefox 132 or later, Safari 26 or later).
        </p>
      )}
      <p className="muted small">
        The vault uses 256-bit keys (XChaCha20-Poly1305, Argon2id). Quantum
        computers do not make these keys much weaker. The signature of the
        certificate is still classical, because browsers do not accept
        post-quantum certificates yet.
      </p>
    </div>
  );
}

function Security({ app }: { app: AppState }) {
  const [cur, setCur] = useState("");
  const [nw, setNw] = useState("");
  const [pw, setPw] = useState("");
  const [msg, setMsg] = useState<string | null>(null);
  const [key, setKey] = useState<string | null>(null);
  return (
    <div className="form">
      <ConnectionSecurity app={app} />
      <h3>Change your password</h3>
      <p className="muted small">
        You are logged in as <b>{app.user?.name}</b> ({app.user?.role}). A new
        password logs out your other browsers.
      </p>
      <label>
        Current password{" "}
        <input
          type="password"
          value={cur}
          onChange={(e) => setCur(e.target.value)}
        />
      </label>
      <label>
        New password (8 characters or more){" "}
        <input
          type="password"
          value={nw}
          onChange={(e) => setNw(e.target.value)}
        />
      </label>
      <button
        className="btn primary"
        disabled={!cur || nw.length < 8}
        onClick={() =>
          api.post("/password", { current: cur, new: nw }).then(
            () => (setMsg("The password is changed."), setCur(""), setNw("")),
            (e) => setMsg(e.message),
          )
        }
      >
        Change password
      </button>
      {app.user?.role === "admin" && (
        <>
          <h3>Recovery key</h3>
          <p className="muted small">
            The recovery key unlocks KodoKuru if all admins forget their
            passwords. Keep it in a safe place, away from this machine. A new
            recovery key replaces the old one, and the old one stops working.
          </p>
          <label>
            Your password{" "}
            <input
              type="password"
              value={pw}
              onChange={(e) => setPw(e.target.value)}
            />
          </label>
          <button
            className="btn"
            disabled={!pw}
            onClick={() =>
              api
                .post<{ recovery_key: string }>("/recovery-key", {
                  password: pw,
                })
                .then(
                  (r) => (setKey(r.recovery_key), setPw("")),
                  (e) => setMsg(e.message),
                )
            }
          >
            Make a new recovery key
          </button>
          {key && <div className="recovery-key">{key}</div>}
        </>
      )}
      {msg && <div className="muted">{msg}</div>}
    </div>
  );
}

function About({ app }: { app: AppState }) {
  const [doc, setDoc] = useState<any>(null);
  useEffect(() => {
    api.get("/doctor").then(setDoc);
  }, []);
  return (
    <div>
      <p>
        KodoKuru <b>{app.version}</b> on <b>{app.machine}</b>
      </p>
      <p className="muted small">Home: {app.home}</p>
      <details className="small">
        <summary>Inter font license</summary>
        <pre className="plain">{interLicense}</pre>
      </details>
      <h3>VM check</h3>
      {app.user?.role === "admin" ? (
        <VmCheck />
      ) : (
        <p className="muted small">
          {app.vm_checked
            ? "VMs work on this machine."
            : "An admin did not check VMs on this machine yet."}
        </p>
      )}
      <h3>VM prerequisites</h3>
      {doc && (
        <table className="health">
          <tbody>
            {doc.report.checks.map((c: any) => (
              <tr key={c.name}>
                <td>
                  <span className={`dot-s ${c.ok ? "online" : "offline"}`} />{" "}
                  {c.name}
                </td>
                <td className="small">{c.detail}</td>
                <td className="muted small">{c.ok ? "" : c.hint}</td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
      <p className="muted small">
        To install missing items, run <code>kodokuru doctor --fix</code> in a
        terminal on the KodoKuru machine.
      </p>
    </div>
  );
}

/** Prompt profiles: the working style in the system prompt. */
function Prompts() {
  const [list, setList] = useState<PromptProfile[]>([]);
  const [edit, setEdit] = useState<{
    name: string;
    text: string;
    isNew?: boolean;
  } | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const load = () =>
    api
      .get<{ profiles: PromptProfile[] }>("/prompts")
      .then((r) => setList(r.profiles));
  useEffect(() => {
    load();
  }, []);
  const save = async () => {
    if (!edit) return;
    setErr(null);
    try {
      await api.put(`/prompts/${edit.name}`, { text: edit.text });
      setEdit(null);
      load();
    } catch (e: any) {
      setErr(e.message);
    }
  };
  return (
    <div className="form">
      <p className="muted small">
        A working style is the part of the agent's instructions that tells how
        it works: for example step by step with checks, or free for stories.
        Each workspace selects one (Workspace settings → Agent). A working style
        never changes what the agent is allowed to do: KodoKuru itself enforces
        approvals, read-only modes and sandboxes. Engines can add text for their
        model (<code>prompt_append</code>), and workspaces can add their own
        instructions. The Inference panel of a workspace shows the full result.
      </p>
      {list.map((p) => (
        <div key={p.name} className="skill-card">
          <div>
            <b>{p.name}</b> <span className="pill info">{p.source}</span>
          </div>
          <div className="muted small">{p.description}</div>
          <div className="row-actions">
            <button
              className="btn small ghost"
              onClick={() => setEdit({ name: p.name, text: p.text })}
            >
              Edit
            </button>
            {p.source !== "builtin" && (
              <button
                className="btn small ghost danger"
                onClick={async () =>
                  (await confirmDialog(
                    p.source === "overridden"
                      ? {
                          title: `Use the built-in ${p.name} again?`,
                          message:
                            "KodoKuru deletes your version of this working style.",
                          ok: "Reset to built-in",
                          danger: true,
                        }
                      : {
                          title: `Delete the working style ${p.name}?`,
                          message:
                            "Workspaces that use it get the engineering style.",
                          ok: "Delete",
                          danger: true,
                        },
                  )) && api.del(`/prompts/${p.name}`).then(load)
                }
              >
                {p.source === "overridden" ? "Reset to built-in" : "Delete"}
              </button>
            )}
          </div>
        </div>
      ))}
      <button
        className="btn ghost small"
        onClick={() => setEdit({ name: "", text: "", isNew: true })}
      >
        New working style
      </button>
      {edit && (
        <div className="skill-edit">
          {edit.isNew && (
            <input
              placeholder="Name (a-z, 0-9 and -)"
              value={edit.name}
              onChange={(e) => setEdit({ ...edit, name: e.target.value })}
            />
          )}
          <textarea
            rows={16}
            value={edit.text}
            onChange={(e) => setEdit({ ...edit, text: e.target.value })}
          />
          <div className="row-actions">
            <button className="btn primary" onClick={save}>
              Save
            </button>
            <button className="btn ghost" onClick={() => setEdit(null)}>
              Cancel
            </button>
          </div>
          {err && <div className="error small">{err}</div>}
        </div>
      )}
    </div>
  );
}

/** Earlier library versions of a skill (kept on every save). */
function SkillHistory({
  name,
  onRestore,
}: {
  name: string;
  onRestore: (skill: Skill) => void;
}) {
  const [versions, setVersions] = useState<
    { version: string; text: string; skill: Skill | null }[]
  >([]);
  useEffect(() => {
    api
      .get<{
        versions: { version: string; text: string; skill: Skill | null }[];
      }>(`/skills/${encodeURIComponent(name)}/history`)
      .then(
        (r) => setVersions(r.versions),
        () => {},
      );
  }, [name]);
  if (!versions.length) return null;
  return (
    <details>
      <summary className="small">Earlier versions ({versions.length})</summary>
      {versions.map((v) => (
        <details key={v.version} className="tool-schema">
          <summary className="small">
            {v.version}{" "}
            <button
              className="link small"
              disabled={!v.skill}
              onClick={() => v.skill && onRestore(v.skill)}
            >
              Load into the editor
            </button>
          </summary>
          <pre className="plain small">{v.text}</pre>
        </details>
      ))}
    </details>
  );
}

/** Render only the chat engines that this workspace can use. */
export function EngineSelect({
  label,
  chat,
  value,
  onChange,
  emptyLabel,
  hint,
}: {
  label: string;
  chat: EngineEntry[];
  value: string;
  onChange: (v: string) => void;
  emptyLabel?: string;
  /** What the choice does (under the control, and as a tooltip). */
  hint?: string;
}) {
  const stale = !!value && !chat.some((e) => e.id === value);
  const placeholder = ":choose"; // Engine IDs cannot contain a colon.
  return (
    <Field label={label} hint={hint}>
      <select
        disabled={!chat.length}
        value={!chat.length ? "" : stale ? placeholder : value}
        onChange={(e) => onChange(e.target.value)}
      >
        {!chat.length ? (
          <option value="">No allowed chat engine</option>
        ) : (
          <>
            {stale && <option disabled value={placeholder}>Choose an allowed engine</option>}
            {emptyLabel && <option value="">{emptyLabel}</option>}
          </>
        )}
        {chat.map((e) => (
          <option key={e.id} value={e.id}>
            {e.id} ({typeLabel(e)}
            {e.model ? `, ${e.model}` : ""})
          </option>
        ))}
      </select>
    </Field>
  );
}

/** Admins: user accounts and roles. */
function Users({ app }: { app: AppState }) {
  const [users, setUsers] = useState<User[]>([]);
  const [adding, setAdding] = useState(false);
  const [name, setName] = useState("");
  const [role, setRole] = useState<"member" | "admin">("member");
  const [pw, setPw] = useState("");
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);
  const [resetFor, setResetFor] = useState<string | null>(null);
  const [resetPw, setResetPw] = useState("");
  const load = () =>
    api.get<{ users: User[] }>("/users").then((r) => setUsers(r.users));
  useEffect(() => {
    load();
  }, []);
  const run = (p: Promise<unknown>, ok: string) =>
    p.then(
      () => (setMsg({ ok: true, text: ok }), load()),
      (e) => setMsg({ ok: false, text: e.message }),
    );
  const me = app.user?.id;
  return (
    <div className="form">
      <p className="muted small">
        <b>Admins</b> see and manage all: all workspaces, engines, secrets,
        skills and users. The password of an admin unlocks KodoKuru after a
        restart. <b>Members</b> see only their own workspaces. They can use only
        the engines that an admin shares with them (Settings → Engines), and
        their workspaces run commands only in their own VMs. The password of a
        member cannot decrypt anything. Thus after a restart, an admin must log
        in first.
      </p>
      <div className="user-list">
        {users.map((u) => (
          <div key={u.id} className="skill-card user-card">
            <div className="user-row">
              <b>{u.name}</b>
              <span className={`pill ${u.role === "admin" ? "accent" : ""}`}>
                {u.role}
              </span>
              {u.id === me && <span className="muted small">you</span>}
              <span className="grow" />
              <span className="muted small">
                {u.workspaces ?? 0} workspace{u.workspaces === 1 ? "" : "s"}
              </span>
            </div>
            {u.role === "admin" && !u.can_unlock && (
              <div className="muted small">
                This admin can unlock KodoKuru after the next login.
              </div>
            )}
            {resetFor === u.id ? (
              <div className="row-actions">
                <input
                  type="password"
                  className="grow"
                  placeholder="New password (8 characters or more)"
                  autoComplete="new-password"
                  value={resetPw}
                  onChange={(e) => setResetPw(e.target.value)}
                />
                <button
                  className="btn small primary"
                  disabled={resetPw.length < 8}
                  onClick={() =>
                    run(
                      api.put(`/users/${u.id}`, { password: resetPw }),
                      `${u.name} has a new password. KodoKuru logged out their browsers.`,
                    ).then(() => (setResetFor(null), setResetPw("")))
                  }
                >
                  Set password
                </button>
                <button
                  className="btn small ghost"
                  onClick={() => (setResetFor(null), setResetPw(""))}
                >
                  Cancel
                </button>
              </div>
            ) : (
              <div className="row-actions">
                {u.id !== me && (
                  <button
                    className="btn small ghost"
                    onClick={() => (setResetFor(u.id), setResetPw(""))}
                  >
                    Set a new password
                  </button>
                )}
                {u.id === me && (
                  <span className="muted small">
                    You change your own password in Security.
                  </span>
                )}
                {u.id !== me && (
                  <button
                    className="btn small ghost"
                    onClick={() =>
                      run(
                        api.put(`/users/${u.id}`, {
                          role: u.role === "admin" ? "member" : "admin",
                        }),
                        u.role === "admin"
                          ? `${u.name} is now a member.`
                          : `${u.name} is now an admin.`,
                      )
                    }
                  >
                    {u.role === "admin" ? "Make member" : "Make admin"}
                  </button>
                )}
                {u.id !== me && (
                  <button
                    className="btn small ghost danger"
                    onClick={async () =>
                      (await confirmDialog({
                        title: `Remove ${u.name}?`,
                        message:
                          "They cannot log in after this. Their workspaces stay. Admins see them, and can give them to a different user.",
                        ok: "Remove",
                        danger: true,
                      })) &&
                      run(api.del(`/users/${u.id}`), `${u.name} removed.`)
                    }
                  >
                    Remove
                  </button>
                )}
              </div>
            )}
          </div>
        ))}
      </div>
      {msg && (
        <div className={msg.ok ? "ok small" : "error small"}>{msg.text}</div>
      )}
      {!adding ? (
        <button className="btn" onClick={() => (setAdding(true), setMsg(null))}>
          Add a user
        </button>
      ) : (
        <div className="skill-edit">
          <h3>Add a user</h3>
          <label>
            User name
            <input
              value={name}
              autoFocus
              autoComplete="off"
              placeholder="For example alex"
              onChange={(e) => setName(e.target.value)}
            />
          </label>
          <div className="role-choice">
            {(["member", "admin"] as const).map((r) => (
              <button
                key={r}
                type="button"
                className={`template ${role === r ? "on" : ""}`}
                onClick={() => setRole(r)}
              >
                <b>{r === "member" ? "Member" : "Admin"}</b>
                <span className="muted small">
                  {r === "member"
                    ? "Only their own workspaces, with the engines that you share."
                    : "All, also users, secrets and all workspaces."}
                </span>
              </button>
            ))}
          </div>
          <label>
            Password (8 characters or more; tell it to the user, who can change
            it in Settings → Security)
            <input
              type="password"
              autoComplete="new-password"
              value={pw}
              onChange={(e) => setPw(e.target.value)}
            />
          </label>
          <div className="row-actions">
            <button
              className="btn primary"
              disabled={!name.trim() || pw.length < 8}
              onClick={() =>
                run(
                  api.post("/users", { name, role, password: pw }),
                  `${name.trim().toLowerCase()} can log in now.`,
                ).then(() => (setAdding(false), setName(""), setPw("")))
              }
            >
              Add user
            </button>
            <button className="btn ghost" onClick={() => setAdding(false)}>
              Cancel
            </button>
          </div>
        </div>
      )}
    </div>
  );
}
