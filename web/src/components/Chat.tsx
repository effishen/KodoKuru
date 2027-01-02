import { Help } from "./Field";
import { effortLabel, effortLevels } from "./ModelPicker";
import { Component, createRef, useEffect, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { chatProgress } from "../chatDisplay";
import type { ChatDraft } from "../drafts";
import { api } from "../api";
import type { History, Stream } from "../hooks";
import type {
  AgentInfo,
  KEvent,
  ProposedEnv,
  RunState,
  SectionSpeed,
  ToolCall,
  Usage,
  WorkspaceDetail,
} from "../types";
import {
  Brain,
  Chevron,
  Close,
  Dots,
  Download,
  FileIcon,
  Folder,
  Hourglass,
  Paperclip,
  Plus,
  Pencil,
  Send,
  StopIcon,
  Tool,
  Trash,
  Upload,
  Users,
} from "./Icons";
import { ContextMenu, menuAt, type MenuAt } from "./Menu";
import { rawUrl } from "./Explorer";
import { defaultChat, useEngineCatalog, workspaceEngines, type EngineEntry } from "./Engines";
import {
  dragHasFiles,
  filesFromDrop,
  fmtSize,
  uploadOne,
  type UploadItem,
  type UploadProgress,
} from "../upload";

type Ctx = {
  ws: WorkspaceDetail;
  events: KEvent[];
  streams: Record<string, Stream>;
  showInternal: boolean;
  compact: boolean;
};
import { Markdown } from "./Markdown";

type AssistantEv = Extract<KEvent, { type: "assistant" }>;
type ToolResultEv = Extract<KEvent, { type: "tool_result" }>;

export function stateLabel(s: RunState | undefined): string {
  switch (s?.state) {
    case "running":
      return "Working";
    case "waiting_engine":
      return s.queued
        ? `Queued for ${s.engine}`
        : `Waiting for ${s.engine}: ${s.reason}`;
    case "waiting_approval":
      return "Waiting for your approval";
    case "locked":
      return "Locked — log in to continue";
    case "stopped":
      return "Stopped";
    case "paused":
      return `Paused: ${s.reason}`;
    case "error":
      return `Error: ${s.message}`;
    default:
      return "Idle";
  }
}

function parseArgs(a: string): Record<string, any> {
  try {
    const v = JSON.parse(a);
    return v && typeof v === "object" ? v : {};
  } catch {
    return {};
  }
}

function toolSummary(c: ToolCall): string {
  const a = parseArgs(c.arguments);
  switch (c.name) {
    case "github_read":
    case "github_import":
    case "github_write":
      return [a.repository, a.action, a.path, a.branch, a.number ? "#" + a.number : ""].filter(Boolean).join(" · ");
    case "run_command":
      return a.command ?? "";
    case "read_file":
    case "write_file":
    case "edit_file":
    case "delete_path":
      return a.path ?? "";
    case "list_files":
      return a.path ?? ".";
    case "search_text":
      return `/${a.pattern ?? ""}/ ${a.path ?? ""}`;
    case "move_path":
      return `${a.from} → ${a.to}`;
    case "update_checklist":
      return `${(a.items ?? []).length} items`;
    case "delegate":
      return a.title ?? "";
    case "propose_environments":
      return (a.environments ?? []).map((e: any) => e.name).join(", ");
    case "env_rebuild":
    case "env_remove":
    case "use_skill":
      return a.name ?? "";
    case "save_skill":
    case "rename_shared_skill":
      return `${a.name ?? ""} → ${a.new_name ?? ""}`;
    case "delete_shared_skill":
    case "publish_skill":
      return a.name ?? "";
    case "search_skills":
      return a.query ?? "";
    case "board_update":
      return `${a.task_id} ${a.status ?? ""}`;
    case "state_set":
      return `${a.key} = ${JSON.stringify(a.value)}`.slice(0, 80);
    case "roll_dice":
      return a.dice ?? "";
    // Claude Code's built-in tools.
    case "Read":
    case "Write":
    case "Edit":
    case "MultiEdit":
      return a.file_path ?? "";
    case "NotebookEdit":
      return a.notebook_path ?? "";
    case "Glob":
      return a.pattern ?? "";
    case "Grep":
      return `/${a.pattern ?? ""}/ ${a.path ?? ""}`;
    case "Task":
    case "Agent":
      return a.description ?? "";
    case "Skill":
      return a.skill ?? a.name ?? "";
    case "WebFetch":
      return a.url ?? "";
    case "WebSearch":
      return a.query ?? "";
    default: {
      const first = Object.values(a).find((v) => typeof v === "string") as
        | string
        | undefined;
      return first ? first.slice(0, 80) : "";
    }
  }
}

const TOOL_LABEL: Record<string, string> = {
  Read: "Read",
  Write: "Wrote",
  Edit: "Edited",
  MultiEdit: "Edited",
  Glob: "Listed",
  Grep: "Searched",
  Task: "Subagent",
  Agent: "Subagent",
  Skill: "Loaded skill",
  WebFetch: "Fetched",
  WebSearch: "Searched the web",
  run_command: "Ran",
  github_read: "Read GitHub",
  github_import: "Import from GitHub",
  github_write: "Change on GitHub",
  read_file: "Read",
  write_file: "Wrote",
  edit_file: "Edited",
  list_files: "Listed",
  search_text: "Searched",
  update_checklist: "Updated checklist",
  delegate: "Delegated",
  use_skill: "Loaded skill",
  save_skill: "Saved skill locally",
  publish_skill: "Share skill",
  rename_shared_skill: "Rename shared skill",
  delete_shared_skill: "Delete shared skill",
  search_skills: "Searched shared skills",
  board_update: "Updated board",
  board_create: "Added task",
  board_list: "Checked board",
  list_engines: "Listed engines",
  propose_environments: "Proposed VMs",
  env_define: "Defined environment",
  env_list: "Checked environments",
  env_start: "Started environment",
  env_stop: "Stopped environment",
  env_rebuild: "Rebuild VM",
  env_remove: "Remove VM",
  text_to_speech: "Generated speech",
  generate_image: "Generated image",
  state_get: "Read state",
  state_set: "Set state",
  roll_dice: "Rolled",
};

function ToolField({ wsId, event, call }: {
  wsId: string;
  event: AssistantEv | ToolResultEv;
  call: ToolCall;
}) {
  const [full, setFull] = useState(false);
  const [body, setBody] = useState<string | null>(
    event.deferred ? null : event.type === "assistant" ? call.arguments : event.output,
  );
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    if (body !== null || failed) return;
    const controller = new AbortController();
    const { signal } = controller;
    const path = `/workspaces/${wsId}/events?after=${event.seq - 1}&limit=1`;
    api.get<{ events: KEvent[] }>(path, signal).then(({ events: [source] }) => {
      if (signal.aborted) return;
      if (source?.seq !== event.seq || source.agent_id !== event.agent_id ||
          source.type !== event.type || source.deferred) {
        setFailed(true);
        return;
      }
      const value = source.type === "assistant"
        ? source.tool_calls.find((t) => t.id === call.id && t.name === call.name)?.arguments
        : source.call_id === call.id ? source.output : undefined;
      if (value === undefined) setFailed(true);
      else setBody(value);
    }).catch(() => { if (!signal.aborted) setFailed(true); });
    return () => controller.abort();
  }, [wsId, event, call, body, failed]);

  const label = event.type === "assistant" ? "tool arguments" : "tool result";
  if (failed) return (
    <div role="alert">
      Couldn’t load the {label}.{" "}
      <button type="button" className="link" onClick={() => setFailed(false)}>Try again</button>
    </div>
  );
  if (body === null) return <div role="status">Loading {label}…</div>;
  if (event.type === "assistant") return <ArgsView raw={body} />;
  return (
    <>
      <div className="tool-label">{event.is_error ? "Error" : "Result"}</div>
      <pre className="tool-out">{full || body.length < 6000 ? body : body.slice(0, 6000) + "\n…"}</pre>
      {body.length >= 6000 && !full && (
        <button className="link" onClick={() => setFull(true)}>
          Show all ({body.length.toLocaleString()} characters)
        </button>
      )}
    </>
  );
}

function ToolRow({
  invocation,
  call,
  result,
  pending,
  helper,
  ctx,
}: {
  invocation: AssistantEv;
  call: ToolCall;
  result?: ToolResultEv;
  pending: boolean;
  helper?: AgentInfo;
  ctx: Ctx;
}) {
  const [open, setOpen] = useState(false);
  const status = result
    ? result.is_error
      ? "error"
      : "ok"
    : pending
      ? "pending"
      : "lost";
  return (
    <div className={`tool ${status}`}>
      <button className="tool-head" onClick={() => setOpen(!open)}>
        <Tool size={14} />
        <span className="tool-name">{TOOL_LABEL[call.name] ?? call.name}</span>
        <span className="tool-sum">
          {invocation.deferred && !call.arguments ? "Open for details" : toolSummary(call)}
        </span>
        <span className={`tool-status ${status}`}>
          {status === "pending" ? (
            <span className="spinner" />
          ) : status === "error" ? (
            "failed"
          ) : (
            ""
          )}
        </span>
        <Chevron size={14} open={open} />
      </button>
      {helper && (open || pending) && (
        <div className="helper-box">
          <HelperTranscript helper={helper} ctx={ctx} />
        </div>
      )}
      {open && (
        <div className="tool-body">
          <div className="tool-label">{call.name}</div>
          <ToolField wsId={ctx.ws.manifest.id} event={invocation} call={call} />
          {result && <ToolField key={result.seq} wsId={ctx.ws.manifest.id} event={result} call={call} />}
        </div>
      )}
    </div>
  );
}

/** Arguments with multi-line strings (file contents, scripts) shown as text. */
function ArgsView({ raw }: { raw: string }) {
  const a = parseArgs(raw);
  const keys = Object.keys(a);
  if (!keys.length) return <pre>{raw || "{}"}</pre>;
  return (
    <div className="args">
      {keys.map((k) => {
        const v = a[k];
        const multi =
          typeof v === "string" && (v.includes("\n") || v.length > 120);
        return (
          <div key={k} className={multi ? "arg multi" : "arg"}>
            <span className="arg-k">{k}</span>
            {multi ? (
              <pre>{v}</pre>
            ) : (
              <code>{typeof v === "string" ? v : JSON.stringify(v)}</code>
            )}
          </div>
        );
      })}
    </div>
  );
}

function Thinking({
  text,
  live,
  speed,
  defaultOpen = false,
}: {
  text: string;
  live?: boolean;
  speed?: SectionSpeed;
  defaultOpen?: boolean;
}) {
  const [open, setOpen] = useState(defaultOpen);
  if (!text.trim()) return null;
  return (
    <div className={defaultOpen ? "thinking current" : "thinking"}>
      <button type="button" className="thinking-head" aria-expanded={open} onClick={() => setOpen(!open)}>
        <Brain size={14} />
        <span>{live ? "Thinking…" : "Thought process"}</span>
        {speed && <span className="speed">{sectionText(speed)}</span>}
        <Chevron size={14} open={open} />
      </button>
      {open && <div className="thinking-body">{text}</div>}
    </div>
  );
}

const fmtMs = (ms: number) =>
  ms >= 60000
    ? `${Math.floor(ms / 60000)} min ${Math.round((ms % 60000) / 1000)} s`
    : ms >= 10000
      ? `${Math.round(ms / 1000)} s`
      : `${(ms / 1000).toFixed(1)} s`;

