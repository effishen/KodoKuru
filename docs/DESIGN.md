# KodoKuru design

KodoKuru is a local LLM harness: a server you run on a Linux machine that gives local (or remote) models a structured way to work. One agent per workspace works with tools and on-demand skills inside isolated environments, handing self-contained jobs to fresh-context helpers when that helps, and you can see everything they do in a web UI. This document records the architecture and the decisions behind it.

## Goals

1. **Behave like a strong, careful agent**, even with smaller local models: plan, keep a checklist, do one thing at a time, verify with evidence, report honestly. The harness enforces what it can; the model's capability is still the ceiling.
2. **Never handicap the model or override its configuration silently.** What the user configures for an engine reaches the server unchanged; every limit KodoKuru applies is visible and adjustable; anything it can't honour is refused with a reason rather than worked around quietly.
3. **One agent, not an org chart.** The user talks to one agent per workspace. It loads skills when a task needs them and delegates to short-lived helpers only for independent checks, context-heavy exploration or genuinely parallel work. All of it is visible.
4. **Domain-agnostic.** The same core handles software development, reverse engineering and an LLM-run game. Templates, skills and tools change; the core doesn't.
5. **Isolated, portable workspaces.** One folder per workspace, and copying it moves it.
6. **Robust.** Survive restarts, engine outages, cut-off generations and context limits without losing work or claiming success that wasn't verified.

## Hierarchy

```
Machine (one KodoKuru process per home folder)
 ├── Engines catalog       chat, tts, image, stt, embeddings — global
 ├── Skill library         built-ins (in the binary) + user skills (home/skills)
 ├── Templates             built-ins + user templates
 ├── Evals                 built-ins + user cases (home/evals), results
 └── Workspaces            isolated from each other
      ├── Environments     0..n (none / host / lima), recipe in the workspace
      ├── Skills           copies of the skills this workspace uses
      ├── Agent            the one agent you talk to, plus short-lived helpers
      ├── Task board, world state, checklists
      └── Event log        everything, append-only (SQLite)
```

HarnessyXO's "Workspace → Project/Chat" became "Workspace/Project → Agent": the isolation unit is the workspace, and it has one conversation with one agent.

## Locations

