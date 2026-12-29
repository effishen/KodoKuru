import { TerminalButton } from "./Terminal";
import { DisplayIcon, type ScreenTarget } from "./Screen";
import { useEffect, useRef, useState } from "react";
import { api, live } from "../api";
import type {
  ChecklistItem,
  SkillReport,
  KEvent,
  Task,
  TaskStatus,
  WorkspaceDetail,
} from "../types";
import { Check } from "./Icons";
import { Markdown } from "./Markdown";
import { confirmDialog } from "./Dialog";

export function ChecklistView({ items }: { items: ChecklistItem[] }) {
  if (!items.length)
    return (
      <p className="muted small">
        No checklist yet. The agent writes one before it changes anything.
      </p>
    );
  const done = items.filter((i) => i.status === "completed").length;
  return (
    <div>
      <div className="progress">
        <div style={{ width: `${(done / items.length) * 100}%` }} />
      </div>
      <div className="muted small">
        {done} of {items.length} done
      </div>
      <ul className="checklist">
        {items.map((i, n) => (
          <li key={n} className={i.status}>
            <span className="box">
              {i.status === "completed" ? (
                <Check size={12} />
              ) : i.status === "in_progress" ? (
                <span className="dot" />
              ) : null}
            </span>
            <span>{i.content}</span>
          </li>
        ))}
      </ul>
    </div>
  );
}

const COLUMNS: { id: TaskStatus; label: string }[] = [
  { id: "todo", label: "To do" },
  { id: "in_progress", label: "In progress" },
  { id: "review", label: "Review" },
  { id: "blocked", label: "Blocked" },
  { id: "done", label: "Done" },
];

export function Board({ tasks }: { tasks: Task[] }) {
  const [open, setOpen] = useState<string | null>(null);
  if (!tasks.length)
    return (
      <p className="muted small">
        No tasks. The agent records work here when the work continues in more
        than one conversation.
      </p>
    );
  return (
    <div className="board">
      {COLUMNS.map((c) => {
        const ts = tasks.filter((t) => t.status === c.id);
        if (!ts.length) return null;
        return (
          <div key={c.id} className="board-col">
            <div className="board-col-head">
              <span className={`pill ${c.id}`}>{c.label}</span>{" "}
              <span className="muted small">{ts.length}</span>
            </div>
            {ts.map((t) => (
              <div
                key={t.id}
                className="task"
                onClick={() => setOpen(open === t.id ? null : t.id)}
              >
                <div className="task-title">
                  <span className="muted">{t.id}</span> {t.title}
                </div>
                {open === t.id && (
                  <div className="task-detail">
                    {t.description && <Markdown text={t.description} />}
                    {t.acceptance && (
                      <>
                        <div className="tool-label">Acceptance criteria</div>
                        <Markdown text={t.acceptance} />
                      </>
                    )}
                    {t.notes.map((n, i) => (
                      <div key={i} className="task-note">
                        <b>
                          {n.by.kind === "user"
                            ? "You"
                            : n.by.kind === "agent"
                              ? "Agent"
                              : "KodoKuru"}
                          :
                        </b>{" "}
                        {n.text}
                      </div>
                    ))}
                  </div>
                )}
              </div>
            ))}
          </div>
        );
      })}
    </div>
  );
}

/** Where a VM start has got to, read from its log (Lima's own lines and
 *  KodoKuru's), as steps for a progress bar. */
const VM_STEPS = [
  "Preparing",
  "Downloading the image",
  "Creating the VM",
  "Booting",
  "Connecting",
  "Running setup",
  "Finishing",
] as const;

