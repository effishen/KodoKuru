// Mirrors the Rust types serialised by the KodoKuru API.

export type Sender =
  | { kind: "user" }
  | { kind: "harness" }
  | { kind: "agent"; id: string }
  /** The agent of another workspace: a question, or an answer to ours. */
  | { kind: "workspace"; id: string; name: string; answer?: boolean };

export type MessageKind =
  { kind: "chat" } | { kind: "delegation" } | { kind: "harness" };

export type RunState =
  | { state: "idle" }
  | { state: "running" }
  | {
      state: "waiting_engine";
      engine: string;
      reason: string;
      /** Only waiting for a free slot on a working engine. */
      queued?: boolean;
    }
  | { state: "waiting_approval" }
  | { state: "locked" }
  | { state: "stopped" }
  | { state: "paused"; reason: string }
  | { state: "error"; message: string };

export interface ToolCall {
  id: string;
  name: string;
  arguments: string;
}

export interface ChecklistItem {
  content: string;
  status: "pending" | "in_progress" | "completed";
}

export type TaskStatus = "todo" | "in_progress" | "review" | "done" | "blocked";

export interface Task {
  id: string;
  title: string;
  description: string;
  acceptance: string;
  status: TaskStatus;
  assignee: string | null;
  created_by: Sender;
  notes: { by: Sender; text: string; at: string }[];
  created_at: string;
  updated_at: string;
}

export interface AgentInfo {
  id: string;
  name: string;
  kind: "main" | "helper";
  parent?: string | null;
  task?: string | null;
  skill?: string | null;
  engine?: string | null;
  created_by: Sender;
}

export interface Skill {
  name: string;
  description: string;
  tools: string[];
  body: string;
}

export interface SkillReport {
  revision: string;
  library_revision: string | null;
  skill: Skill;
  source: "builtin" | "library" | "override" | null;
  tokens: number;
  uses: number;
  last_used: string | null;
  workspaces: number;
  evals: number;
  flags: string[];
}

type EventBody =
  | { type: "workspace_created"; name: string; template: string }
  | { type: "agent_created"; agent: AgentInfo }
  | { type: "skill_loaded"; skill: string }
  | { type: "skill_saved"; skill: string; by: Sender }
  | {
      type: "message";
      to: string;
      from: Sender;
      text: string;
      kind: MessageKind;
    }
  | {
      type: "assistant";
      content: string;
      reasoning?: string | null;
      tool_calls: ToolCall[];
      deferred?: boolean;
      usage?: Usage | null;
      engine: string;
      finish_reason?: string | null;
      cut_off?: { reason: string; dropped_calls: string[] } | null;
    }
  | {
      type: "tool_result";
      call_id: string;
      name: string;
      output: string;
      deferred?: boolean;
      is_error: boolean;
    }
  | { type: "checklist"; items: ChecklistItem[] }
  | { type: "task_upsert"; task: Task }
  | { type: "run_state"; state: RunState }
  | {
      type: "approval_requested";
      approval_id: string;
      call_id: string;
      tool: string;
      summary: string;
      arguments: string;
    }
  | {
      type: "approval_resolved";
      approval_id: string;
      approved: boolean;
      note: string;
      arguments?: string | null;
    }
  | { type: "compaction"; summary: string; upto_seq: number }
  | { type: "state_set"; key: string; value: unknown }
  | { type: "env_state"; name: string; state: string; detail: string }
  | { type: "notice"; level: string; text: string; link?: string | null }
  | { type: "context_trim"; elide_upto: number }
  | ({ type: "llm_call" } & LlmCall)
  | {
      type: "verification";
      status: VerificationStatus;
      method: string;
      detail: string;
      link?: string | null;
    }
  | { type: "plan_approved"; plan: string }
  | { type: "ledger_entry"; entry: LedgerItem }
  | {
      type: "checkpoint";
      id: string;
      label: string;
      auto: boolean;
      files: number;
      bytes: number;
    }
  | {
      type: "attachment";
      root: string;
      path: string;
      caption: string;
      is_dir: boolean;
      size: number;
    }
  | {
      type: "time_taken";
      started: string;
      ended: string;
      total_ms: number;
      /** All waiting (in the total). Older summaries: approval only, not in it. */
      waited_ms: number;
      phases: { label: string; ms: number }[];
      /** Waiting by kind; absent in older summaries. */
      waits?: { label: string; ms: number }[];
    }
  | { type: "shutdown" }
  | {
      type: "rewind";
      checkpoint: string;
      to_seq: number;
      conversation: boolean;
      undo: string;
    }
  | {
      type: "external_session";
      engine: string;
      session_id: string;
      upto: number;
    };