// A stream span tells us when chunks arrived, not the model's decode rate.
function sectionText(s: SectionSpeed) {
  const tok = `${s.estimated ? "~" : ""}${s.tokens.toLocaleString()} tok`;
  return s.ms >= 250 ? `${tok} · ${fmtMs(s.ms)}` : tok;
}

type UsagePart = { label: string; text: string; title?: string };

function usageParts(u: Usage) {
  const parts: UsagePart[] = [];
  const request = u.scope === "request";
  const turn = u.scope === "turn";
  const input = u.prompt_tokens;
  const output = u.completion_tokens;
  const cached = u.cached_input_tokens;
  const written = u.cache_creation_input_tokens;
  if (request || turn) {
    if (input > 0) {
      const counts = [`${input.toLocaleString()} tok`];
      if (cached != null && cached > 0 && cached <= input) {
        counts.push(`${cached.toLocaleString()} cached`, `${(input - cached).toLocaleString()} new`);
      }
      if (written != null && written > 0 && written <= input - (cached ?? 0)) {
        counts.push(`${written.toLocaleString()} written to cache`);
      }
      parts.push({
        label: turn ? "Turn input" : "Input",
        text: counts.join(" · "),
        title: "Input includes cache reads and writes. A turn can include several model calls.",
      });
    }
    if (output > 0) {
      parts.push({ label: turn ? "Turn output" : "Output", text: `${output.toLocaleString()} tok` });
    }
  } else if (u.scope === "session") {
    parts.push({
      label: "Turn tokens",
      text: "unavailable",
      title: "Codex may have included earlier turns. This report is excluded from totals.",
    });
  }
  if (request) {
    for (const s of u.sections ?? []) {
      if (s.kind === "thinking" || (!s.estimated && output > 0)) continue;
      parts.push({ label: s.kind === "reply" ? "Reply" : "Tool calls", text: sectionText(s) });
    }
    for (const [label, rate] of [
      ["Prefill", u.prompt_tokens_per_second],
      ["Generation", u.generation_tokens_per_second],
    ] as const) {
      if (rate != null && Number.isFinite(rate) && rate > 0) {
        parts.push({
          label,
          text: `${rate.toLocaleString(undefined, { maximumFractionDigits: 1 })} tok/s`,
          title: "Based on the server's own timing for this request.",
        });
      }
    }
    const first = u.first_token_ms;
    if (first != null && first > 0 && first <= u.elapsed_ms) {
      parts.push({
        label: "First output",
        text: fmtMs(first),
        title: "Includes time in the queue and on the network.",
      });
    }
  }
  // End-to-end throughput is different from the server's decode speed.
  // Never divide cumulative session totals or estimated text length by time.
  const measured = request && u.generation_tokens_per_second != null &&
    Number.isFinite(u.generation_tokens_per_second) && u.generation_tokens_per_second > 0;
  if ((request || turn) && !measured &&
      Number.isSafeInteger(output) && output > 0 && Number.isFinite(u.elapsed_ms) && u.elapsed_ms > 0) {
    const rate = output * 1000 / u.elapsed_ms;
    parts.push({
      label: turn ? "Turn average" : "Request average",
      text: (rate < 0.1 ? "<0.1" : rate.toLocaleString(undefined, { maximumFractionDigits: 1 })) + " tok/s",
      title: "Output tokens divided by total elapsed time.",
    });
  }
  // Legacy records have no reliable scope. Their wall time is still useful.
  if (u.elapsed_ms > 0) parts.push({ label: "Total", text: fmtMs(u.elapsed_ms) });
  return parts;
}

function SpeedLine({ usage }: { usage?: Usage | null }) {
  if (!usage) return null;
  const parts = usageParts(usage);
  if (!parts.length) return null;
  return (
    <div className="speed-line" title={usage.sections?.some((s) => s.estimated)
      ? "~ means the token count is estimated from the text length."
      : undefined}>
      <div className="speed-values">
        {parts.map(p => (
          <span key={p.label} title={p.title}>
            <b>{p.label}</b> {p.text}
          </span>
        ))}
      </div>
      <Help label="reply statistics">
        Input includes cached tokens. Output can include reasoning.
        An average divides output tokens by total time, including waits and tool use.
        Prefill and Generation use the server’s own timings.
        {usage.scope === "session" && " Codex reported a session total, so there is no reliable rate for this turn."}
        {usage.sections?.some(s => s.estimated) && " A ~ marks an estimated token count."}
      </Help>
    </div>
  );
}

export function ChatReply({ text, usage, earlier, crew, seq }: {
  text: string;
  seq?: number;
  usage?: Usage | null;
  earlier?: Usage[];
  crew?: boolean;
}) {
  return (
    <div className="row assistant" data-reply={seq}>
      <Markdown text={text} allowImages={!crew} />
      <SpeedLine usage={usage} />
      {!!earlier?.length && (
        <details className="small muted">
          <summary>Earlier model calls ({earlier.length})</summary>
          {earlier.map((u, i) => <SpeedLine usage={u} key={i} />)}
        </details>
      )}
    </div>
  );
}

function Collapsible({
  title,
  children,
  className,
}: {
  title: React.ReactNode;
  children: React.ReactNode;
  className?: string;
}) {
  const [open, setOpen] = useState(false);
  return (
    <div className={className}>
      <button className="collapse-head" onClick={() => setOpen(!open)}>
        {title} <Chevron size={13} open={open} />
      </button>
      {open && <div className="collapse-body">{children}</div>}
    </div>
  );
}