export function vmProgress(lines: string[]): {
  step: number;
  label: string;
  fraction: number;
  creating: boolean;
} {
  let step = 0;
  let within = 0;
  let creating = false;
  let detail = "";
  for (const raw of lines) {
    const m = /msg="((?:[^"\\]|\\.)*)"/.exec(raw);
    const l = (m ? m[1] : raw).toLowerCase();
    const of = /requirement (\d+) of (\d+)/.exec(l);
    const pct = /(\d{1,3}(?:\.\d+)?)\s*%/.exec(l);
    if (l.startsWith("creating vm")) {
      creating = true;
      step = Math.max(step, 2);
    }
    if (/download/.test(l) && /image|\.img|\.qcow2|iso/.test(l)) {
      creating = true;
      step = Math.max(step, 1);
      if (pct) within = Math.min(1, parseFloat(pct[1]) / 100);
    } else if (/downloaded the image|image.*(cached|already)/.test(l)) {
      step = Math.max(step, 2);
    }
    if (
      l.startsWith("starting vm") ||
      /starting qemu|starting the instance|starting vz/.test(l)
    )
      step = Math.max(step, 3);
    if (/essential requirement/.test(l)) {
      step = Math.max(step, 4);
      if (of) {
        within =
          (parseInt(of[1]) - (/satisfied/.test(l) ? 0 : 1)) / parseInt(of[2]);
        detail = `check ${of[1]} of ${of[2]}`;
      }
    }
    if (
      /optional requirement|final requirement|provision|boot scripts/.test(l)
    ) {
      step = Math.max(step, 5);
      if (of)
        within =
          (parseInt(of[1]) - (/satisfied/.test(l) ? 0 : 1)) / parseInt(of[2]);
    }
    if (/^ready|network isolation|local_dirs/.test(l)) step = Math.max(step, 6);
  }
  const stepsCount = VM_STEPS.length;
  const base = step + Math.max(0, Math.min(within, 0.95));
  return {
    step,
    label: VM_STEPS[step] + (detail && step === 4 ? ` (${detail})` : ""),
    fraction: Math.min(0.98, Math.max(0.03, base / stepsCount)),
    creating,
  };
}

const VM_STATE: Record<string, string> = {
  absent: "not created",
  stopped: "stopped",
  starting: "starting",
  running: "running",
  broken: "problem",
  ready: "ready",
  not_applicable: "",
};