export type VerificationStatus =
  | "pass"
  | "fail"
  | "inconclusive"
  | "unavailable"
  | "not_reviewed"
  | "needs_input";

type UsageScope = "request" | "turn" | "session";

export interface LlmCall {
  usage_scope?: UsageScope;
  session_totals?: { input: number; cached?: number | null; output: number };
  cached_input_tokens?: number | null;
  purpose: string;
  engine: string;
  model: string;
  max_tokens?: number | null;
  temperature?: number | null;
  reasoning_effort?: string | null;
  extra_fields: string[];
  messages: number;
  tools: number;
  prompt_chars: number;
  est_prompt_tokens: number;
  context_window: number;
  prompt_tokens?: number | null;
  completion_tokens?: number | null;
  finish_reason?: string | null;
  outcome: string;
  first_token_ms?: number | null;
  elapsed_ms: number;
  error?: string | null;
  request_file?: string | null;
  seq?: number;
  ts?: string;
  agent?: string;
}

export type LedgerKind =
  "requirement" | "constraint" | "decision" | "failure" | "regression_test";

export interface LedgerItem {
  id: string;
  kind: LedgerKind;
  title: string;
  detail: string;
  status: string;
  supersedes?: string | null;
  command?: string | null;
  expect?: string | null;
  refs?: number[];
  by: Sender;
  updated: string;
}

export interface CheckpointInfo {
  id: string;
  label: string;
  created: string;
  seq: number;
  auto: boolean;
  files: number;
  bytes: number;
  skipped: string[];
}

export interface EngineLimits {
  context_window: number;
  context_source: string;
  max_output_tokens: number;
  headroom_tokens: number;
  prompt_budget: number;
  notes: string[];
}

export type KEvent = EventBody & {
  seq: number;
  ts: string;
  agent_id: string | null;
  visibility: "public" | "internal";
};

export interface AgentView {
  agent: AgentInfo;
  run_state: RunState;
  running: boolean;
  checklist: ChecklistItem[];
}

export interface EnvRecipe {
  name: string;
  kind: "none" | "host" | "lima";
  description: string;
  image: string;
  cpus: number;
  memory: string;
  disk: string;
  provision: string;
  local_dirs?: string[];
  network: boolean;
}

/** One VM in a `propose_environments` call. */
export interface ProposedEnv {
  name: string;
  purpose: string;
  image?: string;
  cpus: number;
  memory: string;
  disk: string;
  provision?: string;
  local_dirs?: string[];
  network?: boolean;
}

export interface VmCheckStep {
  name: string;
  ok: boolean;
  detail: string;
  ms: number;
}

export interface VmCheckState {
  running: boolean;
  result: {
    ok: boolean;
    at: string;
    steps: VmCheckStep[];
    summary: string;
  } | null;
  log: string[];
  /** Live steps of a running check, and when it started (unix ms). */
  steps?: {
    name: string;
    state: string;
    detail: string;
    started: number;
    ms: number | null;
  }[];
  started?: number | null;
  cpus: number;
  memory_gib: number;
}

export interface TlsInfo {
  key_exchange: string;
  version: string;
  post_quantum: boolean;
}

