import { useEffect, useState } from "react";
import { api, live } from "../api";
import { VmCheck } from "./VmCheck";
import { Close, Download } from "./Icons";
import { confirmDialog } from "./Dialog";
import { WorkspaceReferences } from "./References";
import {
  Engines,
  engineList,
  defaultChat,
  typeLabel,
  type EnginesInfo,
} from "./Engines";
import type {
  AppState,
  EngineHealth,
  EvalCase,
  EvalReport,
  PromptProfile,
  Skill,
  SkillReport,
  User,
  WorkspaceSettings,
  WorkspaceSummary,
} from "../types";

type Tab =
  | "users"
  | "engines"
  | "secrets"
  | "prompts"
  | "skills"
  | "evals"
  | "security"
  | "export"
  | "about";

/** KodoKuru-wide settings (the cogwheel). A workspace's own settings open
 *  from the sidebar instead: see WorkspaceSettingsDialog. */
export function Settings({
  app,
  health,
  onClose,
  initial,
}: {
  app: AppState;
  health: EngineHealth[];
  onClose: () => void;
  /** Open on this tab (e.g. "export"), optionally for one workspace. */
  initial?: { tab?: string; ws?: string };
}) {
  const isAdmin = app.user?.role === "admin";
  // Members manage only their own workspaces and password.
  const tabs: Tab[] = isAdmin
    ? [
        "engines",
        "secrets",
        "prompts",
        "skills",
        "evals",
        "users",
        "security",
        "export",
        "about",
      ]
    : ["security", "export", "about"];
  const [tab, setTab] = useState<Tab>(
    tabs.includes(initial?.tab as Tab)
      ? (initial!.tab as Tab)
      : isAdmin
        ? "engines"
        : "security",
  );
  return (
    <div className="settings">
      <div className="settings-head">
        <h1>Settings</h1>
        <button className="btn ghost" onClick={onClose}>
          Done
        </button>
      </div>
      <div className="tabs">
        {tabs.map((t) => (
          <button
            key={t}
            className={tab === t ? "on" : ""}
            onClick={() => setTab(t)}
          >
            {t[0].toUpperCase() + t.slice(1)}
          </button>
        ))}
      </div>
      <div className="settings-body">
        {tab === "engines" && <Engines health={health} />}
        {tab === "secrets" && <Secrets />}
        {tab === "prompts" && <Prompts />}
        {tab === "skills" && <Skills />}
        {tab === "evals" && <Evals health={health} />}
        {tab === "users" && <Users app={app} />}
        {tab === "security" && <Security app={app} />}
        {tab === "export" && <Export isAdmin={isAdmin} only={initial?.ws} />}
        {tab === "about" && <About app={app} />}
      </div>
    </div>
  );
}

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
    what: "When each model call ran, which engine, token counts, speed and errors. No text.",
  },
  {
    id: "conversation",
    label: "Conversations",
    what: "Your messages, the agents' replies, their tool calls, notices and checks, as a readable transcript and raw events.",
    sensitive: true,
  },
  {
    id: "thinking",
    label: "The models' thinking",
    what: "Reasoning shown in the Thought process sections.",
    under: "conversation",
  },
  {
    id: "tool_results",
    label: "Tool results",
    what: "What commands printed and what the agents read. Can quote file contents.",
    sensitive: true,
    under: "conversation",
  },
  {
    id: "prompts",
    label: "Prompts",
    what: "Prompt profiles and each workspace's extra instructions.",
  },
  {
    id: "skills",
    label: "Skills",
    what: "The skill library and each workspace's skills.",
  },
  {
    id: "ledger",
    label: "Ledger, tasks and checklists",
    what: "Requirements, decisions, known failures and tests the agents recorded.",
  },
  {
    id: "evals",
    label: "Evals",
    what: "Eval cases and results.",
    admin: true,
  },
  {
    id: "requests",
    label: "Saved request bodies",
    what: "Everything sent to the model, file contents included. Only exists for workspaces that save request bodies (a debugging setting).",
    sensitive: true,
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
  const [inc, setInc] = useState<Set<string>>(
    new Set(only ? PRESETS.diagnostics : PRESETS.review),
  );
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
        Download one .zip to share for a review of how KodoKuru and its agents
        work, or with a problem report. You choose what goes in. Settings,
        engines (without keys) and versions are always included.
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
          the workspaces you can see ({spaces.length})
        </label>
        <label className="check">
          <input type="radio" checked={!all} onChange={() => setAll(false)} />{" "}
          Only these:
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
        <legend>What to include</legend>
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
        Never included: the workspace files, attachments, command outputs,
        checkpoints, VM disks, the vault and API keys. Any secret value that
        appears in the text is replaced by «secret:NAME».
        {!isAdmin && " As a member, you export only your own workspaces."}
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
          <span className="muted small">Choose at least one workspace.</span>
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
        Secrets are encrypted in the home folder's vault with a key only your
        password (or recovery key) can unlock. Values are never shown again or
        sent to agents.
      </p>
      <ul className="secret-list">
        {names.map((n) => (
          <li key={n}>
            <code>secret:{n}</code>
            <button
              className="link danger"
              onClick={async () =>
                (await confirmDialog({
                  title: `Delete secret ${n}?`,
                  message:
                    "Engines or VMs that use it stop working until you add it again.",
                  ok: "Delete",
                  danger: true,
                })) && api.del(`/secrets/${n}`).then(load)
              }
            >
              delete
            </button>
          </li>
        ))}
        {!names.length && <li className="muted">No secrets yet.</li>}
      </ul>
      <div className="inline-form">
        <input
          placeholder="name, e.g. omlx"
          value={name}
          onChange={(e) => setName(e.target.value)}
        />
        <input
          placeholder="value"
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

function Skills() {
  const [skills, setSkills] = useState<SkillReport[]>([]);
  const [groups, setGroups] = useState<[string, string][]>([]);
  const [edit, setEdit] = useState<Skill | null>(null);
  const [isNew, setIsNew] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const load = () =>
    api
      .get<{ skills: SkillReport[]; groups: [string, string][] }>("/skills")
      .then((r) => (setSkills(r.skills), setGroups(r.groups)));
  useEffect(() => {
    load();
  }, []);
  const save = async () => {
    if (!edit) return;
    try {
      await api.put(`/skills/${encodeURIComponent(edit.name)}`, {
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
        <label>
          Name (lowercase-with-dashes)
          <input
            value={edit.name}
            disabled={!isNew}
            onChange={(e) => set("name", e.target.value)}
          />
        </label>
        <label>
          Description — decides when the skill is used; start with "Use when…"
          <input
            value={edit.description}
            onChange={(e) => set("description", e.target.value)}
          />
        </label>
        <label>
          Extra tool groups it unlocks (comma separated)
          <input
            value={edit.tools.join(", ")}
            onChange={(e) =>
              set(
                "tools",
                e.target.value
                  .split(",")
                  .map((x) => x.trim())
                  .filter(Boolean),
              )
            }
          />
        </label>
        <div className="muted small">
          {groups.map(([g, d]) => `${g}: ${d}`).join(" · ")}
        </div>
        <label>
          Instructions (Markdown)
          <textarea
            rows={16}
            value={edit.body}
            onChange={(e) => set("body", e.target.value)}
          />
        </label>
        <div className="muted small">
          ~{Math.round((edit.body.length * 2) / 7)} tokens — keep skills short;
          local models have small context windows.
        </div>
        {!isNew && (
          <SkillHistory
            name={edit.name}
            onRestore={(body) => set("body", body)}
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
      <p className="muted">
        Skills are procedures the agent loads only when a task needs them.
        Built-ins ship with KodoKuru; saving one makes your own copy that
        overrides it. New workspaces copy the skills their template lists. The
        flags help keep the library small and distinct: remove skills that are
        never used, shorten large ones, merge overlapping ones, and add evals so
        changes can be measured.
      </p>
      <button
        className="btn"
        onClick={() => {
          setIsNew(true);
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
            <div className="small">
              used {r.uses}× · in {r.workspaces} workspace
              {r.workspaces === 1 ? "" : "s"} · ~{r.tokens} tokens · {r.evals}{" "}
              eval{r.evals === 1 ? "" : "s"}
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
                className="link danger small"
                onClick={async (e) => {
                  e.stopPropagation();
                  if (
                    await confirmDialog(
                      r.source === "override"
                        ? {
                            title: `Restore the built-in ${r.skill.name}?`,
                            message: "Your version of this skill is removed.",
                            ok: "Restore built-in",
                            danger: true,
                          }
                        : {
                            title: `Delete ${r.skill.name}?`,
                            message:
                              "It's removed from the skill library. Workspaces that already use it keep their copy.",
                            ok: "Delete",
                            danger: true,
                          },
                    )
                  )
                    api.del(`/skills/${r.skill.name}`).then(load);
                }}
              >
                {r.source === "override" ? "restore built-in" : "delete"}
              </button>
            )}
          </div>
        ))}
      </div>
    </div>
  );
}

/** Pass rate over runs that ran; skipped runs don't count. */
function pct(r: { runs: { passed: boolean; skipped?: string | null }[] }) {
  const ran = r.runs.filter((x) => !x.skipped);
  if (!ran.length) return r.runs.length ? "skipped" : "–";
  return `${Math.round((ran.filter((x) => x.passed).length / ran.length) * 100)}%`;
}

/** Totals; token counts are "unknown" when any run didn't report them. */
function reportStats(rep: EvalReport) {
  const runs = rep.cases.flatMap((c) => c.runs).filter((r) => !r.skipped);
  const skipped = rep.cases.flatMap((c) => c.runs).length - runs.length;
  const passed = runs.filter((r) => r.passed).length;
  const known = runs.every(
    (r) => r.prompt_tokens != null && r.completion_tokens != null,
  );
  const tokens = known
    ? runs.reduce(
        (a, r) => a + (r.prompt_tokens ?? 0) + (r.completion_tokens ?? 0),
        0,
      )
    : null;
  const ms = runs.reduce((a, r) => a + r.duration_ms, 0);
  return {
    runs: runs.length,
    skipped,
    passed,
    tokens,
    avgSec: runs.length ? Math.round(ms / runs.length / 1000) : 0,
  };
}

const NEW_EVAL = `id = "my-case"
description = "What this case tests, in one sentence."
# The template of the temporary workspace: general, software-dev,
# reverse-engineering or game-master.
template = "general"
# The message that the agent gets.
prompt = "Write a Python script hello.py that prints Hello."
# How many times KodoKuru runs the case.
runs = 2

# Files in the workspace before the run (path = content).
[files]
"README.md" = "A small project."

# The checks. All must pass.
[[checks]]
kind = "file_contains"
path = "hello.py"
pattern = "print"

[[checks]]
kind = "reply_contains"
pattern = "(?i)hello"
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
        The format is TOML. Check kinds: <code>file_exists</code>,{" "}
        <code>file_absent</code>, <code>file_contains</code>,{" "}
        <code>file_not_contains</code>, <code>file_equals</code> (path, and
        pattern or content); <code>reply_contains</code>,{" "}
        <code>reply_not_contains</code> (pattern); <code>state_matches</code>{" "}
        (game state); <code>command</code> (runs in the case's VM, set with{" "}
        <code>[vm]</code>); <code>judge</code> (a model grades the result with a
        rubric). Patterns are regular expressions.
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

function Evals({ health }: { health: EngineHealth[] }) {
  const [cases, setCases] = useState<{ case: EvalCase; source: string }[]>([]);
  const [reports, setReports] = useState<EvalReport[]>([]);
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
        cases: { case: EvalCase; source: string }[];
        reports: EvalReport[];
        running: boolean;
      }>("/evals")
      .then((r) => {
        setCases(r.cases);
        setReports(r.reports);
        setRunning(r.running);
      });
  useEffect(() => {
    load();
    return live.subscribe((m) => {
      if (m.live !== "eval") return;
      const rep: EvalReport = m.report;
      setReports((rs) => [rep, ...rs.filter((r) => r.id !== rep.id)]);
      setRunning(rep.status === "running");
    });
  }, []);
  const run = async () => {
    setErr(null);
    try {
      await api.post("/evals/run", {
        cases: [...sel],
        engine,
        verification: verification || null,
        runs,
        label,
      });
      setRunning(true);
      setOpen(null);
    } catch (e: any) {
      setErr(e.message);
    }
  };
  const toggle = (id: string) => {
    const n = new Set(sel);
    n.has(id) ? n.delete(id) : n.add(id);
    setSel(n);
  };
  const chat = health.filter((h) => h.kind === "chat");
  return (
    <div>
      <p className="muted">
        An eval is a small task from start to end. KodoKuru runs it in a
        temporary workspace and checks the result. It runs each case several
        times, because agents do not always do the same thing. Use evals to see
        if a change helps on your hardware: a different engine, a different
        check mode or an edited skill.
      </p>
      <div className="row-actions">
        <button className="btn" onClick={() => setEditing("")}>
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
          {cases.map(({ case: c, source }) => (
            <tr key={c.id}>
              <td>
                <input
                  type="checkbox"
                  checked={sel.has(c.id)}
                  onChange={() => toggle(c.id)}
                />
              </td>
              <td>
                <b>{c.id}</b> <span className="muted small">{source}</span>
                <div className="muted small">{c.description || c.prompt}</div>
              </td>
              <td className="small">{c.template}</td>
              <td className="small">{c.skill ?? ""}</td>
              <td className="small">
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
          ))}
        </tbody>
      </table>
      <div className="inline-form wrap">
        <select value={engine} onChange={(e) => setEngine(e.target.value)}>
          <option value="">Engine: workspace default</option>
          {chat.map((h) => (
            <option key={h.id} value={h.id}>
              Engine: {h.id}
            </option>
          ))}
        </select>
        <select
          value={verification}
          onChange={(e) => setVerification(e.target.value)}
        >
          <option value="">Verification: template default</option>
          <option value="off">Verification: off</option>
          <option value="self_check">Verification: self-check</option>
          <option value="reviewer">Verification: independent reviewer</option>
        </select>
        <select value={runs} onChange={(e) => setRuns(+e.target.value)}>
          <option value={0}>Runs: each case's own</option>
          {[1, 2, 3, 5, 10].map((n) => (
            <option key={n} value={n}>
              Runs: {n} per case
            </option>
          ))}
        </select>
        <input
          placeholder="Label (e.g. qwen3 + reviewer)"
          value={label}
          onChange={(e) => setLabel(e.target.value)}
        />
        <button className="btn primary" disabled={running} onClick={run}>
          {running
            ? "Running…"
            : sel.size
              ? `Run ${sel.size} case${sel.size > 1 ? "s" : ""}`
              : "Run all"}
        </button>
        {running && (
          <button
            className="btn ghost"
            onClick={() => api.post("/evals/cancel")}
          >
            Cancel
          </button>
        )}
      </div>
      {err && <div className="error">{err}</div>}
      <h3>Results</h3>
      {!reports.length && <p className="muted small">No eval runs yet.</p>}
      {reports.map((rep) => {
        const st = reportStats(rep);
        return (
          <div
            key={rep.id}
            className="report"
            onClick={() => setOpen(open === rep.id ? null : rep.id)}
          >
            <div className="report-head">
              <b>{rep.options.label || rep.id}</b>
              <span className="muted small">
                {rep.status} · {rep.options.engine || "default engine"} ·{" "}
                {rep.options.verification ?? "template verification"}
              </span>
              <span className="report-score">
                {st.passed}/{st.runs} passed
                {st.skipped ? ` · ${st.skipped} skipped` : ""}
              </span>
              <span className="muted small">
                ~{st.avgSec}s/run ·{" "}
                {st.tokens == null
                  ? "tokens unknown (not reported by the server)"
                  : `${st.tokens.toLocaleString()} tokens`}
                {rep.limits &&
                  Object.entries(rep.limits).map(([id, l]) => (
                    <span key={id}>
                      {" "}
                      · {id}: {l.context_window.toLocaleString()} ctx /{" "}
                      {l.max_output_tokens.toLocaleString()} out
                    </span>
                  ))}
              </span>
            </div>
            {open === rep.id && (
              <table className="health" onClick={(e) => e.stopPropagation()}>
                <tbody>
                  {rep.cases.map((c) => (
                    <tr key={c.id}>
                      <td>
                        <b>{c.id}</b>
                      </td>
                      <td>{pct(c)}</td>
                      <td className="small">
                        {c.runs.map((r) => (
                          <div key={r.run}>
                            {r.skipped ? (
                              <span className="muted">
                                run {r.run}: skipped — {r.skipped}
                              </span>
                            ) : (
                              <>
                                run {r.run}: {r.passed ? "pass" : "fail"} ·{" "}
                                {Math.round(r.duration_ms / 1000)}s ·{" "}
                                {r.llm_calls} calls
                                {r.prefill_ms != null &&
                                  ` · ${Math.round(r.prefill_ms / 1000)}s prefill`}{" "}
                                · {r.helpers} helpers
                              </>
                            )}
                            {r.skills_loaded.length
                              ? ` · skills: ${r.skills_loaded.join(", ")}`
                              : ""}
                            {r.error && (
                              <span className="error"> · {r.error}</span>
                            )}
                            {r.checks
                              .filter((k) => !k.passed)
                              .map((k, i) => (
                                <div key={i} className="error small">
                                  ✗ {k.check.kind}: {k.detail}
                                </div>
                              ))}
                          </div>
                        ))}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            )}
          </div>
        );
      })}
    </div>
  );
}

/** One workspace's settings, opened from its menu in the sidebar. */
export function WorkspaceSettingsDialog({
  wsId,
  name,
  isAdmin,
  workspaces,
  onClose,
  onChanged,
}: {
  wsId: string;
  name: string;
  isAdmin: boolean;
  workspaces: WorkspaceSummary[];
  onClose: () => void;
  /** The list of workspaces must be loaded again. */
  onChanged?: () => void;
}) {
  useEffect(() => {
    const key = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, [onClose]);
  return (
    <div className="modal-bg" onClick={onClose}>
      <div
        className="modal ws-settings"
        role="dialog"
        aria-label="Workspace settings"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="modal-head">
          <div>
            <div className="muted small">Workspace settings</div>
            <h2>{name}</h2>
          </div>
          <button className="icon-btn" onClick={onClose} aria-label="Close">
            <Close />
          </button>
        </div>
        <WorkspaceSettingsView
          wsId={wsId}
          isAdmin={isAdmin}
          workspaces={workspaces}
          onChanged={onChanged}
        />
      </div>
    </div>
  );
}

type WsTab =
  "agent" | "engines" | "checks" | "permissions" | "refs" | "advanced";
const WS_TABS: [WsTab, string][] = [
  ["agent", "Agent"],
  ["engines", "Engines"],
  ["checks", "Checks"],
  ["permissions", "Permissions"],
  ["refs", "Workspace access"],
  ["advanced", "Advanced"],
];

/** An ⓘ next to a setting: hover or focus shows what the setting does at
 *  once; a click or a tap keeps the text open under the setting (phones
 *  have no hover). */
function InfoTip({
  hint,
  open,
  onToggle,
}: {
  hint: React.ReactNode;
  open: boolean;
  onToggle: () => void;
}) {
  return (
    <span className="info-tip">
      <button
        type="button"
        className="info-btn"
        aria-label={open ? "Hide the explanation" : "What does this do?"}
        aria-expanded={open}
        onClick={(e) => {
          e.preventDefault();
          e.stopPropagation();
          onToggle();
        }}
      >
        <svg width="14" height="14" viewBox="0 0 24 24" aria-hidden="true">
          <circle
            cx="12"
            cy="12"
            r="9.5"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.8"
          />
          <circle cx="12" cy="7.6" r="1.3" fill="currentColor" />
          <path
            d="M12 11v6"
            stroke="currentColor"
            strokeWidth="2"
            strokeLinecap="round"
          />
        </svg>
      </button>
      {!open && (
        <span className="info-bubble" role="tooltip">
          {hint}
        </span>
      )}
    </span>
  );
}

/** One setting: its name with an ⓘ, and the control. */
export function Field({
  label,
  hint,
  children,
}: {
  label: React.ReactNode;
  hint?: React.ReactNode;
  children: React.ReactNode;
}) {
  const [open, setOpen] = useState(false);
  return (
    <label>
      <span className="field-label">
        {label}
        {hint && (
          <InfoTip hint={hint} open={open} onToggle={() => setOpen(!open)} />
        )}
      </span>
      {children}
      {open && <span className="muted small block">{hint}</span>}
    </label>
  );
}

function Check({
  label,
  hint,
  checked,
  onChange,
}: {
  label: React.ReactNode;
  hint: React.ReactNode;
  checked: boolean;
  onChange: (v: boolean) => void;
}) {
  const [open, setOpen] = useState(false);
  return (
    <label className="check top">
      <input
        type="checkbox"
        checked={checked}
        onChange={(e) => onChange(e.target.checked)}
      />
      <span>
        <span className="field-label">
          {label}
          <InfoTip hint={hint} open={open} onToggle={() => setOpen(!open)} />
        </span>
        {open && <span className="muted small block">{hint}</span>}
      </span>
    </label>
  );
}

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
      The agent does not choose its own engine: you choose it (in this settings
      tab or in the chat box). But the agent can choose an engine in two places:
      for a helper that it gives a task to, and for a voice or image tool. This
      list limits these choices. If you select engines, the agent engine, helper
      engine and reviewer engine must be in the list too. None selected: all
      engines.
    </>
  );
  const kindLabel = (k: string) =>
    k === "tts" ? "voice" : k === "image" ? "image" : "chat";
  return (
    <div className="field-group">
      <span className="field-label">
        Engines that the agent can use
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
          : "None selected: all engines."}
      </span>
    </div>
  );
}

function WorkspaceSettingsView({
  wsId,
  isAdmin,
  workspaces,
  onChanged,
}: {
  wsId: string;
  isAdmin: boolean;
  workspaces: WorkspaceSummary[];
  onChanged?: () => void;
}) {
  const [tab, setTab] = useState<WsTab>("agent");
  const [s, setS] = useState<WorkspaceSettings | null>(null);
  const [saved, setSaved] = useState("");
  const [root, setRoot] = useState("");
  const [confined, setConfined] = useState(false);
  const [owner, setOwner] = useState("");
  const [users, setUsers] = useState<User[]>([]);
  const [msg, setMsg] = useState<string | null>(null);
  const [profiles, setProfiles] = useState<PromptProfile[]>([]);
  const [engines, setEngines] = useState<EnginesInfo | null>(null);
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
    });
    api
      .get<{ skills: { skill: { name: string } }[] }>(
        `/workspaces/${wsId}/skills`,
      )
      .then((r) => setSkills(r.skills.map((x) => x.skill.name)));
    if (isAdmin)
      api.get<{ users: User[] }>("/users").then((r) => setUsers(r.users));
    api
      .get<{ profiles: PromptProfile[] }>("/prompts")
      .then((r) => setProfiles(r.profiles));
    api.get<EnginesInfo>("/engines").then(setEngines);
  }, [wsId, isAdmin]);
  if (!s) return null;
  const dirty = JSON.stringify(s) !== saved;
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
    api.put(`/workspaces/${wsId}/settings`, s).then(
      () => (setSaved(JSON.stringify(s)), setMsg("Saved.")),
      (e) => setMsg(e.message),
    );

  return (
    <div className="ws-settings-body">
      <div className="seg ws-tabs" role="tablist">
        {WS_TABS.map(([k, label]) => (
          <button
            key={k}
            role="tab"
            aria-selected={tab === k}
            className={tab === k ? "on" : ""}
            onClick={() => setTab(k)}
          >
            {label}
          </button>
        ))}
      </div>

      {tab === "refs" ? (
        <WorkspaceReferences
          wsId={wsId}
          workspaces={workspaces}
          onChanged={onChanged}
        />
      ) : (
        <div className="form">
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
                info={engines}
                value={s.default_engine}
                onChange={(v) => set("default_engine", v)}
                emptyLabel={`Default engine (${defaultChat(engines) || "none"})`}
              />
              <Field
                label="Thinking level"
                hint="How much the model thinks before it replies. More thinking is slower, but better for hard tasks. Engines without this level use the nearest level (Claude has no Minimal; other engines stop at High). You can also change it in the chat box."
              >
                <select
                  value={s.thinking ?? ""}
                  onChange={(e) => set("thinking", e.target.value || null)}
                >
                  <option value="">The engine's own setting</option>
                  <option value="minimal">Minimal</option>
                  <option value="low">Low</option>
                  <option value="medium">Medium</option>
                  <option value="high">High</option>
                  <option value="xhigh">Extra high (Claude)</option>
                  <option value="max">Max (Claude)</option>
                </select>
              </Field>
              <EngineSelect
                label="Helper engine"
                hint="The engine of the helpers: short-lived agents that do one task for the agent (checks, exploration, parallel work). With Claude as the agent engine, select a local engine here. Then Claude directs the work, and your hardware does the helper work without your Claude quota."
                info={engines}
                value={s.helper_engine ?? ""}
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
                    info={engines}
                    value={s.reviewer_engine ?? ""}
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
              {policy(
                "paid_engine_policy",
                "Use paid engines",
                "Ask me: you approve each use of an engine that costs money (an engine with the cost set to paid).",
              )}
              {engineList(engines).length > 0 && (
                <EnginesAllowed
                  engines={engineList(engines).map((e) => ({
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

          <div className="row-actions ws-save">
            <button className="btn primary" disabled={!dirty} onClick={save}>
              Save
            </button>
            {dirty && <span className="muted small">Not saved yet.</span>}
            {msg && <span className="muted">{msg}</span>}
          </div>
        </div>
      )}
    </div>
  );
}

function ConnectionSecurity({ app }: { app: AppState }) {
  const t = app.tls;
  return (
    <div className={`conn-sec ${t?.post_quantum ? "ok" : "warn"}`}>
      <h3>This connection</h3>
      {!t ? (
        <p className="small">
          Not encrypted: KodoKuru is serving plain HTTP (started with --no-tls).
        </p>
      ) : t.post_quantum ? (
        <p className="small">
          Post-quantum protected: {t.version.replace("TLSv1_3", "TLS 1.3")} with
          the hybrid key exchange <code>{t.key_exchange}</code> (X25519 +
          ML-KEM-768). Traffic recorded today can't be decrypted later by a
          quantum computer.
        </p>
      ) : (
        <p className="small">
          Classical only: your browser negotiated{" "}
          <code>{t.key_exchange || "unknown"}</code>. KodoKuru offers
          post-quantum key exchange, but this browser doesn't support it; update
          it (Chrome 131+, Firefox 132+, Safari 26+) for post-quantum
          protection.
        </p>
      )}
      <p className="muted small">
        Secrets in the vault use 256-bit keys (XChaCha20-Poly1305, Argon2id),
        which quantum computers don't meaningfully weaken. The certificate's
        signature is still classical because browsers don't accept post-quantum
        certificates yet.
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
        Logged in as <b>{app.user?.name}</b> ({app.user?.role}). Changing it
        logs out your other browsers.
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
        New password{" "}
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
            () => (setMsg("Password changed."), setCur(""), setNw("")),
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
            Creates a new recovery key; the old one stops working.
          </p>
          <label>
            Password{" "}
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
            New recovery key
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
      <h3>VM check</h3>
      {app.user?.role === "admin" ? (
        <VmCheck />
      ) : (
        <p className="muted small">
          {app.vm_checked
            ? "VMs work on this machine."
            : "An admin hasn't checked VMs on this machine yet."}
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
        Fix missing items with <code>kodokuru doctor --fix</code> in a terminal
        on the KodoKuru machine.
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
        A profile is the working-style part of the system prompt (choose one per
        workspace in its Workspace settings: right-click it in the sidebar).
        Profiles shape how the agent works; they never change what it may do:
        approvals, read-only modes and sandboxes are enforced by KodoKuru
        itself. Engines can add model-specific text with{" "}
        <code>prompt_append</code>, and workspaces their own instructions. See
        the exact result in a workspace's Inference panel.
      </p>
      {list.map((p) => (
        <div key={p.name} className="skill-card">
          <div>
            <b>{p.name}</b> <span className="pill info">{p.source}</span>
          </div>
          <div className="muted small">{p.description}</div>
          <div className="row-actions">
            <button
              className="link small"
              onClick={() => setEdit({ name: p.name, text: p.text })}
            >
              edit
            </button>
            {p.source !== "builtin" && (
              <button
                className="link danger small"
                onClick={() => api.del(`/prompts/${p.name}`).then(load)}
              >
                {p.source === "overridden" ? "reset to built-in" : "delete"}
              </button>
            )}
          </div>
        </div>
      ))}
      <button
        className="btn ghost small"
        onClick={() => setEdit({ name: "", text: "", isNew: true })}
      >
        New profile
      </button>
      {edit && (
        <div className="skill-edit">
          {edit.isNew && (
            <input
              placeholder="name (a-z, 0-9, -)"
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
  onRestore: (body: string) => void;
}) {
  const [versions, setVersions] = useState<{ version: string; text: string }[]>(
    [],
  );
  useEffect(() => {
    api
      .get<{ versions: { version: string; text: string }[] }>(
        `/skills/${encodeURIComponent(name)}/history`,
      )
      .then(
        (r) => setVersions(r.versions),
        () => {},
      );
  }, [name]);
  if (!versions.length) return null;
  const body = (t: string) => t.replace(/^---[\s\S]*?\n---\n?/, "").trim();
  return (
    <details>
      <summary className="small">Earlier versions ({versions.length})</summary>
      {versions.map((v) => (
        <details key={v.version} className="tool-schema">
          <summary className="small">
            {v.version}{" "}
            <button
              className="link small"
              onClick={() => onRestore(body(v.text))}
            >
              load into editor
            </button>
          </summary>
          <pre className="plain small">{v.text}</pre>
        </details>
      ))}
    </details>
  );
}

/** Choose one of the configured chat engines. */
export function EngineSelect({
  label,
  info,
  value,
  onChange,
  emptyLabel,
  hint,
}: {
  label: string;
  info: EnginesInfo | null;
  value: string;
  onChange: (v: string) => void;
  emptyLabel: string;
  /** What the choice does (under the control, and as a tooltip). */
  hint?: string;
}) {
  const chat = engineList(info).filter((e) => (e.kind ?? "chat") === "chat");
  const known = !value || chat.some((e) => e.id === value);
  return (
    <Field label={label} hint={hint}>
      <select value={value} onChange={(e) => onChange(e.target.value)}>
        <option value="">{emptyLabel}</option>
        {chat.map((e) => (
          <option key={e.id} value={e.id}>
            {e.id} ({typeLabel(e)}
            {e.model ? `, ${e.model}` : ""})
          </option>
        ))}
        {!known && <option value={value}>{value} (not configured)</option>}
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
        <b>Admins</b> see and manage everything: every workspace, engines,
        secrets, skills and users. Their password can unlock KodoKuru after a
        restart. <b>Members</b> see only their own workspaces, use only the
        engines an admin shares with them (Settings → Engines), and their
        workspaces run commands only inside their own VMs. A member's password
        can't decrypt anything, so after a restart an admin logs in first.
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
                Can unlock KodoKuru after their next login.
              </div>
            )}
            {resetFor === u.id ? (
              <div className="row-actions">
                <input
                  type="password"
                  className="grow"
                  placeholder="New password (8+ characters)"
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
                      `New password set for ${u.name}; their browsers were logged out.`,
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
                    className="link small"
                    onClick={() => (setResetFor(u.id), setResetPw(""))}
                  >
                    reset password
                  </button>
                )}
                {u.id === me && (
                  <span className="muted small">
                    Change your own password in Security.
                  </span>
                )}
                {u.id !== me && (
                  <button
                    className="link small"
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
                    {u.role === "admin" ? "make member" : "make admin"}
                  </button>
                )}
                {u.id !== me && (
                  <button
                    className="link small danger"
                    onClick={async () =>
                      (await confirmDialog({
                        title: `Remove ${u.name}?`,
                        message:
                          "They can no longer log in. Their workspaces stay, visible to admins, who can give them to someone else.",
                        ok: "Remove",
                        danger: true,
                      })) &&
                      run(api.del(`/users/${u.id}`), `${u.name} removed.`)
                    }
                  >
                    remove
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
              placeholder="e.g. alex"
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
                    ? "Their own workspaces only, with the engines you share."
                    : "Everything, including users, secrets and every workspace."}
                </span>
              </button>
            ))}
          </div>
          <label>
            Password (tell them; they can change it in Settings → Security)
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