export function Envs({
  ws,
  openScreen,
  terminal,
  logs,
  events,
  refresh,
}: {
  ws: WorkspaceDetail;
  openScreen?: (target: ScreenTarget) => void;
  terminal?: "ready" | "paused" | "unavailable";
  logs: Record<string, string[]>;
  events: KEvent[];
  refresh: () => void;
}) {
  const changes = new Map<string, Extract<KEvent, { type: "env_state" }>>();
  for (const ev of events) {
    if (ev.type === "env_state") changes.set(ev.name, ev);
  }
  const [busy, setBusy] = useState<{ name: string; action: string } | null>(
    null,
  );
  const [err, setErr] = useState<string | null>(null);
  const act = async (
    vm: WorkspaceDetail["envs"][number],
    action: "start" | "stop" | "rebuild" | "remove",
  ) => {
    const { recipe, revision, status } = vm;
    const name = recipe.name;
    const changesDisk = action === "rebuild" || action === "remove";
    const local = recipe.local_dirs?.length
      ? ` This includes VM-local folders such as ${recipe.local_dirs.join(", ")}.`
      : "";
    const loss = `This stops the VM and deletes its disk, including installed packages and VM-local data.${local} Shared workspace files and inputs stay.`;
    const ok = await confirmDialog(
      action === "start"
        ? {
            title: `Start VM “${name}”?`,
            message: status.state === "absent"
              ? `KodoKuru downloads the image, creates the VM and runs setup. This can take several minutes.`
              : `It boots with ${recipe.cpus} CPU and ${recipe.memory} of memory.`,
            ok: "Start",
          }
        : action === "stop"
          ? {
              title: `Stop VM “${name}”?`,
              message: "All programs and commands in the VM stop. The VM disk and workspace files stay.",
              ok: "Stop",
              danger: true,
            }
          : {
              title: action === "remove" ? `Remove VM “${name}”?` : `Rebuild VM “${name}”?`,
              message: action === "remove"
                ? `${loss} KodoKuru also deletes the saved recipe and clears this VM as the default. This cannot be undone.`
                : `${loss} KodoKuru creates a fresh VM from the saved recipe and starts it now. Network after setup is ${recipe.network ? "on" : "off"}.`,
              ok: action === "remove" ? "Remove VM" : "Rebuild VM",
              confirmText: action === "remove" ? name : undefined,
              danger: true,
            },
    );
    if (!ok) return;
    setBusy({ name, action });
    setErr(null);
    try {
      await api.post(
        `/workspaces/${ws.manifest.id}/envs/${encodeURIComponent(name)}/${action}`,
        changesDisk ? { confirm: name, revision } : {},
      );
    } catch (e: any) {
      setErr(`${name}: ${e.message}`);
    } finally {
      setBusy(null);
      refresh();
    }
  };
  return (
    <div className="envs">
      {terminal && (
        <div className="muted small">
          {terminal === "unavailable"
            ? "VM displays and terminals need HTTPS and a regular Linux account for KodoKuru."
            : terminal === "paused"
              ? "Resume this agent to open a VM display or terminal."
              : !openScreen ? "End the current display session to open another."
              : "Start a VM to use its terminal, browser or desktop."}{" "}
          <button type="button" className="link small" onClick={() =>
            window.dispatchEvent(new CustomEvent("kk-open-settings", { detail: { tab: "terminal" } }))
          }>Host terminal settings</button>
        </div>
      )}
      {!ws.envs.length && (
        <p className="muted small">
          No VMs yet. The agent proposes the VMs this work needs (usually while
          designing) and creates them once you approve. Until then it only has
          file tools.
        </p>
      )}
      {err && <div className="error">{err}</div>}
      {ws.envs.map((vm) => {
        const { recipe, status, revision } = vm;
        const latest = changes.get(recipe.name);
        const mine = busy?.name === recipe.name ? busy.action : null;
        const state = mine === "start" ? "starting" : status.state;
        const removing = mine === "remove" || (state === "starting" && latest?.state === "removing");
        const starting = state === "starting" && !removing;
        const stopping = mine === "stop";
        const lines = logs[recipe.name] ?? [];
        const prog = vmProgress(lines);
        return (
          <div key={recipe.name} className="env">
            <div className="env-head">
              <b>{recipe.name}</b>{" "}
              <span className="muted small">{recipe.kind}</span>
              <span className={`pill env-${state}`}>
                {removing ? "removing" : stopping
                  ? "stopping"
                  : (VM_STATE[state] ?? state.replace("_", " "))}
              </span>
            </div>
            {recipe.description && (
              <div className="muted small">{recipe.description}</div>
            )}
            {recipe.kind === "lima" && (
              <div className="muted small">
                {recipe.cpus} CPU · {recipe.memory} · {recipe.disk} disk, stored
                in the workspace
                {!!recipe.local_dirs?.length && (
                  <> · on VM disk: {recipe.local_dirs.join(", ")}</>
                )}
              </div>
            )}
            {(starting || stopping) && (
              <div className="vm-progress" role="status">
                <div className="vm-progress-label">
                  <span className="spinner" />
                  {stopping
                    ? "Stopping…"
                    : lines.length
                      ? `${prog.label}…`
                      : "Starting…"}
                  {starting && lines.length > 0 && (
                    <span className="muted">
                      step {prog.step + 1} of {VM_STEPS.length}
                    </span>
                  )}
                </div>
                <div
                  className={`bar ${stopping || !lines.length ? "indeterminate" : ""}`}
                >
                  <span
                    style={{ width: `${Math.round(prog.fraction * 100)}%` }}
                  />
                </div>
                {starting && prog.creating && (
                  <div className="muted small">
                    The first start makes the VM. This can take some minutes.
                  </div>
                )}
              </div>
            )}
            {status.state === "broken" && status.message && (
              <div className="error small">{status.message}</div>
            )}
            {latest?.state === "failed" && latest.detail && (
              <div className="error small" role="alert">{latest.detail}</div>
            )}
            {recipe.kind === "lima" && (
              <div className="env-actions">
                {terminal === "ready" && state === "running" && revision && (
                  <TerminalButton disabled={!!busy} target={{ kind: "vm", workspace: ws.manifest.id,
                    label: ws.manifest.name, name: recipe.name, revision }} />
                )}
                {terminal === "ready" && state === "running" && revision &&
                  (["browser", "desktop"] as const).map(mode => (
                    <button key={mode} className="btn small vm-open" disabled={!!busy || !openScreen}
                      onClick={() => openScreen?.({
                        workspace: ws.manifest.id, name: recipe.name, revision, mode, online: recipe.network,
                      })}>
                      <DisplayIcon browser={mode === "browser"} />
                      {mode === "browser" ? "Browser" : "Desktop"}
                    </button>
                  ))}
                <button
                  className="btn small"
                  disabled={!!busy || removing || starting || state === "running"}
                  onClick={() => act(vm, "start")}
                >
                  Start
                </button>
                <button
                  className="btn small ghost"
                  disabled={!!busy || removing || starting || state === "stopped" || state === "absent"}
                  onClick={() => act(vm, "stop")}
                >
                  Stop
                </button>
                <button
                  className="btn small ghost"
                  disabled={!!busy || !revision || state === "absent"}
                  onClick={() => act(vm, "rebuild")}
                >
                  Rebuild
                </button>
                <button
                  className="btn small ghost"
                  disabled={!!busy || !revision}
                  onClick={() => act(vm, "remove")}
                >
                  Remove
                </button>
              </div>
            )}
            {lines.length > 0 && <EnvLog lines={lines} />}
          </div>
        );
      })}
    </div>
  );
}

