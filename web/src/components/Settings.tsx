import { useEffect, useState } from "react";
import { api, live } from "../api";
import { VmCheck } from "./VmCheck";
import type {
  AppState,
  EngineHealth,
  EvalCase,
  EvalReport,
  PromptProfile,
  Skill,
  SkillReport,
  WorkspaceSettings,
} from "../types";

type Tab =
  | "engines"
  | "secrets"
  | "prompts"
  | "skills"
  | "evals"
  | "workspace"
  | "security"
  | "about";

export function Settings({
  app,
  health,
  wsId,
  onClose,
}: {
  app: AppState;
  health: EngineHealth[];
  wsId: string | null;
  onClose: () => void;
}) {
  const [tab, setTab] = useState<Tab>("engines");
  return (
    <div className="settings">
      <div className="settings-head">
        <h1>Settings</h1>
        <button className="btn ghost" onClick={onClose}>
          Done
        </button>
      </div>
      <div className="tabs">
        {(
          [
            "engines",
            "secrets",
            "prompts",
            "skills",
            "evals",
            "workspace",
            "security",
            "about",
          ] as Tab[]
        ).map((t) => (
          <button
            key={t}
            className={tab === t ? "on" : ""}
            onClick={() => setTab(t)}
            disabled={t === "workspace" && !wsId}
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
        {tab === "workspace" && wsId && <WorkspaceSettingsView wsId={wsId} />}
        {tab === "security" && <Security app={app} />}
        {tab === "about" && <About app={app} />}
      </div>
    </div>
  );
}

function Engines({ health }: { health: EngineHealth[] }) {
  const [raw, setRaw] = useState("");
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);
  const [h, setH] = useState(health);
  useEffect(() => setH(health), [health]);
  useEffect(() => {
    api
      .get<{ raw: string; health: EngineHealth[] }>("/engines")
      .then((r) => (setRaw(r.raw), setH(r.health)));
  }, []);
  const save = async () => {
    try {
      await api.put("/engines", { raw });
      setMsg({ ok: true, text: "Saved." });
      const r = await api.post<{ health: EngineHealth[] }>("/engines/check");
      setH(r.health);
    } catch (e: any) {
      setMsg({ ok: false, text: e.message });
    }
  };
  return (
    <div>
      <p className="muted">
        The engine catalog every workspace picks from. <code>kind</code> is{" "}
        <code>chat</code>, <code>tts</code>, <code>image</code>,{" "}
        <code>stt</code> or <code>embeddings</code>. Keep API keys in Secrets
        and reference them as <code>api_key = "secret:name"</code>. Agents read{" "}
        <code>notes</code> and <code>cost</code> when choosing engines.
      </p>
      <details className="small">
        <summary>Use Claude (your Claude subscription) as an engine</summary>
        <p>
          A chat engine with <code>backend = "claude_code"</code> runs the
          official Claude Code program for the workspace's agent, in a sandbox
          that sees only that workspace. Claude Code runs the agent loop;
          KodoKuru's tools (commands in the workspace's VMs, helpers, ledger,
          checklist, plans) reach it over MCP, with the same approvals and
          permissions. Install Claude Code on this machine, then sign in once on
          it with <code>kodokuru claude login</code> (Anthropic's own sign-in;
          KodoKuru never sees your credentials). Usage counts against your
          plan's limits; when a limit is reached the agent waits for the reset.
          To use an Anthropic API key instead, set{" "}
          <code>api_key = "secret:…"</code>.
        </p>
        <pre className="plain small">{`[[engine]]
id = "claude"
backend = "claude_code"
model = "opus"              # optional: an alias or full model name
reasoning_effort = "high"   # optional: low, medium, high, xhigh, max
notes = "Claude via my subscription: orchestrates complex work"`}</pre>
        <p>
          To have Claude orchestrate and your local models do delegated work,
          set the workspace's <i>helper engine</i> to a local engine.
        </p>
      </details>
      <table className="health">
        <tbody>
          {h.map((e) => (
            <tr key={e.id}>
              <td>
                <span className={`dot-s ${e.status}`} /> <b>{e.id}</b>
              </td>
              <td className="muted">{e.kind}</td>
              <td>{e.status}</td>
              <td className="muted small">
                {e.capacity ? `${e.busy}/${e.capacity} busy` : ""}
              </td>
              <td className="muted small">
                {e.claude ? (
                  <span>
                    Claude Code{" "}
                    {e.claude.version?.replace(" (Claude Code)", "")} ·{" "}
                    {e.claude.signed_in
                      ? e.claude.method === "api_key"
                        ? "API key"
                        : `signed in${e.claude.plan ? ` (${e.claude.plan})` : ""}`
                      : "not signed in"}
                    {e.detail && <div>{e.detail}</div>}
                  </span>
                ) : (
                  e.detail
                )}
              </td>
              <td className="muted small">
                {!e.claude && e.limits && (
                  <span
                    title={[
                      `context from ${e.limits.context_source}`,
                      ...e.limits.notes,
                    ].join("\n")}
                  >
                    ctx {e.limits.context_window.toLocaleString()} · out{" "}
                    {e.limits.max_output_tokens.toLocaleString()} · prompt ≤{" "}
                    {e.limits.prompt_budget.toLocaleString()}
                    {e.limits.notes.length > 0 && " ⚠"}
                  </span>
                )}
              </td>
              <td className="small">
                {e.transport === "plain" && (
                  <span
                    className="pill warn"
                    title="Prompts, code and replies cross the network unencrypted"
                  >
                    unencrypted
                  </span>
                )}
                {e.transport === "tls" && (
                  <span
                    className="pill info"
                    title="TLS; post-quantum key exchange when the server supports it"
                  >
                    TLS
                  </span>
                )}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
      {h.some((e) => e.transport === "plain") && (
        <p className="small warn-text">
          Engines marked <b>unencrypted</b> use plain HTTP over the network, so
          prompts, code and replies can be read on the way. Serve them over
          HTTPS (for example behind a reverse proxy on the Mac) to get TLS,
          which KodoKuru negotiates with post-quantum key exchange when the
          server supports it.
        </p>
      )}
      <textarea
        className="code"
        value={raw}
        onChange={(e) => setRaw(e.target.value)}
        spellCheck={false}
        rows={22}
      />
      <div className="row-actions">
        <button className="btn primary" onClick={save}>
          Save engines.toml
        </button>
        {msg && <span className={msg.ok ? "ok" : "error"}>{msg.text}</span>}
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
              onClick={() =>
                confirm(`Delete secret ${n}?`) &&
                api.del(`/secrets/${n}`).then(load)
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
                onClick={(e) => {
                  e.stopPropagation();
                  if (
                    confirm(
                      r.source === "override"
                        ? "Remove your version and restore the built-in skill?"
                        : "Delete this skill from the library?",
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
        Evals run small end-to-end tasks in throwaway workspaces and check the
        results, several times each because agents aren't deterministic. Use
        them to see whether a change — a different engine, verification mode, or
        an edited skill — actually helps on your hardware. Add your own as TOML
        files in the home folder's <code>evals/</code> or a skill's{" "}
        <code>evals/</code> folder.
      </p>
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

function WorkspaceSettingsView({ wsId }: { wsId: string }) {
  const [s, setS] = useState<WorkspaceSettings | null>(null);
  const [root, setRoot] = useState("");
  const [msg, setMsg] = useState<string | null>(null);
  const [profiles, setProfiles] = useState<PromptProfile[]>([]);
  useEffect(() => {
    api
      .get<any>(`/workspaces/${wsId}`)
      .then((r) => (setS(r.manifest.settings), setRoot(r.root)));
    api
      .get<{ profiles: PromptProfile[] }>("/prompts")
      .then((r) => setProfiles(r.profiles));
  }, [wsId]);
  if (!s) return null;
  const set = (k: keyof WorkspaceSettings, v: any) => setS({ ...s, [k]: v });
  const policy = (
    k: "command_policy" | "paid_engine_policy" | "skill_policy" | "env_policy",
    label: string,
  ) => (
    <label>
      {label}
      <select value={s[k]} onChange={(e) => set(k, e.target.value)}>
        <option value="auto">Automatic</option>
        <option value="ask">Ask me</option>
      </select>
    </label>
  );
  return (
    <div className="form">
      <label>
        Verification before a reply counts as done
        <select
          value={s.verification}
          onChange={(e) => set("verification", e.target.value)}
        >
          <option value="off">Off</option>
          <option value="self_check">
            Self-check (the agent judges its own reply)
          </option>
          <option value="reviewer">
            Independent reviewer (a fresh helper inspects the result)
          </option>
        </select>
      </label>
      <label>
        Reviewer skill{" "}
        <input
          value={s.reviewer_skill}
          onChange={(e) => set("reviewer_skill", e.target.value)}
        />
      </label>
      <label>
        Reviewer engine (empty = same as the agent; a different model catches
        different mistakes)
        <input
          value={s.reviewer_engine ?? ""}
          onChange={(e) => set("reviewer_engine", e.target.value || null)}
        />
      </label>
      <label>
        Helper engine (empty = same as the agent). With Claude as the agent, set
        a local engine here: Claude orchestrates and hands delegated work to
        your local models.
        <input
          value={s.helper_engine ?? ""}
          onChange={(e) => set("helper_engine", e.target.value || null)}
        />
      </label>
      <label>
        Way of working
        <select
          value={s.approval_mode}
          onChange={(e) => set("approval_mode", e.target.value)}
        >
          <option value="autonomous">
            Autonomous: the agent works through requests on its own
          </option>
          <option value="plan_first">
            Plan first: for each request it only investigates until you approve
            its plan (enforced)
          </option>
        </select>
      </label>
      <label>
        Prompt profile (working style; never changes permissions)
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
      </label>
      <label>
        Extra instructions for this workspace
        <textarea
          rows={3}
          value={s.prompt_extra ?? ""}
          onChange={(e) => set("prompt_extra", e.target.value)}
        />
      </label>
      <label className="check">
        <input
          type="checkbox"
          checked={s.vm_only}
          onChange={(e) => set("vm_only", e.target.checked)}
        />{" "}
        Run commands only inside this workspace's VMs
      </label>
      {policy("env_policy", "Creating the VMs the agent proposes")}
      {policy("command_policy", "Shell commands")}
      {policy("skill_policy", "Agent saving new skills")}
      {policy("paid_engine_policy", "Paid engines")}
      <label>
        Default chat engine (empty = global default){" "}
        <input
          value={s.default_engine}
          onChange={(e) => set("default_engine", e.target.value)}
        />
      </label>
      <label>
        Allowed engines (comma separated, empty = all)
        <input
          value={s.allowed_engines.join(", ")}
          onChange={(e) =>
            set(
              "allowed_engines",
              e.target.value
                .split(",")
                .map((x) => x.trim())
                .filter(Boolean),
            )
          }
        />
      </label>
      <label>
        Default environment{" "}
        <input
          value={s.default_environment ?? ""}
          onChange={(e) => set("default_environment", e.target.value || null)}
        />
      </label>
      <label>
        Helpers at once{" "}
        <input
          type="number"
          min={1}
          max={16}
          value={s.max_parallel_helpers}
          onChange={(e) => set("max_parallel_helpers", +e.target.value)}
        />
      </label>
      <label>
        Max tool steps per run{" "}
        <input
          type="number"
          value={s.max_steps_per_run}
          onChange={(e) => set("max_steps_per_run", +e.target.value)}
        />
      </label>
      <details className="budgets">
        <summary>Orchestration budgets and limits</summary>
        <label>
          Continuations after a cut-off reply{" "}
          <input
            type="number"
            min={0}
            value={s.max_continuations}
            onChange={(e) => set("max_continuations", +e.target.value)}
          />
        </label>
        <label>
          Self-checks per run{" "}
          <input
            type="number"
            min={0}
            value={s.max_self_checks}
            onChange={(e) => set("max_self_checks", +e.target.value)}
          />
        </label>
        <label>
          Independent reviews per run{" "}
          <input
            type="number"
            min={0}
            value={s.max_reviews}
            onChange={(e) => set("max_reviews", +e.target.value)}
          />
        </label>
        <label>
          Checklist reminders{" "}
          <input
            type="number"
            min={0}
            value={s.checklist_reminders}
            onChange={(e) => set("checklist_reminders", +e.target.value)}
          />
        </label>
        <label>
          Output budget for self-checks and summaries (empty = the engine's full
          output budget)
          <input
            type="number"
            value={s.control_max_tokens ?? ""}
            onChange={(e) =>
              set("control_max_tokens", e.target.value ? +e.target.value : null)
            }
          />
        </label>
        <label>
          Minutes to wait for an offline engine before pausing (0 = until it is
          back)
          <input
            type="number"
            min={0}
            value={s.engine_wait_minutes}
            onChange={(e) => set("engine_wait_minutes", +e.target.value)}
          />
        </label>
        <label>
          Largest tool result in the context, bytes (longer ones are saved whole
          under /outputs)
          <input
            type="number"
            min={2000}
            value={s.tool_output_limit}
            onChange={(e) => set("tool_output_limit", +e.target.value)}
          />
        </label>
        <label>
          Compact when the prompt reaches this share of the budget
          <input
            type="number"
            step="0.05"
            min={0.3}
            max={1}
            value={s.compaction.trigger}
            onChange={(e) =>
              set("compaction", { ...s.compaction, trigger: +e.target.value })
            }
          />
        </label>
        <label>
          Share of the budget kept verbatim when compacting
          <input
            type="number"
            step="0.05"
            min={0.05}
            max={0.8}
            value={s.compaction.keep_recent}
            onChange={(e) =>
              set("compaction", {
                ...s.compaction,
                keep_recent: +e.target.value,
              })
            }
          />
        </label>
        <label>
          Summary output budget (empty = the engine's full output budget)
          <input
            type="number"
            value={s.compaction.summary_max_tokens ?? ""}
            onChange={(e) =>
              set("compaction", {
                ...s.compaction,
                summary_max_tokens: e.target.value ? +e.target.value : null,
              })
            }
          />
        </label>
      </details>
      <label className="check">
        <input
          type="checkbox"
          checked={s.auto_checkpoints}
          onChange={(e) => set("auto_checkpoints", e.target.checked)}
        />{" "}
        Checkpoint the files before every run (keep {s.keep_checkpoints})
      </label>
      <label className="check">
        <input
          type="checkbox"
          checked={s.capture_requests}
          onChange={(e) => set("capture_requests", e.target.checked)}
        />{" "}
        Save full request bodies for debugging (stays in this workspace's{" "}
        <code>debug/requests</code>; contains prompts and file contents; never
        exported)
      </label>
      <div className="row-actions">
        <button
          className="btn primary"
          onClick={() =>
            api.put(`/workspaces/${wsId}/settings`, s).then(
              () => setMsg("Saved."),
              (e) => setMsg(e.message),
            )
          }
        >
          Save
        </button>
        <button
          className="btn ghost"
          onClick={() =>
            api
              .post<{ path: string }>(`/workspaces/${wsId}/prepare-migration`)
              .then(
                (r) =>
                  setMsg(
                    `VMs stopped and database flushed. Stop KodoKuru, then copy ${r.path}.`,
                  ),
                (e) => setMsg(e.message),
              )
          }
        >
          Prepare for migration
        </button>
        {msg && <span className="muted">{msg}</span>}
      </div>
      <p className="muted small">
        Folder: {root}. Everything about this workspace lives here, VM disks
        included; put material the agent may read but not change in its{" "}
        <code>inputs</code> folder (read-only at <code>/inputs</code> in VMs).
        To move KodoKuru to another machine, stop it (which shuts the VMs down)
        and copy the whole home folder.
      </p>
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
      <h3>Change password</h3>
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
            .post<{ recovery_key: string }>("/recovery-key", { password: pw })
            .then(
              (r) => (setKey(r.recovery_key), setPw("")),
              (e) => setMsg(e.message),
            )
        }
      >
        New recovery key
      </button>
      {key && <div className="recovery-key">{key}</div>}
      <h3>Lock</h3>
      <p className="muted small">
        Forget the key in memory. Agent runs pause and resume after the next
        login.
      </p>
      <button
        className="btn ghost"
        onClick={() => api.post("/lock").then(() => location.reload())}
      >
        Lock now
      </button>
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
      <VmCheck />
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
        workspace in its settings). Profiles shape how the agent works; they
        never change what it may do: approvals, read-only modes and sandboxes
        are enforced by KodoKuru itself. Engines can add model-specific text
        with <code>prompt_append</code>, and workspaces their own instructions.
        See the exact result in a workspace's Inference panel.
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
