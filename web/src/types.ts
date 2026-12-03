// Mirrors the Rust types serialised by the KodoKuru API.

export type Sender = { kind: "user" } | { kind: "harness" } | { kind: "agent"; id: string };

export type MessageKind = { kind: "chat" } | { kind: "delegation" } | { kind: "harness" };

export type RunState =
  | { state: "idle" }
  | { state: "running" }
  | { state: "waiting_engine"; engine: string; reason: string }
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
  | { type: "message"; to: string; from: Sender; text: string; kind: MessageKind }
  | {
      type: "assistant";
      content: string;
      reasoning?: string | null;
      tool_calls: ToolCall[];
      usage?: { prompt_tokens: number; completion_tokens: number; elapsed_ms: number } | null;
      engine: string;
    }
  | { type: "tool_result"; call_id: string; name: string; output: string; is_error: boolean }
  | { type: "checklist"; items: ChecklistItem[] }
  | { type: "task_upsert"; task: Task }
  | { type: "run_state"; state: RunState }
  | { type: "approval_requested"; approval_id: string; call_id: string; tool: string; summary: string; arguments: string }
  | { type: "approval_resolved"; approval_id: string; approved: boolean; note: string; arguments?: string | null }
  | { type: "compaction"; summary: string; upto_seq: number }
  | { type: "state_set"; key: string; value: unknown }
  | { type: "env_state"; name: string; state: string; detail: string }
  | { type: "notice"; level: string; text: string; link?: string | null };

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
  result: { ok: boolean; at: string; steps: VmCheckStep[]; summary: string } | null;
  log: string[];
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
  env_policy: "auto" | "ask";
  vm_only: boolean;
  verification: Verification;
  reviewer_skill: string;
  allowed_engines: string[];
  max_steps_per_run: number;
  max_parallel_helpers: number;
  default_environment?: string | null;
}

export interface WorkspaceDetail {
  manifest: {
    id: string;
    name: string;
    template: string;
    created_at: string;
    agent_name: string;
    preload: string[];
    settings: WorkspaceSettings;
    workspace_prompt: string;
  };
  root: string;
  agents: AgentView[];
  tasks: Task[];
  skills: { name: string; description: string }[];
  envs: { recipe: EnvRecipe; status: { state: string; message?: string } }[];
  approvals: { approval_id: string; agent_id: string; tool: string; summary: string }[];
  last_seq: number;
}

export interface WorkspaceSummary {
  id: string;
  name: string;
  template: string;
  created_at: string;
  agents: number;
  running: number;
  approvals: number;
}

export interface EngineHealth {
  id: string;
  kind: string;
  status: "online" | "offline" | "unknown" | "locked";
  detail?: string;
  models: string[];
  busy: number;
  capacity: number;
  transport?: "tls" | "local" | "plain";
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
  | { kind: "file_contains" | "file_not_contains"; path: string; pattern: string }
  | { kind: "file_equals"; path: string; content: string }
  | { kind: "reply_contains" | "reply_not_contains"; pattern: string }
  | { kind: "state_matches"; key_pattern: string; value?: unknown }
  | { kind: "judge"; rubric: string; files: string[] };

export interface EvalCase {
  id: string;
  description: string;
  template: string;
  skill?: string | null;
  prompt: string;
  checks: Check[];
  runs: number;
}

export interface RunResult {
  run: number;
  passed: boolean;
  checks: { check: Check; passed: boolean; detail: string }[];
  duration_ms: number;
  prompt_tokens: number;
  completion_tokens: number;
  llm_calls: number;
  tool_calls: number;
  helpers: number;
  skills_loaded: string[];
  error?: string | null;
  workspace: string;
}

export interface EvalReport {
  id: string;
  started_at: string;
  finished_at?: string | null;
  options: { engine: string; verification?: Verification | null; cases: string[]; runs: number; label: string };
  version: string;
  cases: { id: string; runs: RunResult[] }[];
  status: string;
}

export interface AppState {
  version: string;
  setup_required: boolean;
  locked: boolean;
  authenticated: boolean;
  home: string;
  machine: string;
  vm_checked?: boolean | null;
  tls?: TlsInfo | null;
}