/** The raw VM log, collapsed until asked for; follows the end while open. */
function EnvLog({ lines }: { lines: string[] }) {
  const [open, setOpen] = useState(false);
  const ref = useRef<HTMLPreElement>(null);
  useEffect(() => {
    const el = ref.current;
    if (el && open) el.scrollTop = el.scrollHeight;
  }, [lines.length, open]);
  return (
    <details
      className="env-log-box"
      open={open}
      onToggle={(e) => setOpen((e.target as HTMLDetailsElement).open)}
    >
      <summary>
        Log{" "}
        <span className="muted">
          ({lines.length} line{lines.length === 1 ? "" : "s"})
        </span>
      </summary>
      {open && (
        <pre ref={ref} className="env-log">
          {lines.join("\n")}
        </pre>
      )}
    </details>
  );
}

type AvailableSkill = {
  name: string;
  description: string;
  source: SkillReport["source"];
  revision: string;
};

export function SkillsPanel({
  wsId,
  version,
  canPromote = true,
}: {
  wsId: string;
  version: number;
  /** Saving to the shared library is for admins. */
  canPromote?: boolean;
}) {
  const [skills, setSkills] = useState<SkillReport[]>([]);
  const [available, setAvailable] = useState<AvailableSkill[]>([]);
  const [open, setOpen] = useState<string | null>(null);
  const [add, setAdd] = useState("");
  const [err, setErr] = useState<string | null>(null);
  const load = () =>
    api
      .get<{
        skills: SkillReport[];
        available: AvailableSkill[];
      }>(`/workspaces/${wsId}/skills`)
      .then((r) => (setSkills(r.skills), setAvailable(r.available)))
      .catch((e) => setErr(e.message));
  useEffect(() => {
    load();
    return live.subscribe((m) => {
      if (m.live === "skills_changed" || m.live === "connected") load();
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [wsId, version]);
  const selected = available.find((s) => s.name === add);
  const act = async (name: string, action: string) => {
    const entry = skills.find((r) => r.skill.name === name);
    const library =
      entry?.library_revision ??
      available.find((r) => r.name === name)?.revision ??
      "";
    if (action.includes("promote")) {
      const replace = !!library;
      if (
        !(await confirmDialog({
          title: replace
            ? `Replace ${name} in the shared library?`
            : `Share ${name} with everyone?`,
          message:
            "Everyone with an account can use this skill. Check the instructions for private data. Existing workspace copies stay unchanged.",
          ok:
            action === "evaluate-promote"
              ? "Evaluate & promote"
              : replace
                ? "Replace shared skill"
                : "Share skill",
          danger: replace,
        }))
      )
        return;
    }
    if (
      action === "add" &&
      entry &&
      !(await confirmDialog({
        title: `Replace the local copy of ${name}?`,
        message:
          "The library version will replace local instructions and tool permissions. KodoKuru keeps the previous version in this workspace’s history.",
        ok: "Use library version",
      }))
    )
      return;
    setErr(null);
    try {
      await api.post(`/workspaces/${wsId}/skills/${name}/${action}`, {
        local: entry?.revision ?? "",
        library,
      });
      setAdd("");
    } catch (e: any) {
      setErr(e.message);
    }
    await load();
  };
  return (
    <div className="skills-panel">
      <p className="muted small">
        The agent can find shared skills and load them on demand. Local copies
        take priority.
      </p>
      {available.length > 0 && (
        <>
          <div className="inline-form">
            <select
              aria-label="Add a skill from the library"
              value={selected?.name ?? ""}
              onChange={(e) => setAdd(e.target.value)}
            >
              <option value="">Add from library…</option>
              {[true, false].map((shared) => {
                const group = available.filter(
                  (a) => (a.source !== "builtin") === shared,
                );
                return (
                  group.length > 0 && (
                    <optgroup
                      key={String(shared)}
                      label={shared ? "Shared skills" : "Built-in skills"}
                    >
                      {group.map((a) => (
                        <option key={a.name} value={a.name}>
                          {a.name}
                        </option>
                      ))}
                    </optgroup>
                  )
                );
              })}
            </select>
            <button
              className="btn small"
              disabled={!selected}
              onClick={() => selected && act(selected.name, "add")}
            >
              Add
            </button>
          </div>
          {selected && (
            <div className="small muted">{selected.description}</div>
          )}
        </>
      )}
      {err && <div className="error small">{err}</div>}
      {skills.map((r) => (
        <div
          key={r.skill.name}
          className="skill-card"
          onClick={() => setOpen(open === r.skill.name ? null : r.skill.name)}
        >
          <div className="skill-head">
            <b>{r.skill.name}</b>
            <span className="muted small">
              {r.uses ? `used ${r.uses}×` : "not used yet"}
            </span>
          </div>
          <div className="muted small">{r.skill.description}</div>
          {r.flags.filter((f) => f !== "never used" && f !== "no evals")
            .length > 0 && (
            <div className="flags">
              {r.flags
                .filter((f) => f !== "never used" && f !== "no evals")
                .map((f) => (
                  <span
                    key={f}
                    className={`pill ${f === "never used" || f === "no evals" || f === "only in this workspace" ? "info" : "warn"}`}
                  >
                    {f}
                  </span>
                ))}
            </div>
          )}
          {open === r.skill.name && (
            <div className="skill-detail" onClick={(e) => e.stopPropagation()}>
              <div className="muted small">
                ~{r.tokens} tokens
                {r.skill.tools.length
                  ? ` · unlocks ${r.skill.tools.join(", ")}`
                  : ""}{" "}
                · {r.evals} eval{r.evals === 1 ? "" : "s"}
              </div>
              <pre className="skill-body">{r.skill.body}</pre>
              <div className="env-actions">
                {r.flags.includes("differs from library") && (
                  <button
                    className="btn small"
                    onClick={() => act(r.skill.name, "add")}
                  >
                    Use library version
                  </button>
                )}
                {canPromote &&
                  (r.flags.includes("only in this workspace") ||
                    r.flags.includes("differs from library")) && (
                    <>
                      {r.evals > 0 && (
                        <button
                          className="btn small"
                          title="Run the evals of the skill with the library version and with this version. Copy it to the library only if this version is as good or better."
                          onClick={() => act(r.skill.name, "evaluate-promote")}
                        >
                          Evaluate & promote
                        </button>
                      )}
                      <button
                        className="btn small ghost"
                        onClick={() => act(r.skill.name, "promote")}
                      >
                        Save to library
                        {r.evals > 0 ? " without evaluating" : ""}
                      </button>
                    </>
                  )}
                <button
                  className="btn small ghost"
                  onClick={async () =>
                    (await confirmDialog({
                      title: `Remove ${r.skill.name} from this workspace?`,
                      message:
                        "This removes the local copy. If the library has this skill, the agent can load it again.",
                      ok: "Remove",
                      danger: true,
                    })) && act(r.skill.name, "remove")
                  }
                >
                  Remove
                </button>
              </div>
            </div>
          )}
        </div>
      ))}
    </div>
  );
}