export type Verification = "off" | "self_check" | "reviewer";

export interface WorkspaceSettings {
  default_engine: string;
  command_policy: "auto" | "ask";
  paid_engine_policy: "auto" | "ask";
  skill_policy: "auto" | "ask";
  skill_publishing: "disabled" | "ask" | "auto";
  env_policy: "auto" | "ask";
  vm_only: boolean;
  verification: Verification;
  reviewer_skill: string;
  allowed_engines: string[];
  max_steps_per_run: number;
  max_parallel_helpers: number;
  default_environment?: string | null;
  approval_mode: "autonomous" | "plan_first";
  reviewer_engine?: string | null;
  helper_engine?: string | null;
  max_continuations: number;
  max_self_checks: number;
  max_reviews: number;
  checklist_reminders: number;
  require_checklist?: boolean;
  writing_style?: "ste" | "plain";
  control_max_tokens?: number | null;
  engine_wait_minutes: number;
  tool_output_limit: number;
  compaction: {
    trigger: number;
    keep_recent: number;
    summary_max_tokens?: number | null;
  };
  capture_requests: boolean;
  prompt_profile: string;
  prompt_extra?: string;
  auto_checkpoints: boolean;
  keep_checkpoints: number;
  time_summary: "off" | "long" | "always";
  /** Overrides the engines' thinking level (null: each engine's own). */
  thinking?: string | null;
}

export interface WorkspaceDetail {
  /** Set by the server when the owner is a member. */
  confined: boolean;
  manifest: {
    standing?: import("./components/Agents").Standing | null;
    id: string;
    name: string;
    template: string;
    created_at: string;
    agent_name: string;
    preload: string[];
    settings: WorkspaceSettings;
    workspace_prompt: string;
    owner?: string;
  };
  root: string;
  agents: AgentView[];
  tasks: Task[];
  skills: { name: string; description: string }[];
  envs: {
    recipe: EnvRecipe;
    status: { state: string; message?: string };
    revision?: string | null;
  }[];
  approvals: {
    approval_id: string;
    agent_id: string;
    tool: string;
    summary: string;
  }[];
  last_seq: number;
}

/** What a workspace is doing, for the sidebar. */
export interface WorkspaceStatus {
  state:
    "approval" | "working" | "queued" | "waiting" | "paused" | "error" | "idle";
  engine?: string;
  detail?: string;
  agents?: number;
}

export type ReferenceScope = "selected" | "admins" | "all";

export interface WorkspaceSummary {
  standing?: import("./components/Agents").Standing | null;
  agent_engine?: string;
  skill_publishing: WorkspaceSettings["skill_publishing"];
  skill_policy: WorkspaceSettings["skill_policy"];
  id: string;
  name: string;
  template: string;
  created_at: string;
  agents: number;
  running: number;
  approvals: number;
  status?: WorkspaceStatus;
  /** Latest completed reply that this account has not viewed. */
  unread_reply?: number | null;
  /** Owning user's id ("" = admins only). */
  owner: string;
  owner_name: string | null;
  admin_owned?: boolean;
  reference_scope?: ReferenceScope;
  reference_exclusions?: string[];
  /** Workspaces that this workspace reads. */
  references?: WorkspaceRefView[];
  /** Workspaces that read this workspace. */
  read_by?: { id: string; name: string }[];
}

export interface WorkspaceRefView {
  workspace: string;
  name: string;
  role: string;
  /** The other workspace's name (null: deleted, or not visible). */
  title: string | null;
  available: boolean;
}

/** One part of a streamed reply and how long it took. */
export interface SectionSpeed {
  kind: "thinking" | "reply" | "tool_calls";
  ms: number;
  tokens: number;
  estimated?: boolean;
}

export interface Usage {
  scope?: UsageScope;
  cached_input_tokens?: number | null;
  cache_creation_input_tokens?: number | null;
  prompt_tokens_per_second?: number | null;
  generation_tokens_per_second?: number | null;
  prompt_tokens: number;
  completion_tokens: number;
  elapsed_ms: number;
  first_token_ms?: number | null;
  sections?: SectionSpeed[];
}