function GitHubReview({ request }: { request: Record<string, any> }) {
  const d = request.details ?? {};
  const pull = d.pull_request;
  const destination = pull ? "pull/" + pull.number : d.endpoint === "pulls" ? "pulls" : d.endpoint?.split("/comments")[0];
  const link = "https://github.com/" + request.repository + (destination ? "/" + destination : "");
  return (
    <div className="github-review">
      <div className="small">
        <a href={link} target="_blank" rel="noreferrer">{request.repository}{pull ? " #" + pull.number : ""}</a>
        {request.account && <> · @{request.account}</>}
        {request.visibility === "public" && request.action !== "Import files" && <strong> · Public change</strong>}
      </div>
      {d.request && (
        <>
          {d.request.head && <div>{d.request.head} → {d.request.base} · <code>{d.head_sha}</code></div>}
          {d.endpoint?.endsWith("/comments") && <b>Issue or pull request #{d.endpoint.split("/")[1]}</b>}
          {d.request.title && <p><b>{d.request.title}</b></p>}
          <pre className="skill-body">{d.request.body}</pre>
        </>
      )}
      {pull && (
        <>
          <p><b>{pull.title}</b></p>
          <div>{pull.head} → {pull.base}</div>
          <div>Head commit · <code>{pull.head_sha}</code></div>
          <div>Base commit · <code>{pull.base_sha}</code></div>
          <p>Check the changes and CI results on GitHub before you approve this merge.</p>
        </>
      )}
      {Array.isArray(d.files) && (
        <>
          {d.message && <p><b>{d.message}</b></p>}
          {d.branch && <div>Branch · <code>{d.branch}</code></div>}
          <div>{d.commit ? "Source" : "Parent"} · <code>{d.commit ?? d.parent}</code></div>
          <p>{d.commit ? "Create these files in /workspace. Existing files stay unchanged." : "Publish the full contents of these files. Check for private data first."}</p>
          {d.files.map((file: { path: string; content: string }) => (
            <details key={file.path}>
              <summary><code>{file.path}</code></summary>
              <pre className="skill-body">{file.content || "(empty file)"}</pre>
            </details>
          ))}
        </>
      )}
    </div>
  );
}

function ApprovalCard({
  ev,
  pending,
  helperName,
  wsId,
  resolved,
}: {
  ev: Extract<KEvent, { type: "approval_requested" }>;
  pending: boolean;
  helperName?: string;
  wsId: string;
  resolved?: Extract<KEvent, { type: "approval_resolved" }>;
}) {
  const [note, setNote] = useState("");
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const proposal =
    ev.tool === "propose_environments"
      ? parseProposal(resolved?.arguments || ev.arguments)
      : null;
  const [draft, setDraft] = useState<ProposedEnv[] | null>(
    proposal?.environments ?? null,
  );
  const github = ev.tool === "github_import" || ev.tool === "github_write" ? parseArgs(ev.arguments) : null;
  const vmAction = ev.tool === "env_rebuild" ? "Rebuild VM"
    : ev.tool === "env_remove" ? "Remove VM" : null;
  const vmDirs = vmAction ? parseArgs(ev.arguments).local_dirs : null;
  const isPlan = ev.tool === "submit_plan";
  const isPublish = ev.tool === "publish_skill";
  const isRename = ev.tool === "rename_shared_skill";
  const isDelete = ev.tool === "delete_shared_skill";
  const change = isRename || isDelete ? parseArgs(ev.arguments) : null;
  const preview = isPublish ? parseArgs(ev.arguments).preview : null;
  const planText = isPlan
    ? (parseArgs(resolved?.arguments || ev.arguments).plan ?? "")
    : "";
  const [planDraft, setPlanDraft] = useState<string>(planText);
  const [editPlan, setEditPlan] = useState(false);
  const act = async (approved: boolean) => {
    setBusy(true);
    setErr(null);
    try {
      const body: any = { approved, note };
      if (approved && proposal && draft)
        body.arguments = { ...proposal, environments: draft };
      if (approved && isPlan && planDraft !== planText)
        body.arguments = { plan: planDraft };
      // Keep both actions disabled until the resolution reaches the chat.
      await api.post(`/workspaces/${wsId}/approvals/${ev.approval_id}`, body);
    } catch (e: any) {
      setErr(e.message);
      setBusy(false);
    }
  };
  return (
    <div className={`approval ${pending ? "pending" : ""}`}>
      <div className="approval-title">
        {pending
          ? proposal
            ? "The agent proposes VMs for this workspace"
            : isPlan
              ? "The agent asks you to approve its plan"
              : isPublish
                ? "Review shared skill"
                : "Approval needed"
          : resolved?.approved
            ? "Approved"
            : "Not approved"}
        {helperName && <span> · {helperName}</span>}
      </div>
      {proposal && draft ? (
        <ProposalEditor
          envs={draft}
          onChange={pending ? setDraft : undefined}
        />
      ) : isPlan ? (
        <div className="plan">
          {pending && editPlan ? (
            <textarea
              className="plan-edit"
              rows={Math.min(24, planDraft.split("\n").length + 2)}
              value={planDraft}
              onChange={(e) => setPlanDraft(e.target.value)}
            />
          ) : (
            <Markdown text={planDraft} />
          )}
          {pending && (
            <button
              className="link small"
              onClick={() => setEditPlan(!editPlan)}
            >
              {editPlan ? "Preview" : "Edit the plan"}
            </button>
          )}
        </div>
      ) : (
        <div className="approval-summary">{ev.summary}</div>
      )}
      {vmAction && Array.isArray(vmDirs) && vmDirs.length > 0 && (
        <p className="small">VM-local folders in the saved recipe include {vmDirs.join(", ")}.</p>
      )}
      {github && <GitHubReview request={github} />}
      {change && (
        <>
          <p className="small">
            Existing workspace copies keep their names and instructions.
            Check any references to the old name in templates and other skills.
          </p>
          {Array.isArray(change.copies) && (
            <div className="small">
              <b>Workspaces with a copy ({change.copies.length})</b>
              <ul>{change.copies.map((name: string, i: number) => <li key={i}>{name}</li>)}</ul>
            </div>
          )}
          {typeof change.preview === "string" && (
            <details>
              <summary>Review shared instructions</summary>
              <pre className="skill-body">{change.preview}</pre>
            </details>
          )}
        </>
      )}
      {isPublish && typeof preview === "string" && (
        <>
          <pre className="skill-body">{preview}</pre>
          {pending && (
            <p className="muted small">
              Everyone with an account can use this skill. Check the
              instructions, tool access and private information before sharing.
            </p>
          )}
        </>
      )}
      {pending && isPlan && (
        <p className="muted small">
          Until you approve, the agent can only investigate. KodoKuru itself
          blocks the changes; the agent is not only asked to wait.
        </p>
      )}
      {pending && proposal && (
        <p className="muted small">
          KodoKuru makes and starts the approved VMs in the folder of this
          workspace. Then commands run only in them. The first VM takes a few
          minutes, because it downloads Ubuntu one time.
        </p>
      )}
      {pending && (
        <div className="approval-actions">
          <input
            placeholder="A note to the agent (optional)"
            value={note}
            onChange={(e) => setNote(e.target.value)}
          />
          <button
            className={vmAction || isDelete || github?.details?.pull_request ? "btn danger" : "btn primary"}
            disabled={busy}
            onClick={() => act(true)}
          >
            {proposal
              ? `Create ${draft?.length === 1 ? "VM" : "VMs"}`
              : isPlan
                ? "Approve plan"
                : isPublish
                  ? "Share skill"
                  : isRename ? "Rename shared skill" : isDelete ? "Delete shared skill" : vmAction ?? github?.action ?? "Approve"}
          </button>
          <button
            className="btn ghost"
            disabled={busy}
            onClick={() => act(false)}
          >
            {proposal ? "Reject" : "Deny"}
          </button>
        </div>
      )}
      {err && <div className="error small">{err}</div>}
      {resolved?.note && (
        <div className="muted small">Note: {resolved.note}</div>
      )}
    </div>
  );
}

function parseProposal(
  args: string,
): { environments: ProposedEnv[]; [k: string]: unknown } | null {
  try {
    const v = JSON.parse(args);
    return v && Array.isArray(v.environments) ? v : null;
  } catch {
    return null;
  }
}

/** The VMs of a proposal; editable while the card is pending. */
function ProposalEditor({
  envs,
  onChange,
}: {
  envs: ProposedEnv[];
  onChange?: (e: ProposedEnv[]) => void;
}) {
  const set = (i: number, patch: Partial<ProposedEnv>) =>
    onChange?.(envs.map((e, j) => (j === i ? { ...e, ...patch } : e)));
  const ro = !onChange;
  return (
    <div className="proposal">
      {envs.map((e, i) => (
        <div className="proposal-vm" key={i}>
          <div className="proposal-head">
            <b>{e.name}</b>
            <span className="muted small">{e.image || "Ubuntu LTS"}</span>
            {onChange && envs.length > 1 && (
              <button
                className="btn ghost small"
                onClick={() => onChange(envs.filter((_, j) => j !== i))}
              >
                Remove
              </button>
            )}
          </div>
          <div className="proposal-purpose">{e.purpose}</div>
          <div className="proposal-sizes">
            <label>
              CPUs{" "}
              <input
                type="number"
                min={1}
                disabled={ro}
                value={e.cpus}
                onChange={(x) =>
                  set(i, { cpus: Math.max(1, Number(x.target.value) || 1) })
                }
              />
            </label>
            <label>
              Memory{" "}
              <input
                disabled={ro}
                value={e.memory}
                onChange={(x) => set(i, { memory: x.target.value })}
              />
            </label>
            <label>
              Disk{" "}
              <input
                disabled={ro}
                value={e.disk}
                onChange={(x) => set(i, { disk: x.target.value })}
              />
            </label>
          </div>
          {!!e.local_dirs?.length && (
            <div className="muted small">
              Kept on the VM's own disk for speed:{" "}
              {e.local_dirs
                .map((d) => <code key={d}>{d}</code>)
                .reduce((a: any, b: any) => [a, ", ", b] as any)}
            </div>
          )}
          {e.provision && (
            <details className="proposal-provision">
              <summary className="small">Setup script</summary>
              <textarea
                disabled={ro}
                rows={Math.min(12, e.provision.split("\n").length + 1)}
                value={e.provision}
                onChange={(x) => set(i, { provision: x.target.value })}
              />
            </details>
          )}
        </div>
      ))}
    </div>
  );
}

/** Assign each `delegate` call to the helper it created. */
function helperMap(events: KEvent[], agentId: string): Map<string, AgentInfo> {
  const helpers = events
    .filter(
      (e): e is Extract<KEvent, { type: "agent_created" }> =>
        e.type === "agent_created" &&
        e.agent.parent === agentId &&
        e.agent.task !== "Independent review",
    )
    .map((e) => ({ seq: e.seq, agent: e.agent }));
  const used = new Set<string>();
  const out = new Map<string, AgentInfo>();
  for (const e of events) {
    if (e.type !== "assistant" || e.agent_id !== agentId) continue;
    for (const c of e.tool_calls) {
      if (c.name !== "delegate") continue;
      const title = (parseArgs(c.arguments).title ?? "").trim();
      const h =
        helpers.find(
          (h) =>
            h.seq > e.seq &&
            !used.has(h.agent.id) &&
            (h.agent.task ?? "").startsWith(title.slice(0, 100)),
        ) ?? helpers.find((h) => h.seq > e.seq && !used.has(h.agent.id));
      if (h) {
        used.add(h.agent.id);
        out.set(c.id, h.agent);
      }
    }
  }
  return out;
}

function HelperTranscript({ helper, ctx }: { helper: AgentInfo; ctx: Ctx }) {
  const view = ctx.ws.agents.find((a) => a.agent.id === helper.id);
  return (
    <div className="helper">
      <div className="helper-head">
        <Users size={13} /> {helper.name}
        {helper.skill && <span className="pill">{helper.skill}</span>}
        <span className="muted small"> · {stateLabel(view?.run_state)}</span>
      </div>
      <Timeline
        agentId={helper.id}
        ctx={{ ...ctx, showInternal: true }}
        nested
      />
    </div>
  );
}

export function QuestionBubble({ text, children }: { text: string; children?: React.ReactNode }) {
  return (
    <div className="user-line">
      {children}
      <div className="bubble">{text}</div>
    </div>
  );
}

/** One of your messages to the agent: hover for ⋯ or right-click to edit
 *  or remove it. Both rewind the conversation and the files to just before
 *  it, after a warning; there is no undo. */
function UserMessage({
  wsId,
  seq,
  text,
}: {
  wsId: string;
  seq: number;
  text: string;
}) {
  const [menu, setMenu] = useState<MenuAt | null>(null);
  const [mode, setMode] = useState<"edit" | "remove" | null>(null);
  const open = (e: React.MouseEvent) => {
    e.preventDefault();
    setMenu(menuAt(e));
  };
  return (
    <div className="row user" onContextMenu={open}>
      <QuestionBubble text={text}>
        <button
          className="icon-btn small msg-more"
          title="Edit or remove"
          aria-label="Edit or remove this message"
          onClick={open}
        >
          <Dots />
        </button>
      </QuestionBubble>
      {menu && (
        <ContextMenu
          at={menu}
          onClose={() => setMenu(null)}
          items={[
            { label: "Edit", icon: <Pencil />, onClick: () => setMode("edit") },
            {
              label: "Remove",
              icon: <Trash />,
              danger: true,
              onClick: () => setMode("remove"),
            },
          ]}
        />
      )}
      {mode && (
        <RewindDialog
          wsId={wsId}
          seq={seq}
          text={text}
          mode={mode}
          onClose={() => setMode(null)}
        />
      )}
    </div>
  );
}

function RewindDialog({
  wsId,
  seq,
  text,
  mode,
  onClose,
}: {
  wsId: string;
  seq: number;
  text: string;
  mode: "edit" | "remove";
  onClose: () => void;
}) {
  const [draft, setDraft] = useState(text);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const edit = mode === "edit";
  const go = async () => {
    setBusy(true);
    setErr(null);
    try {
      await api.post(`/workspaces/${wsId}/messages/${seq}/rewind`, {
        action: mode,
        text: draft,
      });
      onClose();
    } catch (e: any) {
      setErr(e.message);
      setBusy(false);
    }
  };
  useEffect(() => {
    const key = (e: KeyboardEvent) => e.key === "Escape" && !busy && onClose();
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, [busy, onClose]);
  return (
    <div className="modal-bg" onClick={() => !busy && onClose()}>
      <div
        className="modal narrow"
        role="dialog"
        aria-label={edit ? "Edit message" : "Remove message"}
        onClick={(e) => e.stopPropagation()}
      >
        <div className="modal-head">
          <h2>{edit ? "Edit message" : "Remove message"}</h2>
          <button className="icon-btn" onClick={onClose} disabled={busy}>
            <Close />
          </button>
        </div>
        {edit ? (
          <textarea
            className="rewind-text"
            autoFocus
            value={draft}
            rows={Math.min(12, Math.max(3, draft.split("\n").length + 1))}
            onChange={(e) => setDraft(e.target.value)}
          />
        ) : (
          <div className="bubble rewind-quote">{text}</div>
        )}
        <div className="notice warn">
          The workspace goes back to the state before this message. KodoKuru
          removes the conversation from here, and the files go back to their
          earlier state. If the agent works, it stops.{" "}
          <b>You cannot undo this.</b>
        </div>
        {err && <div className="notice err">{err}</div>}
        <div className="row-btns">
          <button className="btn ghost" onClick={onClose} disabled={busy}>
            Cancel
          </button>
          <button
            className="btn danger"
            onClick={go}
            disabled={busy || (edit && (!draft.trim() || draft === text))}
          >
            {busy
              ? "Rewinding…"
              : edit
                ? "Rewind and send"
                : "Rewind and remove"}
          </button>
        </div>
      </div>
    </div>
  );
}

type Activity = {
  start: string;
  end: string;
  body: React.ReactNode[];
  calls: number;
  updates: number;
  failed: number;
};

function ActivityBatch({ batch, compact }: { batch: Activity; compact: boolean }) {
  const [open, setOpen] = useState(false);
  const { calls, updates, failed } = batch;
  const summary = [
    compact && "Processing",
    calls && `${calls} tool call${calls === 1 ? "" : "s"}`,
    updates && `${updates} update${updates === 1 ? "" : "s"}`,
  ].filter(Boolean).join(" · ");
  return (
    <div className="chat-batch">
      <button type="button" className="collapse-head" aria-expanded={open}
        onClick={() => setOpen(!open)}>
        <Chevron size={14} open={open} />
        <span className="batch-description">
          {summary}
          {failed > 0 && <span className="batch-failed"> · {failed} failed</span>}
        </span>
      </button>
      {open && <div className="batch-body">{batch.body}</div>}
    </div>
  );
}

// Only visible replies close earlier activity. Keep each event in display order.
function conversationRows(scope: string, results: Map<string, ToolResultEv>, compact: boolean) {
  const rows: (Activity | { node: React.ReactNode })[] = [];
  let lastReply = -1;
  const show = (node: React.ReactNode) => { rows.push({ node }); };
  const reply = (node: React.ReactNode) => {
    lastReply = rows.length;
    show(node);
  };
  const activity = (seq: number, node: React.ReactNode, calls: ToolCall[] = []) => {
    const last = rows.at(-1);
    const key = `${scope}-${seq}-${calls.length ? "tools" : "update"}`;
    const batch: Activity = last && "body" in last ? last : {
      start: key, end: key,
      body: [], calls: 0, updates: 0, failed: 0,
    };
    if (batch !== last) rows.push(batch);
    else batch.end = key;
    batch.body.push(node);
    batch.calls += calls.length;
    if (!calls.length) batch.updates++;
    for (const call of calls) if (results.get(call.id)?.is_error) batch.failed++;
  };
  const check = (seq: number, node: React.ReactNode) => {
    // A completion check can arrive just after the answer. Keep it with that work.
    const before = rows[lastReply - 1];
    if (compact && lastReply === rows.length - 1 && before && "body" in before) {
      before.body.push(node);
      before.updates++;
    } else activity(seq, node);
  };
  const render = () => rows.map((row, index) => {
    if ("node" in row) return row.node;
    const answered = index < lastReply;
    // Live activity grows at the end. Earlier history adds to the start of
    // a completed group. Use its stable end so a manual reopen survives.
    const key = answered ? row.end + "-past" : row.start + "-current";
    return <ActivityBatch key={key} batch={row} compact={compact} />;
  });
  return { show, reply, activity, check, render };
}

function Timeline({
  agentId,
  ctx,
  nested,
}: {
  agentId: string;
  ctx: Ctx;
  nested?: boolean;
}) {
  const { ws, events, streams, showInternal, compact } = ctx;
  const results = useMemo(() => {
    const m = new Map<string, ToolResultEv>();
    for (const e of events) {
      if (e.type === "tool_result" && e.agent_id === agentId) m.set(e.call_id, e);
    }
    return m;
  }, [events, agentId]);
  const resolutions = useMemo(() => {
    const m = new Map<string, Extract<KEvent, { type: "approval_resolved" }>>();
    for (const e of events)
      if (e.type === "approval_resolved") m.set(e.approval_id, e);
    return m;
  }, [events]);
  const helpers = useMemo(() => helperMap(events, agentId), [events, agentId]);
  const waits = useMemo(() => waitsOf(events, agentId), [events, agentId]);
  const agentsById = useMemo(
    () => new Map(ws.agents.map((a) => [a.agent.id, a])),
    [ws.agents],
  );
  const pendingApprovals = new Set(ws.approvals.map((a) => a.approval_id));
  const me = agentsById.get(agentId);
  const active =
    !!me &&
    (me.running ||
      me.run_state.state === "running" ||
      me.run_state.state === "waiting_engine" ||
      me.run_state.state === "waiting_approval");

  // Parts of the conversation taken back by a rewind (edit or remove a
  // message) are not shown: they are gone for you and for the agent.
  const rewound = useMemo(
    () =>
      events
        .filter(
          (e): e is Extract<KEvent, { type: "rewind" }> =>
            e.type === "rewind" && e.conversation,
        )
        .map((e) => [e.to_seq, e.seq] as const),
    [events],
  );
  const gone = (seq: number) => rewound.some(([a, b]) => seq > a && seq < b);
  const verifiedLinks = useMemo(
    () =>
      new Set(
        events.flatMap((e) =>
          e.type === "verification" && e.link ? [e.link] : [],
        ),
      ),
    [events],
  );
  const progress = useMemo(() => compact ? chatProgress(
    events.filter(e => e.agent_id === agentId && !gone(e.seq) &&
      (showInternal || e.visibility === "public" || e.type === "message")),
    active,
  ) : null, [compact, events, agentId, showInternal, active]);
  const { show, reply, activity, check, render } = conversationRows(
    `${ws.manifest.id}-${agentId}`,
    results,
    compact,
  );
  const push = (seq: number, node: React.ReactNode) => {
    if (!gone(seq)) activity(seq, node);
  };
  // The tool records each choice before the final reply. Keep the event log
  // intact and render one group per request, outside the tool batches.
  const downloads = new Map<string, Extract<KEvent, { type: "attachment" }>>();
  const showDownloads = () => {
    if (!downloads.size) return;
    const files = Array.from(downloads.values());
    show(
      <section className="chat-downloads" aria-label="Downloads" key={`downloads-${files[0].seq}`}>
        <h3>Downloads</h3>
        {files.map(file => <AttachmentCard key={file.seq} wsId={ws.manifest.id} e={file} />)}
      </section>,
    );
    downloads.clear();
  };
  for (const e of events) {
    if (e.type === "rewind") continue;
    // Workspace-wide events shown in the main conversation.
    if (
      !nested &&
      e.agent_id == null &&
      ((e.type === "checkpoint" &&
        !e.auto &&
        !e.label.startsWith("Before rewinding")) ||
        (e.type === "ledger_entry" && showInternal))
    ) {
      if (e.type === "checkpoint") {
        push(
          e.seq,
          <div key={e.seq} className="notice info">
            Checkpoint: {e.label} ({e.files} file{e.files === 1 ? "" : "s"})
          </div>,
        );
      } else if (e.type === "ledger_entry") {
        push(
          e.seq,
          <div key={e.seq} className="notice info">
            Ledger · [{e.entry.id}] {e.entry.kind.replace("_", " ")}:{" "}
            {e.entry.title} ({e.entry.status})
          </div>,
        );
      }
      continue;
    }
    if (gone(e.seq)) continue;
    // The live decision can arrive before the workspace refresh.
    const pending = e.type === "approval_requested" &&
      pendingApprovals.has(e.approval_id) && !resolutions.has(e.approval_id);
    // A helper's transcript can be folded inside a tool group. Show each
    // pending approval once in the main chat, even when the group is open.
    if (pending) {
      if (nested) continue;
    } else {
      if (e.agent_id !== agentId) continue;
      if (!showInternal && e.visibility === "internal" && e.type !== "message")
        continue;
    }
    switch (e.type) {
      case "message": {
        if (e.from.kind === "user" || (e.from.kind === "workspace" && !e.from.answer)) {
          showDownloads();
        }
        if (e.from.kind === "user") {
          show(
            nested ? (
              <div key={e.seq} className="row user">
                <div className="bubble">{e.text}</div>
              </div>
            ) : (
              <UserMessage
                key={e.seq}
                wsId={ws.manifest.id}
                seq={e.seq}
                text={e.text}
              />
            ),
          );
        } else if (e.from.kind === "workspace") {
          const f = e.from;
          show(
            <div
              key={e.seq}
              className={`ws-msg ${f.answer ? "answer" : "question"}`}
            >
              <div className="ws-msg-head">
                {f.answer
                  ? "Answer from the workspace "
                  : "Question from the workspace "}
                <b>{f.name}</b>
              </div>
              <Markdown text={e.text} />
              {!f.answer && (
                <div className="muted small">
                  Its agent reads this workspace. The final reply of the agent
                  here goes back to it.
                </div>
              )}
            </div>,
          );
        } else if (
          e.from.kind === "harness" &&
          /^(You can now read the workspace|New in the workspace) /.test(e.text)
        ) {
          // What is new in a referenced workspace: always shown, short.
          show(
            <div key={e.seq} className="notice info small ref-notice">
              <Markdown text={e.text} />
            </div>,
          );
        } else if (e.kind.kind === "delegation") {
          activity(e.seq,
            <Collapsible
              key={e.seq}
              className="harness"
              title={<span>Task: {e.text.split("\n")[0].slice(0, 100)}</span>}
            >
              <Markdown text={e.text} />
            </Collapsible>,
          );
        } else if (showInternal) {
          activity(e.seq,
            <Collapsible
              key={e.seq}
              className="harness"
              title={
                <span>KodoKuru · {e.text.split("\n")[0].slice(0, 90)}</span>
              }
            >
              <pre className="plain">{e.text}</pre>
            </Collapsible>,
          );
        }
        break;
      }
      case "assistant": {
        const hasText = !!e.content.trim();
        const hasCalls = e.tool_calls.length > 0;
        const thinking = !!e.reasoning?.trim();
        const current = progress?.live.has(e.seq);
        if (thinking) {
          const thought = (
            <div key={`thinking-${e.seq}`}>
              <Thinking
                text={e.reasoning ?? ""}
                speed={e.usage?.sections?.find((x) => x.kind === "thinking")}
                defaultOpen={current}
              />
              {!hasCalls && !hasText && <SpeedLine usage={e.usage} />}
            </div>
          );
          if (current) show(thought);
          else activity(e.seq, thought);
        }
        if (hasText) {
          const message = <ChatReply key={e.seq} seq={e.seq} text={e.content} usage={!hasCalls ? e.usage : null} />;
          if (current) show(message);
          else if (progress?.updates.has(e.seq)) activity(e.seq, message);
          else reply(message);
        } else if (!thinking && !hasCalls && e.usage) {
          // Some CLIs report usage in a completion event after the reply.
          show(<SpeedLine key={e.seq} usage={e.usage} />);
        }
        if (e.cut_off) {
          show(
            <div key={`cut-${e.seq}`} className="notice warn small">
              Cut off (
              {e.cut_off.reason === "length" ? "output limit" : e.cut_off.reason}
              ). This reply is incomplete.
              {e.cut_off.dropped_calls.length > 0 &&
                ` Unfinished tool calls were skipped. ${e.cut_off.dropped_calls.join(", ")}.`}
            </div>,
          );
        }
        if (hasCalls) {
          activity(e.seq,
            <div key={`calls-${e.seq}`} className="row assistant">
              <div className="tools">
                {e.tool_calls.map((c) => (
                  <ToolRow
                    key={c.id}
                    invocation={e}
                    call={c}
                    result={results.get(c.id)}
                    pending={active && !results.has(c.id)}
                    helper={helpers.get(c.id)}
                    ctx={ctx}
                  />
                ))}
              </div>
              <SpeedLine usage={e.usage} />
            </div>,
            e.tool_calls,
          );
        }
        break;
      }
      case "approval_requested": {
        const resolved = resolutions.get(e.approval_id);
        const helperName = pending && e.agent_id && e.agent_id !== agentId
          ? agentsById.get(e.agent_id)?.agent.name ?? "Helper"
          : undefined;
        const card = (
          <ApprovalCard
            key={e.seq}
            ev={e}
            wsId={ws.manifest.id}
            pending={pending}
            helperName={helperName}
            resolved={resolved}
          />
        );
        if (!resolved) show(card);
        else activity(e.seq, card);
        break;
      }
      case "compaction":
        activity(e.seq,
          <Collapsible
            key={e.seq}
            className="divider-c"
            title={<span>Earlier context was summarised</span>}
          >
            <Markdown text={e.summary} />
          </Collapsible>,
        );
        break;
      case "run_state":
      case "shutdown": {
        const w = waits.get(e.seq);
        if (w?.end) activity(e.seq, <WaitLine key={e.seq} start={e.ts} w={w} />);
        break;
      }
      case "attachment":
        // A retry can refresh the same file and its caption.
        downloads.set(e.path, e);
        break;
      case "time_taken":
        show(<TimeTaken key={e.seq} e={e} />);
        break;
      case "verification": {
        const label: Record<string, string> = {
          pass: "Verified",
          fail: "Not verified: problems remain",
          inconclusive: "Not verified: no clear verdict",
          unavailable: "Not verified: the check could not run",
          not_reviewed: "Not reviewed",
          needs_input: "Waiting for your answer",
        };
        const linked = e.link ? agentsById.get(e.link)?.agent : undefined;
        const title = (
          <span>
            <b>
              {/* Only an independent reviewer's pass counts as verified. */}
              {e.status === "pass" && e.method !== "reviewer"
                ? "Self-assessed: complete (not independently verified)"
                : (label[e.status] ?? e.status)}
            </b>{" "}
            <span className="muted">
              ·{" "}
              {e.method === "reviewer"
                ? "independent reviewer"
                : e.method === "self_check"
                  ? "self-check"
                  : "verification off"}{" "}
              · {e.detail}
            </span>
          </span>
        );
        show(
          linked ? (
            <Collapsible
              key={e.seq}
              className={`verify ${e.status === "pass" && e.method !== "reviewer" ? "self" : e.status}`}
              title={title}
            >
              <HelperTranscript helper={linked} ctx={ctx} />
            </Collapsible>
          ) : (
            <div
              key={e.seq}
              className={`verify ${e.status === "pass" && e.method !== "reviewer" ? "self" : e.status}`}
            >
              {title}
            </div>
          ),
        );
        break;
      }
      case "plan_approved":
        activity(e.seq,
          <Collapsible
            key={e.seq}
            className="divider-c"
            title={
              <span>Plan approved — changes allowed for this request</span>
            }
          >
            <Markdown text={e.plan} />
          </Collapsible>,
        );
        break;
      case "notice": {
        if (e.level === "check" && !showInternal) break;
        // Superseded by the verification chip that links the same review.
        if (e.level === "review" && e.link && verifiedLinks.has(e.link)) break;
        const linked = e.link ? agentsById.get(e.link)?.agent : undefined;
        const notice = (
          linked ? (
            <Collapsible
              key={e.seq}
              className={`notice-link ${e.text.includes("FAIL") ? "fail" : "pass"}`}
              title={<span>{e.text}</span>}
            >
              <HelperTranscript helper={linked} ctx={ctx} />
            </Collapsible>
          ) : (
            <div key={e.seq} className={`notice ${e.level}`}>
              {e.text}
            </div>
          )
        );
        if (!linked && e.level === "check") check(e.seq, notice);
        else if (!linked && (e.level === "info" || e.level === "progress")) {
          if (progress?.live.has(e.seq)) show(notice);
          else activity(e.seq, notice);
        } else show(notice);
        break;
      }
    }
  }
  const s = streams[agentId];
  if (s?.reasoning.trim()) {
    const thought = <Thinking key="live-thinking" text={s.reasoning} live={!s.text.trim()} defaultOpen={compact} />;
    if (compact) show(thought);
    else activity(Infinity, thought);
  }
  if (s?.text.trim()) {
    // The stream can still end in a tool call. Keep an open group until we know.
    const live = compact ? show : reply;
    live(
      <div key="live" className="row assistant live">
        <Markdown text={s.text + " ▍"} />
      </div>,
    );
  }
  // Do not move cards down the screen as text streams in. Stopped or failed
  // runs still expose any files that the agent successfully attached.
  if (!active && !s?.text) showDownloads();
  const items = render();
  if (nested && !items.length)
    return <div className="muted small">Starting…</div>;
  return <>{items}</>;
}

const IMAGE = /\.(png|jpe?g|gif|webp|avif|bmp)$/i;

/** A file or folder the agent attached: preview (images), open, download. */
function AttachmentCard({
  wsId,
  e,
}: {
  wsId: string;
  e: Extract<KEvent, { type: "attachment" }>;
}) {
  const [broken, setBroken] = useState(false);
  const name = e.path.split("/").pop() || e.path;
  const open = () =>
    window.dispatchEvent(
      new CustomEvent("kk-open-file", {
        detail: { path: e.path, dir: e.is_dir },
      }),
    );
  const image = !e.is_dir && IMAGE.test(e.path) && !broken;
  return (
    <div className="attach-card">
      {image && (
        <button className="attach-preview" onClick={open} title="Open">
          <img
            src={rawUrl(wsId, "files", e.path)}
            alt={e.caption || name}
            onError={() => setBroken(true)}
          />
        </button>
      )}
      <div className="attach-row">
        <span className="attach-icon">
          {e.is_dir ? <Folder size={20} /> : <FileIcon size={20} />}
        </span>
        <div className="attach-text">
          <div className="attach-name" title={e.path}>
            {name}
          </div>
          <div className="muted small">
            {e.path !== name && <>{e.path} · </>}
            {e.is_dir ? "folder · " : ""}
            {fmtSize(e.size)}
          </div>
          {e.caption && <div className="attach-caption">{e.caption}</div>}
        </div>
        <div className="attach-actions">
          <button className="btn small ghost" onClick={open}>
            Open
          </button>
          <a
            className="btn small ghost"
            href={rawUrl(wsId, "files", e.path, true)}
            title={e.is_dir ? "Download as .zip" : "Download"}
          >
            <Download size={14} /> {e.is_dir ? ".zip" : "Download"}
          </a>
        </div>
      </div>
    </div>
  );
}

/** Short duration: "45 s", "12 min", "1 h 05 min". */
const durText = (ms: number) => {
  const s = Math.round(ms / 1000);
  if (s < 60) return `${s} s`;
  const m = Math.round(s / 60);
  return m < 60
    ? `${m} min`
    : `${Math.floor(m / 60)} h ${String(m % 60).padStart(2, "0")} min`;
};

/** How long a run took (measured by KodoKuru), under its final reply. */
function TimeTaken({ e }: { e: Extract<KEvent, { type: "time_taken" }> }) {
  const a = new Date(e.started);
  const b = new Date(e.ended);
  const hm = (d: Date) =>
    d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  const tz =
    new Intl.DateTimeFormat([], { timeZoneName: "short" })
      .formatToParts(b)
      .find((p) => p.type === "timeZoneName")?.value ?? "";
  const day =
    a.toDateString() === b.toDateString() ? "" : `${b.toLocaleDateString()} `;
  const when = (
    <span className="muted">
      ({hm(a)}–{day}
      {hm(b)} {tz})
    </span>
  );
  if (!e.waits) {
    // An older summary: approval waits were left out of the total.
    return (
      <div className="time-taken">
        <div>
          <b>Time taken:</b> {durText(Math.max(0, e.total_ms - e.waited_ms))}{" "}
          {when}
        </div>
        {e.phases.length > 1 && (
          <ul>
            {e.phases.map((p, i) => (
              <li key={i}>
                {p.label}: {durText(p.ms)}
              </li>
            ))}
          </ul>
        )}
        {e.waited_ms >= 1000 && (
          <div className="muted">
            Waiting for your approval: {durText(e.waited_ms)} (not counted)
          </div>
        )}
      </div>
    );
  }
  const working = Math.max(0, e.total_ms - e.waited_ms);
  return (
    <div className="time-taken">
      <div>
        <b>Time taken:</b> {durText(e.total_ms)} {when}
      </div>
      <ul>
        <li>
          Working: {durText(working)}
          {e.phases.length > 1 && (
            <ul>
              {e.phases.map((p, i) => (
                <li key={i}>
                  {p.label}: {durText(p.ms)}
                </li>
              ))}
            </ul>
          )}
        </li>
        <li>
          Waiting: {durText(e.waited_ms)}
          {e.waits.length > 0 && (
            <ul>
              {e.waits.map((p, i) => (
                <li key={i}>
                  {p.label}: {durText(p.ms)}
                </li>
              ))}
            </ul>
          )}
        </li>
      </ul>
    </div>
  );
}

type Wait = { end: string | null; text: string };

/** Finished waits of one agent, keyed by the event where each began: from a
 *  waiting state (or KodoKuru shutting down) to when it ran again. */
function waitsOf(events: KEvent[], agentId: string): Map<number, Wait> {
  const out = new Map<number, Wait>();
  let open: { seq: number; kind: string; text: string } | null = null;
  const close = (ts: string) => {
    if (open) out.set(open.seq, { end: ts, text: open.text });
    open = null;
  };
  for (const e of events) {
    if (e.agent_id !== agentId) continue;
    if (e.type === "shutdown") {
      if (open?.kind !== "restart") {
        close(e.ts);
        open = {
          seq: e.seq,
          kind: "restart",
          text: "while KodoKuru started again (stopped, then locked until a login)",
        };
      }
      continue;
    }
    if (e.type !== "run_state") continue;
    const s = e.state;
    let kind = "";
    let text = "";
    if (s.state === "waiting_engine" && s.queued) {
      kind = `queued:${s.engine}`;
      text = `queued for ${s.engine}: ${s.reason}`;
    } else if (s.state === "waiting_engine") {
      kind = `engine:${s.engine}`;
      text = `for ${s.engine}: ${s.reason}`;
    } else if (s.state === "waiting_approval") {
      kind = "approval";
      text = "for your approval";
    } else if (s.state === "locked") {
      kind = open?.kind === "restart" ? "restart" : "locked";
      text =
        open?.kind === "restart" ? open.text : "for KodoKuru to be unlocked";
    } else if (s.state === "paused" || s.state === "stopped") {
      kind = "stopped";
      text = "while stopped, until you continued it";
    }
    if (kind && open?.kind === kind) continue;
    close(e.ts);
    if (kind) open = { seq: e.seq, kind, text };
  }
  return out;
}

/** A finished wait, where it happened in the conversation. */
function WaitLine({ start, w }: { start: string; w: Wait }) {
  const ms = Date.parse(w.end!) - Date.parse(start);
  if (!(ms >= 1000)) return null;
  return (
    <div className="wait-line">
      <Hourglass size={13} />
      <span>
        Waited <b>{sinceText(Math.round(ms / 1000) * 1000)}</b> {w.text}
      </span>
    </div>
  );
}

const sinceText = (ms: number) => {
  const s = Math.max(0, Math.floor(ms / 1000));
  return s < 60
    ? `${s} s`
    : s < 3600
      ? `${Math.floor(s / 60)} min ${String(s % 60).padStart(2, "0")} s`
      : `${Math.floor(s / 3600)} h ${String(Math.floor(s / 60) % 60).padStart(2, "0")} min`;
};

/** What the main agent is doing right now, said plainly: queued for an
 *  engine slot, waiting for an engine that's offline, reading the prompt,
 *  running a tool, or waiting for helpers. With how long it has been. */
function ActivityLine({
  ws,
  events,
  phase,
}: {
  ws: WorkspaceDetail;
  events: KEvent[];
  phase?: string;
}) {
  const main = ws.agents.find((a) => a.agent.kind === "main")!;
  const st = main.run_state;
  const [, tick] = useState(0);
  useEffect(() => {
    const t = window.setInterval(() => tick((n) => n + 1), 1000);
    return () => window.clearInterval(t);
  }, []);
  const since = useRef<{ key: string; at: number }>({ key: "", at: 0 });

  const helpers = ws.agents.filter(
    (a) => a.agent.kind === "helper" && a.running,
  );
  // The main agent's tool calls that have no result yet.
  const pending = useMemo(() => {
    const done = new Set(
      events.flatMap((e) => (e.type === "tool_result" ? [e.call_id] : [])),
    );
    for (let i = events.length - 1; i >= 0; i--) {
      const e = events[i];
      if (e.agent_id === main.agent.id && e.type === "assistant")
        return e.tool_calls.filter((c) => !done.has(c.id));
    }
    return [];
  }, [events, main.agent.id]);
  // When the current run state began (survives a reload).
  const stateAt = useMemo(() => {
    for (let i = events.length - 1; i >= 0; i--) {
      const e = events[i];
      if (e.agent_id === main.agent.id && e.type === "run_state")
        return Date.parse(e.ts);
    }
    return 0;
  }, [events, main.agent.id]);

  let kind = "working";
  let title: React.ReactNode = "Working…";
  let detail: React.ReactNode = null;
  if (phase === "steering") {
    title = "Applying your follow-up";
    detail = pending.length ? "The active tool will finish before the next request." : "Preparing a new request with your message.";
  } else if (st.state === "waiting_engine" && st.queued) {
    kind = "queued";
    title = (
      <>
        Queued for <b>{st.engine}</b>
      </>
    );
    detail = `The engine is ${st.reason}. This request starts by itself as soon as it's free.`;
  } else if (st.state === "waiting_engine") {
    kind = "waiting";
    title = (
      <>
        Waiting for <b>{st.engine}</b>
      </>
    );
    detail = `${st.reason}. It retries by itself.`;
  } else if (helpers.length) {
    kind = helpers.some(
      (h) => h.run_state.state === "running" || h.run_state.state === "idle",
    )
      ? "working"
      : helpers.some(
            (h) => h.run_state.state === "waiting_engine" && h.run_state.queued,
          )
        ? "queued"
        : "waiting";
    title = `Waiting for ${helpers.length === 1 ? "a helper" : `${helpers.length} helpers`}`;
    detail = (
      <span className="activity-helpers">
        {helpers.map((h) => (
          <span
            key={h.agent.id}
            className={`activity-chip ${h.run_state.state === "waiting_engine" ? (h.run_state.queued ? "queued" : "waiting") : ""}`}
          >
            {h.agent.name}: {stateLabel(h.run_state).toLowerCase()}
          </span>
        ))}
      </span>
    );
  } else if (pending.length) {
    kind = "tool";
    const c = pending[0];
    const sum = toolSummary(c);
    title = (
      <>
        Running <code>{c.name}</code>
        {pending.length > 1 ? ` (+${pending.length - 1} more)` : ""}
      </>
    );
    if (sum) detail = <span className="activity-cmd">{sum}</span>;
  } else if (phase === "waiting") {
    kind = "prefill";
    title = "Reading the prompt";
    detail =
      "The engine processes the conversation before the first word of the reply.";
  }
  const key = `${kind}|${st.state}|${pending[0]?.id ?? ""}|${helpers.length}`;
  if (since.current.key !== key) {
    since.current = {
      key,
      at:
        (kind === "queued" || kind === "waiting") && stateAt
          ? stateAt
          : Date.now(),
    };
  }
  const elapsed = Date.now() - since.current.at;
  return (
    <div className={`activity ${kind}`} role="status">
      {kind === "queued" || kind === "waiting" ? (
        <Hourglass size={15} />
      ) : (
        <span className="spinner" />
      )}
      <div className="activity-text">
        <div className="activity-title">
          {title}
          {elapsed >= 2000 && (
            <span className="activity-time">{sinceText(elapsed)}</span>
          )}
        </div>
        {detail && <div className="activity-detail">{detail}</div>}
      </div>
    </div>
  );
}

function sizeDraft(el: HTMLTextAreaElement) {
  el.style.height = "auto";
  if (el.value) el.style.height = el.scrollHeight + "px";
}

function onPhone() {
  // A narrow desktop window must keep desktop shortcuts.
  const { userAgent, maxTouchPoints } = navigator;
  if (/iPhone|iPod|Windows Phone|Android.*Mobile/i.test(userAgent)) return true;
  if (/iPad/i.test(userAgent)) return false;
  const hints = (navigator as Navigator & { userAgentData?: { mobile: boolean } }).userAgentData;
  if (hints?.mobile) return true;
  // A phone in desktop mode can report a large screen and zero touch points.
  const smallTouchScreen = maxTouchPoints > 0 && Math.min(screen.width, screen.height) <= 600;
  return matchMedia("(pointer: coarse)").matches &&
    (smallTouchScreen || matchMedia("(any-hover: none)").matches);
}

export function ChatComposer({
  input, value, setValue, placeholder, label, onPaste, disabled, readOnly,
  send, sendDisabled, sendLabel = "Send", title = sendLabel, children,
}: {
  input: React.RefObject<HTMLTextAreaElement>;
  value: string;
  setValue: (v: string) => void;
  placeholder: string;
  label?: string;
  onPaste?: React.ClipboardEventHandler<HTMLTextAreaElement>;
  disabled?: boolean;
  readOnly?: boolean;
  send: () => void;
  sendDisabled: boolean;
  title?: string;
  sendLabel?: string;
  children?: React.ReactNode;
}) {
  const [phone] = useState(onPhone);
  const blocked = disabled || readOnly || sendDisabled;
  const shortcut = phone ? "Ctrl+Enter" : "Enter or Ctrl+Enter";
  const handleKey = (e: React.KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.key !== "Enter" || e.defaultPrevented || e.shiftKey || e.altKey || e.metaKey) return;
    // An input method can use Enter to commit the current character.
    if (e.nativeEvent.isComposing || e.keyCode === 229 || (phone && !e.ctrlKey)) return;
    e.preventDefault();
    if (!blocked && !e.repeat) send();
  };
  // Resize on send, paste, dictation and panel changes, including when no
  // input event fires. An empty draft always returns to one line.
  useLayoutEffect(() => {
    const el = input.current;
    if (!el) return;
    let width = el.clientWidth;
    const observer = new ResizeObserver(() => {
      if (el.clientWidth === width) return;
      width = el.clientWidth;
      sizeDraft(el);
    });
    observer.observe(el);
    return () => observer.disconnect();
  }, [input]);
  useLayoutEffect(() => {
    if (input.current) sizeDraft(input.current);
  }, [input, value]);

  return (
    <div className="composer">
      <textarea
        ref={input}
        aria-label={label}
        inputMode="text"
        enterKeyHint="enter"
        onKeyDown={handleKey}
        rows={1}
        value={value}
        placeholder={placeholder}
        readOnly={readOnly}
        disabled={disabled}
        onPaste={onPaste}
        onChange={e => setValue(e.target.value)}
      />
      <div className="composer-actions">
        {children}
        <button type="button" className="send" aria-label={sendLabel}
          title={title === sendLabel ? `${title} (${shortcut}) · Shift+Enter for a new line` : title}
          aria-keyshortcuts={phone ? "Control+Enter" : "Enter Control+Enter"}
          disabled={blocked} onClick={send}>
          <Send size={16} />
        </button>
      </div>
    </div>
  );
}

/** The row under the chat box: attach on the left; on the right, quick
 *  pickers for this workspace's engine, thinking level and way of working.
 *  Each change saves the workspace settings and applies from the next model
 *  call. */
function ComposerBar({
  ws,
  onAttach,
}: {
  ws: WorkspaceDetail;
  onAttach: () => void;
}) {
  const { info, error: catalogError } = useEngineCatalog();
  const [err, setErr] = useState<string | null>(null);
  const [local, setLocal] = useState<
    Partial<WorkspaceDetail["manifest"]["settings"]>
  >({});
  useEffect(() => setLocal({}), [ws.manifest.id, ws.manifest.settings]);
  const settings = { ...ws.manifest.settings, ...local };
  const save = async (patch: Partial<typeof settings>) => {
    setLocal((l) => ({ ...l, ...patch }));
    setErr(null);
    try {
      // A stale chat must never write an older permission list back to the server.
      await api.patch(`/workspaces/${ws.manifest.id}/settings`, patch);
    } catch (e: any) {
      setLocal({});
      setErr(e.message);
    }
  };

  const { chat, current } = workspaceEngines(info, settings, ws.confined);
  const main = ws.agents.find((a) => a.agent.kind === "main");
  const fixed =
    main?.agent.engine ||
    (ws.manifest.standing ? settings.default_engine : undefined);
  const globalDefault = defaultChat(info);
  const engine = fixed ? chat.find((e) => e.id === fixed) : current;
  const empty = catalogError ? "Engines unavailable" : !info ? "Loading engines…" : !chat.length
    ? "No allowed chat engine" : fixed ? "Engine unavailable" : "Choose an engine";
  const health = (id: string) => info?.health.find((h) => h.id === id)?.status;
  const monitoring = ws.manifest.standing?.plan.duty === "monitoring";
  return (
    <div className="composer-bar">
      {!monitoring && (
        <button
          className="bar-btn icon"
          title="Attach files (or drop them anywhere on the chat, or paste)"
          aria-label="Attach files"
          onClick={onAttach}
        >
          <Plus size={17} />
        </button>
      )}
      {(err || catalogError) && <span className="bar-err">{err || catalogError}</span>}
      <ChatMenus chat={chat} engine={engine} empty={empty} fixed={!!fixed}
        health={health} globalDefault={globalDefault} thinkingLevel={settings.thinking}
        plan={monitoring ? undefined : settings.approval_mode === "plan_first"} save={save} />
    </div>
  );
}

type MenuChange = Partial<Pick<WorkspaceDetail["manifest"]["settings"], "default_engine" | "thinking" | "approval_mode">>;

export function ChatMenus({
  chat, engine, empty, fixed, health, globalDefault, thinkingLevel, plan, save, crew, disabled,
}: {
  chat: EngineEntry[];
  engine?: EngineEntry;
  empty: string;
  fixed?: boolean;
  health?: (id: string) => string | undefined;
  globalDefault?: string;
  thinkingLevel?: string | null;
  plan?: boolean;
  save: (change: MenuChange) => void;
  crew?: boolean;
  disabled?: boolean;
}) {
  const [menu, setMenu] = useState<{
    at: MenuAt;
    which: "engine" | "thinking" | "mode";
  } | null>(null);
  const engineId = engine?.id ?? "";
  const chooseEngine = !fixed && (chat.length > 0 || !!crew);
  const levels = engine ? effortLevels(engine) : [];
  const thinking = levels.includes(thinkingLevel ?? "")
    ? thinkingLevel
    : null;
  const own = engine?.reasoning_effort;
  const activeEffort = thinking || own;
  const open =
    (which: "engine" | "thinking" | "mode") => (e: React.MouseEvent) =>
      setMenu({ at: menuAt(e, true), which });

  const items =
    menu?.which === "engine"
      ? [
          ...(crew ? [{
            label: "Briefing only",
            hint: "Get crew status without a chat model. Select a model to send messages.",
            checked: empty === "Briefing only" && !engine,
            onClick: () => save({ default_engine: "", thinking: null }),
          }] : []),
          ...chat.map((e) => ({
            label: e.id,
            hint: [
              crew && e.backend === "codex" ? "ChatGPT via Codex" : "",
              e.model && e.model !== e.id
                ? e.model
                : e.backend === "claude_code" && !e.model
                  ? "Claude"
                  : "",
              health?.(e.id) === "offline" ? "offline" : "",
              e.id === globalDefault ? "KodoKuru's default" : "",
            ]
              .filter(Boolean)
              .join(" · "),
            checked: e.id === engineId,
            onClick: () =>
              save({
                default_engine: e.id,
                thinking:
                  thinking && effortLevels(e).includes(thinking)
                    ? thinking
                    : null,
              }),
          })),
        ]
      : menu?.which === "thinking"
        ? [
            {
              label: `Engine default${own ? ` (${effortLabel(own)})` : ""}`,
              hint: "Use the default set in Settings → Engines",
              checked: !thinking,
              onClick: () => save({ thinking: null }),
            },
            ...levels.map((l) => ({
              label: effortLabel(l),
              checked: thinking === l,
              onClick: () => save({ thinking: l }),
            })),
          ]
        : [
            {
              label: "Auto",
              hint: crew ? "Review projects and act on your instructions, including approvals and assignments." : "The agent does the work of each request on its own",
              checked: !plan,
              onClick: () => save({ approval_mode: "autonomous" }),
            },
            {
              label: "Plan first",
              hint: crew ? "Investigate and discuss a plan. Leave tasks and approvals unchanged." : "It only investigates, then waits until you approve its plan",
              checked: plan,
              onClick: () => save({ approval_mode: "plan_first" }),
            },
          ];

  return (
    <>
      <div className="bar-right">
        <button
          className="bar-btn"
          title={
            crew ? "Chat model for KuruCho"
              : !chat.length ? "Check Workspace settings → Permissions for an allowed chat engine."
              : fixed ? "Change this engine in Agent settings."
              : "Engine for this workspace's agent (from the next message)"
          }
          aria-label={"Chat model · " + (engine?.model || engineId || empty)}
          disabled={disabled || !chooseEngine}
          aria-haspopup="menu"
          onClick={open("engine")}
        >
          {health?.(engineId) === "offline" && (
            <span className="status-dot error" />
          )}
          <span className="bar-label">
            {engine?.model || engineId || empty}
          </span>
          <span className="bar-sub">
            {engine?.model && engine.model !== engineId ? engineId : ""}
          </span>
          {chooseEngine && <Chevron open size={12} />}
        </button>
        <button
          className={`bar-btn ${thinking ? "set" : ""}`}
          title={
            levels.length
              ? "How much the model thinks"
              : "This model has no reasoning effort control"
          }
          aria-label={"Thinking · " + (levels.length ? activeEffort ? effortLabel(activeEffort) : "Engine default" : "Unavailable")}
          disabled={disabled || !levels.length}
          aria-haspopup="menu"
          onClick={open("thinking")}
        >
          <span className="bar-label">
            {activeEffort ? effortLabel(activeEffort) : "Thinking"}
          </span>
          {!!levels.length && <Chevron open size={12} />}
        </button>
        {plan !== undefined && (
          <button
            className={`bar-btn ${plan ? "set" : ""}`}
            title="Way of working"
            aria-label={"Way of working · " + (plan ? "Plan first" : "Auto")}
            disabled={disabled}
            aria-haspopup="menu"
            onClick={open("mode")}
          >
            <span className="bar-label">{plan ? "Plan first" : "Auto"}</span>
            <Chevron open size={12} />
          </button>
        )}
      </div>
      {!disabled && menu && (menu.which !== "engine" || chooseEngine) && (
        <ContextMenu at={menu.at} items={items} onClose={() => setMenu(null)} />
      )}
    </>
  );
}

// Record the item being read immediately before React prepends a page.
// Measuring on arrival also handles scrolling and live replies during the GET.
type Anchor = { node?: Element; top: number; bottom: number };
class HistoryRows extends Component<{
  before: number | null;
  children: React.ReactNode;
}, object, Anchor | null> {
  private rows = createRef<HTMLDivElement>();

  getSnapshotBeforeUpdate(prev: Readonly<{ before: number | null }>) {
    const rows = this.rows.current!;
    const el = rows.parentElement!;
    if (prev.before === null || prev.before === this.props.before) return null;
    const top = el.getBoundingClientRect().top;
    const visible = (child: Element) => child.getBoundingClientRect().bottom > top;
    const row = Array.from(rows.children).find((child) =>
      !child.classList.contains("chat-history-control") && visible(child),
    );
    // Earlier calls can join an open group above the tool in view.
    // Keep the visible item in place when the heading is off screen.
    const body = row?.querySelector(":scope > .batch-body");
    const node = body && body.getBoundingClientRect().top <= top
      ? Array.from(body.children).find(visible) ?? row
      : row;
    return { node, top: node?.getBoundingClientRect().top ?? 0, bottom: el.scrollHeight - el.scrollTop };
  }

  componentDidUpdate(_prev: unknown, _state: unknown, anchor?: Anchor | null) {
    if (!anchor) return;
    const rows = this.rows.current!;
    const el = rows.parentElement!;
    if (anchor.node && rows.contains(anchor.node)) {
      el.scrollTop += anchor.node.getBoundingClientRect().top - anchor.top;
    } else {
      el.scrollTop = el.scrollHeight - anchor.bottom;
    }
  }

  render() {
    return <div ref={this.rows} className="chat-inner">{this.props.children}</div>;
  }
}

function HistoryControl({ history, load }: { history: History; load: () => void }) {
  if (!history.ready && !history.syncError) {
    return (
      <div className="chat-history-control chat-history-loading" role="status">
        <span className="spinner" aria-hidden="true" />
        Loading messages…
      </div>
    );
  }
  if (!history.ready) {
    return (
      <div className="chat-history-control" role="alert">
        Couldn’t load messages.
        <button className="btn small" onClick={history.retry}>Try again</button>
      </div>
    );
  }
  if (history.before === null) return null;
  return (
    <div className="chat-history-control chat-history-earlier">
      {history.olderError && <span role="alert">Couldn’t load earlier messages.</span>}
      <button type="button" className="btn small" disabled={history.loadingOlder} onClick={load}>
        {history.loadingOlder ? "Loading…" : history.olderError ? "Try again" : "Load earlier messages"}
      </button>
    </div>
  );
}

function atLatest(el: HTMLDivElement) {
  return el.scrollHeight - el.scrollTop - el.clientHeight <= 8;
}

type ApprovalPress = { pointerId: number; top: number; button: HTMLButtonElement };

// New rows and resizes must not move the button out from under the pointer.
// Use the normal click so that releasing outside still cancels the action.
function useApprovalPress(
  scroller: React.RefObject<HTMLDivElement>,
  follow: React.MutableRefObject<boolean>,
) {
  const press = useRef<ApprovalPress | null>(null);
  useEffect(() => {
    let frame = 0;
    const release = (event: Event) => {
      const held = press.current;
      if (!held || ("pointerId" in event && event.pointerId !== held.pointerId)) return;
      // Allow the browser to dispatch the click before scrolling again.
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(() => {
        if (press.current !== held) return;
        press.current = null;
        const el = scroller.current;
        // A submitted decision will scroll with its resolution event.
        if (el && !held.button.disabled && follow.current && el.scrollTop === held.top) {
          el.scrollTop = el.scrollHeight;
        }
      });
    };
    window.addEventListener("pointerup", release, true);
    window.addEventListener("pointercancel", release, true);
    window.addEventListener("blur", release);
    return () => {
      cancelAnimationFrame(frame);
      window.removeEventListener("pointerup", release, true);
      window.removeEventListener("pointercancel", release, true);
      window.removeEventListener("blur", release);
    };
  }, [scroller, follow]);

  const onPointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    if (!e.isPrimary || e.button !== 0 || !follow.current) return;
    if (!(e.target instanceof Element)) return;
    const button = e.target.closest(".approval-actions button");
    if (button instanceof HTMLButtonElement && !button.disabled) {
      press.current = { pointerId: e.pointerId, top: e.currentTarget.scrollTop, button };
    }
  };
  return { press, onPointerDown };
}