| | Contents | Lifecycle |
|---|---|---|
| **App** | `kodokuru` binary: server, web UI (embedded), built-in skills/templates/evals | Replace any time; never writes to its own folder |
| **Home** | `kodokuru.toml`, `engines.toml`, `vault.json`, `skills/`, `templates/`, `evals/` (+ `evals/results/`), `machines/<id>.toml`, `workspaces/`, `logs/`, `run/` | Portable: copy to migrate |
| **Cache** | Lima install, Ubuntu base images (Lima's download cache), short `LIMA_HOME` links, VM check scratch | Disposable: everything in it is downloaded or recreated |

Per-machine settings (VM CPU limits, port overrides, TLS certificate) live in the home under `machines/<machine-id>`. The machine id is derived from `/etc/machine-id`, so a copied home picks the right settings on each machine and starts from defaults on a new one.

The home and workspaces carry a **schema version**. A newer KodoKuru upgrades older data (backing up the config first); an older KodoKuru refuses newer data instead of damaging it.

## Workspace folder

```
<workspace>/
  workspace.toml   id, name, template, schema version, settings (policies, limits)
  kodokuru.db      event log + projections (SQLite, WAL)
  files/           the project's files — mounted read-write at /workspace in VMs
  inputs/          material the agent may read but not change — read-only at /inputs
  outputs/         full command output and oversized tool results, readable at /outputs (pruned: 300 files / 2 GiB)
  checkpoints/     content-addressed file snapshots for rewind
  debug/requests/  exact request bodies, only while "capture requests" is on
  skills/<name>/   SKILL.md for each skill used here (copied in, so the folder works anywhere)
  envs/<name>/     env.toml recipe + lima/ (Lima's LIMA_HOME: the VM disk, its config and ssh key)
  attachments/
  .lock            held while open; prevents two KodoKuru processes sharing it
```

## Security

- **Vault, modelled on Proton.** A random 256-bit master key encrypts the secrets (XChaCha20-Poly1305). The master key is stored wrapped twice: once under a key derived from the **password** (Argon2id, 64 MiB, 3 passes) and once under a key derived from the **recovery key**. Only ciphertext, salts and wrapped keys are on disk. A wrong password fails authentication. Changing the password re-wraps only the master key.
- **Locked at start.** After a (re)start the engine is locked. The first web login decrypts the master key in memory, and queued agent work resumes. Logging out ends the browser session only; **Lock** forgets the key and pauses runs. Unattended auto-unlock was deliberately left out.
- **First-run setup** needs a one-time code printed in the terminal, so nobody else on the LAN can claim the instance.
- **Sessions:** HttpOnly + SameSite=Strict cookie. State-changing requests require an `X-KodoKuru` header (CSRF), and the WebSocket checks Origin. Login attempts back off after failures.
- **HTTPS by default**, TLS 1.3 only, with a per-machine self-signed certificate; its SHA-256 fingerprint is printed at startup.
- **Agents never see secrets.** KodoKuru resolves `secret:<name>` itself when calling engines.
- File tools are sandboxed to the workspace `files/` folder: `..`, absolute paths and symlink escapes are refused.

## Cryptography: post-quantum where possible

The rule is post-quantum protection wherever it is possible today, and saying plainly where it isn't.

| What | Protection | Post-quantum? |
|---|---|---|
| Browser ↔ KodoKuru | TLS 1.3, key exchange **X25519MLKEM768** (X25519 + ML-KEM-768) preferred | Yes, for browsers that support it (Chrome 131+, Firefox 132+, Safari 26+). Older ones fall back to X25519, and Settings → Security shows which one *this* connection got. |
| KodoKuru → engines, GitHub, Lima downloads | rustls with the same provider | Yes when the server supports ML-KEM; classical otherwise. Plain-HTTP engines on the network are flagged **unencrypted** in Settings → Engines. |
| Vault (secrets) | XChaCha20-Poly1305 with a 256-bit master key; Argon2id-derived wrapping keys | Yes: symmetric 256-bit keys keep ~128-bit security against Grover's search. |
| Recovery key | 260 random bits | Yes (was 160 bits; raised for the same reason). |
| KodoKuru ↔ VMs | OpenSSH (Lima) over a local port; 9p shared folders over virtio | OpenSSH 9.x already defaults to the hybrid `sntrup761x25519-sha512` key exchange, and this traffic never leaves the machine. |
| TLS certificate signature | ECDSA P-256 | No: browsers don't accept ML-DSA certificates yet. Signatures matter only at connection time, so recorded traffic stays safe. |
| Release updates | Manifest signed with Ed25519 **and** ML-DSA-65, both required | Yes: an attacker must break both. |
| Session tokens, CSRF | random 256-bit values | Not applicable (no public-key crypto). |
| Workspace data at rest | Not encrypted by KodoKuru (see below) | Use full-disk encryption: AES-256 (LUKS, ZFS native encryption) is post-quantum safe. |

Implementation: every TLS connection goes through rustls with the aws-lc-rs backend (`kk_core::crypto`), installed as the process default before any client or server is built; `ring` is no longer a dependency. Tests handshake a client against the real server configuration and check that an ML-KEM-capable client gets `X25519MLKEM768` over TLS 1.3, and that an X25519-only client still connects and is reported as classical.

## At-rest protection (assessment)

The vault is the only data KodoKuru encrypts itself. The rest of the home folder is **plaintext on disk**:
- workspace files, inputs and outputs;
- the event log, which holds prompts, model replies, tool output and the ledger;
- checkpoints and captured requests;
- VM disks;
- `engines.toml`, apart from secrets, which are `secret:` references into the vault.

This is deliberate for now:
- Agents, VMs (via shared folders), builds and the user's own tools need the files as ordinary files.
- The event log must be readable while KodoKuru runs unattended after unlock.
- Encrypting it with the vault key would add little against an attacker who can read the disk while KodoKuru is unlocked, while making crash recovery and migration harder.

Exposure is to anyone who can read the disk while it is powered off, or as the KodoKuru user.

**Recommendation:**
1. Put the home folder on a full-disk-encrypted volume: LUKS2 with AES-256-XTS on the Ubuntu VM, or ZFS native encryption (AES-256-GCM) on the Proxmox dataset holding it. 256-bit symmetric keys are not meaningfully weakened by quantum computers.
2. Keep the folder mode 0700. KodoKuru sets new home and cache folders (and existing homes) to 0700, but never touches a shared folder such as `/tmp`.
3. Treat copies made for migration like the original.

Per-workspace encryption under the vault key is on the roadmap if a threat model needs it.

## Engines

`engines.toml` lists every engine. **Chat** engines are an agent's brain; other kinds (TTS, image) are capabilities the agent can use through the `media` tools once a skill unlocks them. Each engine has `max_concurrent`, and the scheduler holds one inference slot per request. With one slot (one Mac running oMLX), agents take turns, request by request.

A background loop checks `GET /models` on every engine every 20 s, and the UI shows online/offline/busy. When an engine is unreachable, runs move to *waiting for engine* and retry with backoff (3 s → 60 s); they don't fail.

Robustness for local models:
- reasoning from `reasoning_content`/`reasoning` fields and from inline `<think>` tags (split correctly across stream chunks);
- tool calls written as `<tool_call>{…}</tool_call>` text are parsed when the server didn't;
- broken JSON arguments are repaired (code fences, trailing commas, unclosed brackets); unrecoverable ones go back to the model as a clear error;
- `tool_call_mode = "text"` describes tools in the prompt for servers without native tool calling;
- servers that ignore `stream: true` are handled.

### Inference fidelity

**Parameters reach the server as configured.** The request body is built in one place (`Client::request_body`), and a mock-server test asserts that model, temperature, reasoning effort, `extra` fields and the output budget arrive exactly as configured. KodoKuru omits a field rather than inventing a default (no forced temperature, no disabled thinking, no substituted model). `extra` may not set fields KodoKuru owns (`model`, `messages`, `stream`, `tools`, `tool_choice`, `max_tokens`, `max_completion_tokens`, `temperature`, `reasoning_effort`, `response_format`, `stream_options`): `engines.toml` with such an override is rejected with a pointer to the proper setting, because a hidden `max_tokens` would break the budget arithmetic below.

**Effective limits** (`EngineConfig::limits`) are computed, shown and used the same way everywhere:
- context window: the configured `context_window`, or the server's own figure from `/models` (`max_model_len`, `context_length`, …) when that is smaller;
- output budget: `max_output_tokens`, reduced (with a note) only when it doesn't fit the context;
- headroom: `context_headroom` (default 5%) for tokenizer estimate error;
- prompt budget = context − output − headroom.

Settings → Engines and the Inference panel show these figures with their source and any notes.

**Termination is explicit.** Every response ends as `Complete`, `Length` (output limit), `Filtered` (content filter or backend refusal) or `Incomplete` (the stream broke, or the server ended without a finish reason). Only `Complete` is accepted:
- A cut-off reply is stored with `cut_off` set and the names of any unfinished tool calls. Those calls are **never executed**, and the reply never counts as final.
- The agent is asked to continue and to re-issue tool calls in full, at most `max_continuations` times in a row (default 3). After that the run pauses with a visible reason.
- `Filtered` pauses at once.
- Retries never repeat a tool call that already ran.

**Timeouts are separate:**
- `connect_timeout_secs` (10);
- `first_token_timeout_secs` (1800), which covers long local prefill;
- `idle_timeout_secs` (300) between tokens once generation has started.

The UI distinguishes *reading the context* (prefill) from *generating*. A first-token timeout is reported as such. Re-sending an expensive request only happens when the engine was actually unreachable, waiting at most `engine_wait_minutes` (0 = until it is back).

**Reasoning history is per engine** (`reasoning_history`):
- `none`, the default: earlier reasoning is not sent back, which matches most chat templates;
- `tool_loop`: reasoning is replayed within the current tool-calling loop, for interleaved-thinking models that require it;
- `all`.

`reasoning_field` names the field the server expects (`reasoning_content`, `reasoning`, …). Parsing is tested for:
- reasoning fields and `<think>` tags split across chunks;
- UTF-8 characters split across SSE chunks (the stream is buffered as bytes);
- literal `<` and `>` in normal text not being swallowed;
- mixed native and text tool calls, malformed arguments, and a tool call cut off by the length limit.

## The agent loop

A **run** rebuilds the agent's history from the event log, calls the engine (streaming deltas to the UI), executes tool calls, and repeats until the agent gives a final reply that passes these checks:

1. **New input first.** The agent always works through user messages that arrived during the run before finishing.
2. **Checklist nudge.** If the checklist still has open items, the harness asks the agent to finish or update them (once per run).
3. **Verification**, set per workspace (`verification`):
   - `off`: no check (the game-master template uses this). The result is recorded as *not reviewed*, never as verified.
   - `self_check`: after a run that used tools, the model judges its own reply as COMPLETE / CONTINUE / NEEDS_INPUT (bounded by `max_self_checks`, default 2). CONTINUE comes back as a harness message with the unmet requirement and the next action. A COMPLETE is labelled *self-assessed*.
   - `reviewer`: a fresh-context **reviewer helper**, optionally on a different engine (`reviewer_engine`), gets:
     - the user's requests, the final reply and the checklist (but not the transcript);
     - the active ledger, including regression tests to run.

     It loads the `review` skill (`reviewer_skill`) and ends with `VERDICT: PASS` or `VERDICT: FAIL` plus problems. A FAIL goes back to the agent as a harness message, at most `max_reviews` times (default 2). This is the "a separate agent checks the work, so the work doesn't grade itself" pattern.

**Verification fails visibly, never open.** Each run ends with a `Verification` event whose status is one of:
- `pass`;
- `fail` (problems remain after the last allowed review);
- `inconclusive` (no parsable verdict);
- `unavailable` (reviewer skill missing, engine failure);
- `not_reviewed`;
- `needs_input`.

Only `pass` from a reviewer is shown as **Verified**. Everything else is shown as what it is: a self-check pass reads "self-assessed", and a failed or impossible review is never shown as success.

**Reviewers and helpers are confined by KodoKuru, not by instructions.**
- A reviewer is a *read-only* helper, and any helper it starts inherits that.
- For a read-only agent, tools that change things are refused before they run (`Tool::changes_things`).
- Its `run_command` runs with `/workspace` and `/inputs` re-mounted read-only in a private mount namespace, as the unprivileged user with `no_new_privs`, so `sudo` can't undo it (`kk_env::confine`, tested against the real kernel). The VM's own disk (`/tmp`, home, `local_dirs`) stays writable, so the reviewer can build and run tests there.
- Read-only helpers run in parallel. Helpers that may change files run one at a time, so their edits can't interleave, and every change keeps its provenance in the event log.

**Budgets** (all per workspace, shown in Settings → Workspace):
- `max_steps_per_run` tool rounds (150), then *paused*;
- `max_parallel_helpers` (3), also bounded by engine `max_concurrent`;
- `max_continuations` (3), `max_self_checks` (2), `max_reviews` (2), `checklist_reminders` (1);
- `control_max_tokens`: the output budget for self-checks and summaries. By default it is the engine's full output budget with the engine's own sampling settings, so reasoning models have room to think.

Every limit that stops a run says which one it was.

The system prompt is rebuilt each turn but changes only when a skill is loaded or saved, so backends with prefix caching can reuse it.

**Context compaction is staged, and nothing is lost.** When the prompt estimate reaches `compaction.trigger` × the prompt budget:

1. **Trim.** Old tool results are replaced in the prompt by a one-line reference (`[#seq] … recall(#seq) for the original`), recorded as a `ContextTrim` event. This usually suffices.
2. **Summarise.** If trimming isn't enough, older history (everything but the most recent `keep_recent` share) is summarised in chunks into a `Compaction` event with fixed headings:
   - user requests;
   - decisions and constraints;
   - evidence and test results;
   - files changed;
   - open work.

   A summary cut off by the output limit is retried in smaller chunks and never accepted half-written. The cut lands on a user-message or assistant boundary, so tool-call pairs stay intact.
3. If compaction doesn't actually shrink the prompt, the run pauses with that reason instead of looping.

What survives compaction:
- **User requests are always kept verbatim**, outside the summary.
- The **ledger** (below) is in the system prompt.
- **Original events stay in the log.** `recall(#seq)` returns any of them in full.

If the server reports overflow anyway, KodoKuru compacts and retries once.

**Resume.** Run state is an event. On start or unlock, the main agent is woken if it was running, waiting, or has unanswered input. Helpers that were mid-task are marked stopped; the main agent's interrupted `delegate` call gets an "interrupted" result and it decides whether to delegate again. A tool call with no recorded result (KodoKuru stopped mid-call) gets a synthetic result saying it was interrupted and its outcome is unknown, so the agent checks state before retrying.

**Approvals.** Tools can require approval depending on workspace policy (`command_policy`, `paid_engine_policy`, `skill_policy`, `env_policy`; host environments always ask). The run waits, and the UI shows an approval card with an optional note to the agent. VM proposals and plans can be edited on the card before approving.

**Plan first** (`approval_mode = "plan_first"`). For each new request the agent may only investigate:
- read, search, recall and look things up;
- run commands, confined read-only as for reviewers;
- delegate to read-only helpers.

Then it calls `submit_plan`. Until the user approves (optionally editing the plan), every tool that changes things is refused by the harness, whatever the prompt says, and the restriction is shown in the Inference panel. Approval emits `PlanApproved` and lifts the restriction for that request. `autonomous` (the default) keeps the old behaviour.

**Large files and long output.**
- `read_file` pages by line or by byte offset, streaming from disk, so any part of a file of any size is reachable. Results state the range returned, the total size and whether the end was reached.
- Command output is captured in full up to 256 MiB in `outputs/`. The model sees a bounded head and tail plus the path of the full file, which it can page through (`/outputs/...`).
- Any tool result over `tool_output_limit` (60,000 bytes by default) is saved whole and replaced by a preview and a pointer, so nothing is silently dropped.

## Skills, helpers and evals

This replaced an earlier design with a lead agent, role-based agents, a task board and automatic report routing. Anthropic's guidance of October 2026 is to fold subagents back into one main loop: a single agent with the whole context makes fewer hand-off mistakes, and the cost of coordination (lost context, ping-pong, duplicated work) usually outweighs the benefit. Multi-agent setups still help in three cases, and those are exactly what `delegate` is for.

**Skills (progressive disclosure).** A skill is a folder with a `SKILL.md`: front matter with `name`, `description` and optional `tools` (tool groups it unlocks), then the instructions. The system prompt lists only names and one-line descriptions. The agent calls `use_skill` to load a body when the task matches; that emits a `SkillLoaded` event, which also unlocks the skill's tool groups for the rest of the conversation. Templates choose which skills a workspace starts with and which are *preloaded* (always in the prompt). A skill that isn't in the workspace is copied in from the library on first use, so the folder stays self-contained.

Built-in skills: `implementation`, `debugging`, `software-design`, `review`, `reverse-engineering`, `environments`, `game-master`, `continuity-check`, `media-production`, `report-writing`, `skill-authoring`. Tests keep every built-in under ~1,200 tokens and their descriptions from overlapping.

**Tool groups.** The main agent always has `fs`, `shell`, `checklist`, `tasks` (a simple task list), `core` (`use_skill`, `list_engines`…) and `delegate`. Helpers get `fs`, `shell`, `checklist` and `core`. `env`, `state` (world state + dice), `media` and `skills` (`save_skill`) are unlocked by skills.

**Helpers (`delegate`).** The main agent passes a title, a self-contained task, context, and optionally a skill and an engine. The helper starts with an empty context, works with its own checklist, and its final reply is the tool result. Several `delegate` calls in one reply run in parallel. Helpers cannot delegate further. Use them for:
1. **independent verification** (a reviewer that didn't see how the work was done);
2. **context-heavy work** where only the conclusion matters (reading a large codebase or binary dump);
3. **independent parallel subtasks**.
The UI shows each helper's transcript inline under its `delegate` call.

**Skill maintenance.** The agent can write or update skills with `save_skill` (approval per `skill_policy`); the `skill-authoring` skill tells it when that's worth it. Settings → Skills and the workspace Skills panel show a report per skill: size, uses and last use (from `SkillLoaded` events across workspaces), which workspaces have it, and eval coverage. Flags: *never used*, *large*, *overlaps another skill*, *no evals*, *only in this workspace*, *differs from library*. A workspace skill can be **promoted** to the library, and library skills added to or removed from a workspace.

**Skill changes are measured before they are kept.**
- Every save to the library keeps the previous version (`skills/<name>/history/`). The editor lists earlier versions and can load one back.
- **Evaluate & promote** runs the skill's evals twice in throwaway workspaces, once with the library version (baseline) and once with the workspace version (candidate). It promotes only if the candidate's pass rate is at least the baseline's, and posts both report ids either way.
- Promoting without evaluating stays possible, labelled as such.

**Evals.** An eval case is a TOML file with:
- a template, a skill, a prompt and seed files;
- optionally a `vm` recipe;
- checks:
  - files: `file_exists`, `file_absent`, `file_contains`, `file_not_contains`, `file_equals`;
  - replies: `reply_contains`, `reply_not_contains`;
  - `state_matches`;
  - `command`: run a command in the case's VM and check its exit code or output;
  - `judge`: the engine grades against a rubric.

Built-in cases live in the binary, user cases in `home/evals/` or a skill's `evals/` folder.

A suite runs each case several times (agents aren't deterministic) in throwaway workspaces under `home/evals/runs/`, with approvals on auto. It can override the engine, the verification mode or a skill. **VM cases** get a disposable VM provisioned before the run and destroyed after. They are reported as *skipped*, not failed, on a machine whose VM check hasn't passed. Built-in VM cases fix a failing Python test suite and build a C program.

Reports in `home/evals/results/` record per run:
- pass rate and duration;
- prompt and completion tokens, prefill time;
- LLM and tool calls, helpers used, skills loaded.

They also record the effective limits of each engine, so comparisons are made under known budgets. Metrics the server didn't report are stored as **unknown**, not zero, and skipped runs don't count towards pass rates.

## Engineering ledger

Lasting facts are kept apart from the conversation in a per-workspace ledger (`LedgerEntry` events, projected into a table):
- requirements;
- constraints;
- decisions;
- known failures;
- regression tests, each with the command that runs it and what passing looks like.

Entries have ids (R1, C2, D3, F4, T5), a status (active, resolved, retired, superseded via `supersedes`), references to the evidence (`#seq`) and who wrote them.

- The agent writes them with `ledger_record` and searches them with `ledger_search`.
- The active entries are in its system prompt, so they survive compaction and new conversations.
- Reviewers receive them and are told to run the regression tests.
- The user can add or edit entries in the Ledger panel.

## Checkpoints and rewind

Before every agent run KodoKuru takes a checkpoint of the workspace `files/` (`auto_checkpoints`; the user can also checkpoint at any time).
- Checkpoints are content-addressed: unchanged files cost nothing, and files over 256 MiB are listed as skipped.
- They record the event sequence number at that moment.
- The newest `keep_checkpoints` (30) automatic ones are kept.

**Rewind** (with the agent stopped):
1. checkpoints the current state first, as an *undo point*;
2. restores the files exactly, removing files created since;
3. emits a `Rewind` event.

With "also rewind the conversation", the events between the checkpoint and the rewind are hidden from the agent's context (they stay in the log, shown dimmed in the UI). Undo is a rewind to the undo point. VM disks are not part of checkpoints.

## Inference inspector and diagnostics

The Inference panel shows exactly what the next request will contain:
- engine and model;
- sampling and reasoning settings, timeouts and tool-call mode;
- effective limits with their source;
- the current context estimate against the compaction threshold;
- any permission restriction in force;
- the full system prompt and every tool schema.

Below that is a table of past model calls (`LlmCall` events) with:
- purpose (turn, self-check, compaction, review);
- outcome and finish reason;
- prompt and output tokens **as reported by the server** (or an estimate, marked as one);
- prefill time and total time.

**Capture requests** (opt-in per workspace) saves the exact request bodies to the workspace's `debug/requests/`. API keys are never part of a body (they travel in headers KodoKuru adds), and the folder never leaves the workspace.

**Download diagnostics** exports settings, effective limits and the call table, but no prompts, file contents, request bodies or secrets. KodoKuru sends no telemetry anywhere.

**Prompt profiles.** The working-style part of the system prompt is a profile:
- `engineering` (default for software work);
- `creative` (used by the game-master template);
- `minimal`;
- user profiles in `home/prompts/*.md`, which can also override built-ins.

A workspace picks one and can add `prompt_extra`, and an engine can add `prompt_append` for model-specific needs. The rules that matter for safety (tool permissions, plan-first, read-only helpers, VM-only, approvals) are enforced in code, so editing prompts never weakens them.

## Environments

Commands run inside **VMs that belong to the workspace**; by default a workspace is *VM-only* (`vm_only = true`), so nothing runs on the KodoKuru machine itself. The KodoKuru machine is already a VM on Proxmox, so workspace VMs are one level of nested virtualization (Proxmox → KodoKuru VM → workspace VMs); there is deliberately no extra "generic VM" layer, since a third level is unsupported and slow.

**How VMs come to exist.** Templates don't predefine VMs. While designing, the agent loads the `environments` skill and calls `propose_environments`: per VM a name, a purpose the user can judge, CPUs, memory, disk, a provision script and optional `local_dirs`. The proposal is checked against the machine first (CPUs per VM, total memory leaving 4 GiB for the host). The user sees an approval card where they can edit sizes and the script, then approve or reject with a note. On approval KodoKuru writes the recipes, sets the default VM, turns on VM-only mode, and creates and starts the VMs; the tool result tells the agent exactly what was created, including the user's edits. (`env_policy = "auto"` skips the card.)

The `Environment` trait has three implementations:
- `lima`: a Lima VM (QEMU/KVM) driven through `limactl`;
- `host`: commands on the KodoKuru machine; refused in VM-only workspaces, otherwise always needs approval;
- `none`: file tools only.

**Files are shared, never copied.**
- `files/` is mounted read-write at `/workspace`, `inputs/` read-only at `/inputs` (Lima's default 9p mount on QEMU). Edits on either side are visible on the other at once.
- The agent's file tools use the same paths: `/workspace/...` or relative for files, `/inputs/...` for read-only reads.
- Shared folders are slow for thousands of small files, so a recipe can list `local_dirs` (`node_modules`, `target`, `.venv`). Each becomes a symlink in `files/` to `/var/lib/kodokuru-local/<dir>` on the VM's own disk. The link dangles on the host, which only means build output stays in the VM.

**Portability: the home folder holds everything.**
- Each VM's Lima data lives in `envs/<name>/lima/`, used as `LIMA_HOME`: the disk, Lima's config and the ssh key the VM trusts.
- Unix socket paths must stay short, so `LIMA_HOME` is reached through a link in the cache named after a hash of the folder's path; a moved workspace simply gets a new link.
- Lima's image downloads go to the KodoKuru cache (`XDG_CACHE_HOME`), not `~/.cache`.
- On every start the mounts are re-pointed at the workspace's current location (`limactl edit --set`).
- `kodokuru stop` shuts all VMs down cleanly (in parallel, forcing after 2 minutes) and flushes the databases, so the home folder can be copied to another Ubuntu machine as is.
- A test with the real Lima 2.2.1 creates a VM definition, moves the workspace and checks that Lima finds the VM at the new path with its mounts following.

**Running commands.** `limactl shell --workdir /workspace/... bash -lc …` with a guest-side `timeout` plus a host-side safety timeout; the process group is killed on timeout or stop. The first command auto-starts a stopped VM; progress streams to the UI. Read-only agents' commands run confined (see Verification above); the `host` environment refuses them outright, since it can't confine them.

**Network isolation is enforced.** A recipe with `network = false` gets an nftables egress lock inside the VM after provisioning: table `inet kodokuru`, output policy *drop*, accepting only loopback and replies on established connections. That keeps `limactl shell` (an inbound ssh) working. Agent commands then run as the unprivileged user with `no_new_privs`, so they can't remove the table. KodoKuru checks the lock before every command and re-applies it if it is missing. A test builds two network namespaces joined by a veth pair and checks that the same ruleset blocks outgoing connections while incoming ones still work. The VM check confirms the lock inside a real VM.

**VM check.** The setup wizard (and Settings → About) runs a check:
1. prerequisites;
2. Lima;
3. boot a throwaway Ubuntu VM in the cache;
4. write through `/workspace`, read `/inputs`, and confirm `/inputs` is read-only;
5. apply the egress lock and confirm that outgoing connections fail;
6. delete the VM.

The base image stays cached for the first real VM. The result is stored per machine (`machines/<id>/vm-check.json`), so a home folder moved to a new machine shows "not checked" there.

`kodokuru doctor [--fix]` checks KVM access, QEMU, `qemu-img`, the SFTP server, ssh, non-root, and Lima. Missing apt packages can be installed after confirmation, and Lima can be downloaded into the cache with SHA-256 verification against the official `SHA256SUMS`.

## Process model and updates

- `kodokuru.sh` (repo root) is the launcher for source checkouts. It does `git pull --ff-only` (and re-execs itself if it changed), installs system packages via sudo/apt (build tools, QEMU, ssh, SFTP server), handles the `kvm` group (re-running under `sg kvm`), installs Rust via rustup and Node 22 into the cache (SHA-256 verified) when missing, rebuilds the web UI and binary when sources changed, then execs `kodokuru` with the original arguments. It reads but never consumes options; `--no-update` and `--no-doctor` are global flags of the binary, so they pass through to any subcommand.
- `kodokuru start` runs the update check, then the prerequisite check (interactive prompts need a terminal), then re-launches itself detached (`setsid`) and waits until the port answers. `--foreground` is for development and systemd.
- **Signed updates.** Releases carry a `release-manifest.json` listing each archive's version, size and SHA-256, plus `release-manifest.sig.json` with an **Ed25519 and an ML-DSA-65 signature** (FIPS 204, via aws-lc-rs). An update is installed only if:
  - **both** signatures verify against a key built into the running binary (`assets/release-keys.json`), or one added by an earlier signed manifest;
  - the version is newer than both the running one and the newest ever accepted (rollback protection, kept in `home/update-state.json`);
  - the downloaded archive matches the manifest exactly.

  GitHub is only the transport. Manifests can add and revoke keys (rotation). The binary is swapped atomically (previous kept as `kodokuru.prev`) and KodoKuru re-execs. Updates apply only at start, so a restart doesn't lose work.

  Until the first release key is configured, builds trust no keys and never self-update from downloads. Source checkouts update with `git pull` in `kodokuru.sh`, which trusts the git remote (see Intentional limits). Maintainer steps are in [RELEASING.md](RELEASING.md).
- SIGTERM/SIGINT pause runs without marking them stopped, so they resume next start, then stop the workspace VMs cleanly.

## Web UI

React + TypeScript, built by Vite and embedded in the binary (`rust-embed`). It's a thin client: REST for actions and state, plus one WebSocket carrying events, streamed deltas, VM logs, engine health and lock changes. It catches up with `events?after=seq` after reconnecting. Light and dark themes follow the system.

## Status

Built and tested (97 automated tests, plus browser runs against a mock engine):
- **Inference** (mock OpenAI-compatible servers):
  - configured parameters reach the server unchanged;
  - reserved `extra` fields are rejected;
  - the backend context is read from `/models`;
  - length, filtered and incomplete terminations are distinguished;
  - a cut-off tool call is reported and never run;
  - slow prefill is waited for while idle gaps stay bounded;
  - UTF-8 and `<think>` tags split across chunks, literal angle brackets.
- **Agent loop** (scripted mock engine):
  - cut-off replies never run partial tool calls, and repeated cut-offs pause;
  - engine settings survive the agent loop;
  - verification never fails open (FAIL after the cap, unparsable verdict, missing reviewer skill);
  - reviewers are read-only by construction;
  - plan-first blocks changes until approval;
  - compaction keeps requirements and originals;
  - the ledger survives compaction and reaches reviewers;
  - files over 2 MiB and long outputs are fully reachable;
  - rewind restores files and conversation and can be undone;
  - earlier features: checklist nudge, skills, parallel helpers, reviewer FAIL then PASS, resume after a crash, locked runtime, evals, VM proposals, the memory budget, read-only `/inputs`.
- **Kernel-level:**
  - read-only confinement against the real kernel (bind remount, `no_new_privs`, can't be undone);
  - the nftables egress lock in two network namespaces (outgoing blocked, incoming allowed).
- **Crypto:**
  - post-quantum TLS handshake against the real server config;
  - real Chrome negotiates `X25519MLKEM768`;
  - hybrid release signatures: sign, verify, tamper and rollback refusal, via unit tests and the CLI.
- **Lima:** create/edit/list/delete with the real Lima 2.2.1, including a workspace moved to another path.
- **UI** (headless Chrome against a mock engine):
  - a plan-first run with an edited plan;
  - a cut-off reply and its continuation;
  - the ledger, an independent review shown as *Verified*;
  - the Inference panel and checkpoint rewind/undo.

Not yet verified on real hardware:
- Booting Lima VMs on real KVM (the Proxmox guest with nested virtualization), and with it:
  - the network-isolation step of the VM check inside a real VM;
  - read-only confinement inside a VM;
  - the built-in VM evals.
- Real local models through oMLX: reasoning-history settings per model, prefill timings, and whether the continuation prompt works well for a given model.
- The signed release workflow end to end, which needs the `KODOKURU_RELEASE_KEY` secret and a first tag. (The static musl build with aws-lc-rs that it uses passes in CI on every push.)

### Intentional limits

- **Helpers that change files run one at a time** rather than in separate worktrees or overlays. This avoids merge conflicts entirely, at the cost of parallelism for writers. Read-only helpers still run in parallel.
- **VM disks are not checkpointed.** Snapshots of multi-GiB qcow2 disks per run would be slow and large. Rewind covers the workspace files the VMs share, and VMs can be re-provisioned from their recipes.
- **Source checkouts trust the git remote** (`git pull` over HTTPS with post-quantum key exchange where GitHub supports it). Signed tags could close this later. Binary updates are independently signed.
- **The TLS certificate signature is classical** (ECDSA P-256) because browsers don't accept ML-DSA certificates yet. The key exchange is post-quantum.
- **Plain-HTTP engines** (a typical oMLX on the LAN) are unencrypted. They are flagged in the UI, and putting the engine behind HTTPS fixes it.
- **Workspace data at rest is not encrypted by KodoKuru**; use full-disk encryption (see the assessment above).
- **Token figures are only as good as the server's.** When usage isn't reported, KodoKuru shows estimates as estimates and stores "unknown" in evals.

Also not built yet: file upload in the UI, multi-user accounts, macOS hosts.

## Roadmap

1. First real runs against oMLX; tune profiles, skills and verification with real models, using the evals.
2. Lima VM boot on the Proxmox guest; run the VM evals there.
3. Attachments and file editing in the UI; diff views for edits.
4. MCP client so agents can use existing tool servers.
5. Channels and visibility rules for games (player-visible table vs. GM-private notes).
6. Automatic skill suggestions from eval failures and repeated corrections.
7. Optional per-workspace encryption at rest; signed git tags for source updates.