export interface User {
  id: string;
  name: string;
  role: "admin" | "member";
  created_at: string;
  /** This user's password can unlock KodoKuru after a restart. */
  can_unlock: boolean;
  /** Only in the admin's user list. */
  workspaces?: number;
}

export interface EngineHealth {
  id: string;
  kind: string;
  status: "online" | "offline" | "unknown" | "locked";
  detail?: string;
  models: string[];
  busy: number;
  capacity: number | null;
  transport?: "tls" | "local" | "plain";
  backend_context?: number | null;
  limits?: EngineLimits | null;
  /** Only engines using the shared Codex sign-in have a ChatGPT allowance. */
  allowance?: "chatgpt";
  /** Claude Code and Codex sign-in state, without account details. */
  claude?: {
    version?: string;
    signed_in?: boolean;
    method?: string;
    plan?: string | null;
  } | null;
}

export interface Template {
  id: string;
  name: string;
  description: string;
  agent_name: string;
  skills: string[];
  preload: string[];
  settings: WorkspaceSettings;
}

export type Check =
  | { kind: "file_exists" | "file_absent"; path: string }
  | {
      kind: "file_contains" | "file_not_contains";
      path: string;
      pattern: string;
    }
  | { kind: "file_equals" | "text_equals"; path: string; content: string }
  | { kind: "json_equals"; path: string; value: unknown }
  | { kind: "file_unchanged"; path: string }
  | { kind: "file_set"; paths: string[]; ignore_python_caches?: boolean }
  | { kind: "reply_contains" | "reply_not_contains"; pattern: string }
  | { kind: "state_matches"; key_pattern: string; value?: unknown }
  | {
      kind: "command";
      command: string;
      label?: string;
      stdout?: string;
      exit_code: number;
      pattern?: string | null;
    }
  | { kind: "judge"; rubric: string; files: string[] };

export interface EvalCase {
  id: string;
  description: string;
  template: string;
  skill?: string | null;
  prompt: string;
  checks: Check[];
  runs: number;
  vm?: EnvRecipe | null;
}

export type EvalActions = Record<
  string,
  {
    succeeded: number;
    failed: number;
    checklist_blocked: number;
  }
>;

export interface RunResult {
  run: number;
  passed: boolean;
  checks: {
    check: Check;
    passed: boolean;
    ungraded?: boolean;
    detail: string;
  }[];
  duration_ms: number;
  prompt_tokens?: number | null;
  completion_tokens?: number | null;
  prefill_ms?: number | null;
  llm_calls: number;
  tool_calls: number;
  actions?: EvalActions;
  helpers: number;
  skills_loaded: string[];
  error?: string | null;
  workspace: string;
  skipped?: string | null;
}

export interface EvalReport {
  scoped_usage?: boolean;
  id: string;
  started_at: string;
  finished_at?: string | null;
  options: {
    engine: string;
    judge_engine?: string;
    verification?: Verification | null;
    cases: string[];
    runs: number;
    label: string;
  };
  version: string;
  cases: {
    id: string;
    mode?: "files" | "vm";
    planned_runs?: number;
    engine?: string;
    model?: string;
    judge_engine?: string | null;
    runs: RunResult[];
  }[];
  status: string;
  phase?: string;
  limits?: Record<string, EngineLimits>;
}

export interface PromptProfile {
  name: string;
  description: string;
  text: string;
  builtin_text?: string;
  source: "builtin" | "overridden" | "custom";
}

export interface AppState {
  instance: string;
  version: string;
  setup_required: boolean;
  locked: boolean;
  authenticated: boolean;
  home: string;
  home_label?: string;
  machine: string;
  terminal?: boolean;
  vm_checked?: boolean | null;
  tls?: TlsInfo | null;
  user?: User | null;
}