/** Keep scroll updates local to the button, even in a long conversation. */
export function JumpToLatest({
  scroller,
  follow,
  press,
}: {
  scroller: React.RefObject<HTMLDivElement>;
  follow: React.MutableRefObject<boolean>;
  press?: React.RefObject<ApprovalPress>;
}) {
  const [visible, setVisible] = useState(false);
  useLayoutEffect(() => {
    const el = scroller.current;
    if (!el) return;
    let width = el.clientWidth;
    let height = el.clientHeight;
    const measure = () => {
      if (press?.current && press.current.top === el.scrollTop) return;
      // Reflow can cause a scroll event before ResizeObserver fires. Check
      // both paths before interpreting a layout change as scrolling up.
      if (width !== el.clientWidth || height !== el.clientHeight) {
        width = el.clientWidth;
        height = el.clientHeight;
        if (follow.current) el.scrollTop = el.scrollHeight;
      }
      follow.current = atLatest(el);
      setVisible(!follow.current);
    };
    const resize = new ResizeObserver(measure);
    resize.observe(el);
    if (el.firstElementChild) resize.observe(el.firstElementChild);
    el.addEventListener("scroll", measure);
    return () => {
      resize.disconnect();
      el.removeEventListener("scroll", measure);
    };
  }, [scroller, follow, press]);

  if (!visible) return null;
  return (
    <button
      type="button"
      className="jump-latest"
      aria-label="Jump to latest"
      title="Jump to latest"
      onPointerDown={(e) => e.preventDefault()}
      onClick={() => {
        const el = scroller.current;
        if (!el) return;
        follow.current = true;
        el.scrollTop = el.scrollHeight;
        setVisible(false);
      }}
    >
      <Send size={21} />
    </button>
  );
}

// A workspace can stay mounted behind settings, a dialog or another tab.
// Acknowledge the actual reply only while its text is visible in the chat.
export function watchReply(row: Element, path: string, read: () => void) {
  let timer: number | undefined;
  let disposed = false;
  let pending = false;
  const check = async () => {
    if (disposed || pending || document.hidden || !document.hasFocus()) return;
    const rect = row.getBoundingClientRect();
    const chat = row.closest(".chat-scroll")?.getBoundingClientRect();
    if (!chat) return;
    const top = Math.max(rect.top, chat.top, 0);
    const bottom = Math.min(rect.bottom, chat.bottom, window.innerHeight);
    if (bottom <= top) return;
    const front = document.elementFromPoint(rect.left + rect.width / 2, (top + bottom) / 2);
    if (!row.contains(front)) {
      timer = window.setTimeout(check, 750);
      return;
    }
    pending = true;
    try {
      await api.put(path, {});
      read();
    } catch {
      pending = false;
      if (!disposed) timer = window.setTimeout(check, 5000);
    }
  };
  const schedule = () => {
    window.clearTimeout(timer);
    timer = window.setTimeout(check, 200);
  };
  const observer = new IntersectionObserver(schedule);
  observer.observe(row);
  window.addEventListener("focus", schedule);
  document.addEventListener("visibilitychange", schedule);
  return () => {
    disposed = true;
    window.clearTimeout(timer);
    observer.disconnect();
    window.removeEventListener("focus", schedule);
    document.removeEventListener("visibilitychange", schedule);
  };
}

export function Chat({
  ws,
  draft,
  suspended,
  unreadReply,
  onReplyRead,
  history,
  events,
  streams,
  showInternal,
  compact,
  phases,
}: {
  ws: WorkspaceDetail;
  draft: ChatDraft;
  suspended?: boolean;
  unreadReply?: number | null;
  onReplyRead: (id: string, seq: number) => void;
  history: History;
  events: KEvent[];
  streams: Record<string, Stream>;
  showInternal: boolean;
  compact: boolean;
  phases?: Record<string, string>;
}) {
  const main = ws.agents.find((a) => a.agent.kind === "main");
  const { text, attachments, sending, error: err, memoryOnly } =
    useSyncExternalStore(draft.subscribe, draft.snapshot);
  const composer = useRef<HTMLTextAreaElement>(null);
  const [drag, setDrag] = useState(false);
  const dragDepth = useRef(0);
  const pick = useRef<HTMLInputElement>(null);
  const scroller = useRef<HTMLDivElement>(null);
  const stick = useRef(true);
  const { press, onPointerDown } = useApprovalPress(scroller, stick);
  useEffect(() => {
    if (!history.ready || !unreadReply) return;
    const row = scroller.current?.querySelector(`[data-reply="${unreadReply}"] .md`);
    if (row) {
      const id = ws.manifest.id;
      return watchReply(row, `/workspaces/${id}/replies/${unreadReply}/read`, () => onReplyRead(id, unreadReply));
    }
  }, [history.ready, events.length, ws.manifest.id, unreadReply, onReplyRead]);
  const previousTop = useRef(0);
  const extraPages = useRef(2);
  const ctx: Ctx = { ws, events, streams, showInternal, compact };
  const empty = history.ready && history.before === null && !history.syncError && !events.some(
    (e) =>
      e.agent_id === main?.agent.id &&
      (e.type === "message" || e.type === "assistant"),
  );

  const loadOlder = () => {
    extraPages.current = 0;
    stick.current = false;
    history.loadOlder();
  };
  const recordPosition = (el: HTMLDivElement) => {
    previousTop.current = el.scrollTop;
    el.toggleAttribute("data-away-from-top", el.scrollTop > 24);
  };
  const canLoadOlder = history.before !== null && !history.loadingOlder && !history.olderError;
  // A busy helper can fill an entire page with background events. Look back
  // a little for a readable message, without downloading an unbounded log.
  useEffect(() => {
    const el = scroller.current;
    if (!el || !canLoadOlder || !stick.current || !extraPages.current) return;
    if (el.querySelector(".chat-inner > :is(.row, .ws-msg, .approval)")) {
      extraPages.current = 0;
      return;
    }
    extraPages.current--;
    history.loadOlder();
  }, [history.before, canLoadOlder, history.loadOlder]);

  const onScroll = () => {
    const el = scroller.current;
    if (!el) return;
    const up = el.scrollTop < previousTop.current;
    recordPosition(el);
    // Hiding the button gives the chat more height and can lower scrollTop.
    if (up && el.scrollTop < 180 && canLoadOlder && !atLatest(el)) loadOlder();
  };
  useLayoutEffect(() => {
    const el = scroller.current;
    if (el && stick.current && press.current === null && !empty) {
      el.scrollTop = el.scrollHeight;
      recordPosition(el);
    }
  });

  if (!main) return null;
  const wsId = ws.manifest.id;
  const monitoring = ws.manifest.standing?.plan.duty === "monitoring";
  const uploading = attachments.some(a => a.state === "uploading");
  const failed = attachments.some(a => a.state === "error" || a.state === "exists");
  // Reserve each name in this draft before the upload starts. Two picks of
  // the same file must keep both chips, even if the first upload is pending.
  const attach = async (items: UploadItem[]) => {
    if (monitoring) {
      draft.update({ error: "This agent reads machine reports. Use a project workspace for files." });
      return;
    }
    draft.update({ error: null });
    for (const it of items) {
      const dot = it.path.lastIndexOf(".");
      const split = dot > it.path.lastIndexOf("/") + 1 ? dot : it.path.length;
      for (let n = 1; ; n++) {
        if (!draft.active) return;
        const path = n === 1 ? it.path : `${it.path.slice(0, split)} (${n})${it.path.slice(split)}`;
        if (draft.snapshot().attachments.some(a => a.path === path)) continue;
        const r = await uploadOne(wsId, "inputs", { ...it, path }, false, draft.progress);
        if (r.state !== "exists" || n >= 50) break;
        draft.remove(r);
      }
    }
  };
  const unattach = (a: UploadProgress) => {
    draft.remove(a);
    if (a.state === "done")
      api
        .post(`/workspaces/${wsId}/files/op`, {
          root: "inputs",
          op: "delete",
          path: a.path,
          expect: { size: a.total, mtime: a.mtime },
        })
        .catch(() => draft.update({ error: "I removed the attachment from the draft. Check Files → Attachments for the file." }));
  };
  const send = async () => {
    if (suspended || (!text.trim() && !attachments.length) || uploading || failed || draft.snapshot().sending) return;
    draft.update({ sending: true, error: null });
    const files = attachments
      .map((a) => `- /inputs/${a.path} (${fmtSize(a.total)})`)
      .join("\n");
    const body = attachments.length
      ? `${text.trim()}${text.trim() ? "\n\n" : ""}Attached (read-only, in /inputs):\n${files}`
      : text;
    try {
      await api.post(`/workspaces/${wsId}/messages`, {
        text: body,
        attachments: attachments.map(a => ({ path: a.path, size: a.total, mtime: a.mtime })),
      });
      draft.sent(text, attachments);
      stick.current = true;
    } catch (e: any) {
      draft.update({ error: e.message, sending: false });
    }
  };
  const stop = () => api.post(`/workspaces/${ws.manifest.id}/stop`);
  const running = main.running;
  const st = main.run_state;

  return (
    <div
      className={`chat ${drag ? "drag" : ""}`}
      onDragEnter={(e) => {
        if (!dragHasFiles(e)) return;
        e.preventDefault();
        dragDepth.current++;
        setDrag(true);
      }}
      onDragOver={(e) => {
        if (dragHasFiles(e)) e.preventDefault();
      }}
      onDragLeave={() => {
        dragDepth.current = Math.max(0, dragDepth.current - 1);
        if (!dragDepth.current) setDrag(false);
      }}
      onDrop={async (e) => {
        if (!dragHasFiles(e)) return;
        e.preventDefault();
        dragDepth.current = 0;
        setDrag(false);
        attach(await filesFromDrop(e.dataTransfer));
      }}
    >
      {drag && (
        <div className="chat-drop">
          <Upload size={28} />
          <b>Drop files or folders to attach</b>
          <span className="muted small">
            KodoKuru saves them in the attachments of this workspace (Files →
            Attachments). The agent can read them, but not change them.
          </span>
        </div>
      )}
      <div
        className="chat-scroll" ref={scroller} onScroll={onScroll}
        onPointerDownCapture={onPointerDown}
        onWheel={(e) => {
          // A group at the top can grow without changing the scroll offset.
          if (e.deltaY < 0 && e.currentTarget.scrollTop <= 0 && canLoadOlder) loadOlder();
        }}
      >
        <HistoryRows before={history.before}>
          <HistoryControl history={history} load={loadOlder} />
          {empty && (
            <div className="welcome">
              {ws.manifest.standing ? (
                <>
                  <h2>{ws.manifest.name}</h2>
                  <p className="muted">
                    {monitoring
                      ? "Ask about your machines, review an alert or request a report. This agent can explain the readings and suggest actions."
                      : ws.manifest.standing.plan.instructions}
                  </p>
                </>
              ) : (
                <>
                  <h2>What should {ws.manifest.name} work on?</h2>
                  <p className="muted">
                    {main.agent.name} plans the work and loads the skills that
                    it needs. It uses helpers for independent checks and for
                    work in parallel. You see all that it does.
                  </p>
                </>
              )}
            </div>
          )}
          <Timeline agentId={main.agent.id} ctx={ctx} />
          {running &&
            !streams[main.agent.id] &&
            st?.state !== "waiting_approval" && (
              <ActivityLine
                ws={ws}
                events={events}
                phase={phases?.[main.agent.id]}
              />
            )}
          {/* A pause already posts its own notice in the conversation. */}
          {!running && (st?.state === "error" || st?.state === "locked") && (
            <div
              className={`notice ${st.state === "error" ? "error" : "warn"}`}
            >
              {stateLabel(st)}
            </div>
          )}
        </HistoryRows>
      </div>
      {history.ready && !empty && <JumpToLatest scroller={scroller} follow={stick} press={press} />}
      <div className="composer-wrap">
        {history.ready && history.syncError && (
          <div className="chat-history-control" role="alert">
            Couldn’t get the latest messages.
            <button className="btn small" onClick={history.retry}>Try again</button>
          </div>
        )}
        {err && <div className="error">{err}</div>}
        {memoryOnly && (text || attachments.length > 0) && (
          <div className="small muted">Reloading this tab will clear your draft.</div>
        )}
        {failed && <div className="error">Remove each failed upload before sending. Attach the file again if needed.</div>}
        {attachments.length > 0 && (
          <div className="attachments">
            {attachments.map((a) => (
              <span
                key={a.path}
                className={`attachment ${a.state}`}
                title={a.error ?? `/inputs/${a.path}`}
              >
                <Paperclip size={13} />
                <span className="name">{a.path}</span>
                <span className="muted">
                  {a.state === "uploading"
                    ? `${a.total ? Math.round((a.loaded / a.total) * 100) : 0}%`
                    : a.state === "done"
                      ? fmtSize(a.total)
                      : "failed"}
                </span>
                <button
                  className="icon-btn small"
                  title={a.state === "done" ? "Remove and delete this upload" : "Remove"}
                  aria-label={`Remove ${a.path}`}
                  disabled={a.state === "uploading" || sending}
                  onClick={() => unattach(a)}
                >
                  <Close size={12} />
                </button>
              </span>
            ))}
            <Help label="draft attachments">
              This tab keeps the draft when you switch chats. Uploads continue in the original workspace.
              You can remove a file after the upload ends. Removing it also deletes the unchanged upload from Files → Attachments.
            </Help>
          </div>
        )}
        <input
          ref={pick}
          type="file"
          multiple
          hidden
          onChange={(e) => {
            const fs = Array.from(e.target.files ?? []);
            e.target.value = "";
            attach(fs.map((f) => ({ path: f.name, file: f })));
          }}
        />
        <ChatComposer input={composer} value={text} setValue={draft.setText}
          placeholder={suspended ? "Review Agent settings to resume" :
            monitoring ? "Ask about these machines…" : `Message ${main.agent.name}…`}
          disabled={suspended} sendDisabled={(!text.trim() && !attachments.length) || sending || uploading || failed}
          send={send} title={uploading ? "Waiting for uploads to finish" : undefined}
          onPaste={(e) => {
            const fs = Array.from(e.clipboardData.files);
            if (!fs.length) return;
            e.preventDefault();
            const stamp = new Date()
              .toISOString()
              .slice(0, 19)
              .replace(/[T:]/g, "-");
            attach(
              fs.map((f, i) => ({
                // Pasted screenshots are all called "image.png".
                path:
                  f.name === "image.png"
                    ? `pasted-${stamp}${i ? `-${i}` : ""}.png`
                    : f.name,
                file: f,
              })),
            );
          }}
        >
          {running && (
            <button className="icon-btn" title="Stop" onClick={stop}>
              <StopIcon size={16} />
            </button>
          )}
        </ChatComposer>
        <ComposerBar key={ws.manifest.id} ws={ws} onAttach={() => pick.current?.click()} />
      </div>
    </div>
  );
}
