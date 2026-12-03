# KodoKuru design

KodoKuru is a local LLM harness: a server you run on a Linux machine that gives local (or remote) models a structured way to work. One agent per workspace works with tools and on-demand skills inside isolated environments, handing self-contained jobs to fresh-context helpers when that helps, and you can see everything they do in a web UI. This document records the architecture and the decisions behind it.

## Goals

1. **Behave like a strong, careful agent**, even with smaller local models: plan, keep a checklist, do one thing at a time, verify with evidence, report honestly. The harness enforces what it can; the model's capability is still the ceiling.
2. **One agent, not an org chart.** The user talks to one agent per workspace. It loads skills when a task needs them and delegates to short-lived helpers only for independent checks, context-heavy exploration or genuinely parallel work. All of it is visible.
3. **Domain-agnostic.** The same core handles software development, reverse engineering and an LLM-run game. Templates, skills and tools change; the core doesn't.
4. **Isolated, portable workspaces.** One folder per workspace, and copying it moves it.
5. **Robust.** Survive restarts, engine outages and context limits without losing work.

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
| **Cache** | Lima install, VM base images, downloads, Lima socket symlinks | Disposable |

Per-machine settings (VM CPU limits, port overrides, TLS certificate) live in the home under `machines/<machine-id>`. The machine id is derived from `/etc/machine-id`, so a copied home picks the right settings on each machine and starts from defaults on a new one.

The home and workspaces carry a **schema version**. A newer KodoKuru upgrades older data (backing up the config first); an older KodoKuru refuses newer data instead of damaging it.

## Workspace folder

```
<workspace>/
  workspace.toml   id, name, template, schema version, settings (policies, limits)
  kodokuru.db      event log + projections (SQLite, WAL)
  files/           the project's files — mounted at /workspace in VMs
  skills/<name>/   SKILL.md for each skill used here (copied in, so the folder works anywhere)
  envs/<name>/     env.toml recipe (+ lima/ instance with the VM disk when keep_disk)
  attachments/
  .lock            held while open; prevents two KodoKuru processes sharing it
```

## Security

- **Vault, modelled on Proton.** A random 256-bit master key encrypts the secrets (XChaCha20-Poly1305). The master key is stored wrapped twice: once under a key derived from the **password** (Argon2id, 64 MiB, 3 passes) and once under a key derived from the **recovery key**. Only ciphertext, salts and wrapped keys are on disk. A wrong password fails authentication. Changing the password re-wraps only the master key.
- **Locked at start.** After a (re)start the engine is locked. The first web login decrypts the master key in memory, and queued agent work resumes. Logging out ends the browser session only; **Lock** forgets the key and pauses runs. Unattended auto-unlock was deliberately left out.
- **First-run setup** needs a one-time code printed in the terminal, so nobody else on the LAN can claim the instance.
- **Sessions:** HttpOnly + SameSite=Strict cookie. State-changing requests require an `X-KodoKuru` header (CSRF), and the WebSocket checks Origin. Login attempts back off after failures.
- **HTTPS by default** with a per-machine self-signed certificate; its SHA-256 fingerprint is printed at startup.
- **Agents never see secrets.** KodoKuru resolves `secret:<name>` itself when calling engines.
- File tools are sandboxed to the workspace `files/` folder: `..`, absolute paths and symlink escapes are refused.

## Engines

`engines.toml` lists every engine. **Chat** engines are an agent's brain; other kinds (TTS, image) are capabilities the agent can use through the `media` tools once a skill unlocks them. Each engine has `max_concurrent`, and the scheduler holds one inference slot per request. With one slot (one Mac running oMLX), agents take turns, request by request.

A background loop checks `GET /models` on every engine every 20 s, and the UI shows online/offline/busy. When an engine is unreachable, runs move to *waiting for engine* and retry with backoff (3 s → 60 s); they don't fail.

Robustness for local models:
- reasoning from `reasoning_content`/`reasoning` fields and from inline `<think>` tags (split correctly across stream chunks);
- tool calls written as `<tool_call>{…}</tool_call>` text are parsed when the server didn't;
- broken JSON arguments are repaired (code fences, trailing commas, unclosed brackets); unrecoverable ones go back to the model as a clear error;
- `tool_call_mode = "text"` describes tools in the prompt for servers without native tool calling;
- servers that ignore `stream: true` are handled.

## The agent loop

A **run** rebuilds the agent's history from the event log, calls the engine (streaming deltas to the UI), executes tool calls, and repeats until the agent gives a final reply that passes these checks:

1. **New input first.** The agent always works through user messages that arrived during the run before finishing.
2. **Checklist nudge.** If the checklist still has open items, the harness asks the agent to finish or update them (once per run).
3. **Verification**, set per workspace (`verification`):
   - `off`: no check (the game-master template uses this).
   - `self_check`: after a run that used tools, the model judges its own reply as COMPLETE / CONTINUE / NEEDS_INPUT (bounded: 2 per run). CONTINUE comes back as a harness message with the unmet requirement and the next action.
   - `reviewer`: a fresh-context **reviewer helper** gets the user's requests, the final reply and the checklist, but not the transcript. It loads the `review` skill (configurable with `reviewer_skill`), may only look and run (list/read/search files, run commands, read state), and ends with `VERDICT: PASS` or `VERDICT: FAIL` plus problems. A FAIL goes back to the agent as a harness message; at most 2 reviews per run. This is the "a separate agent checks the work, so the work doesn't grade itself" pattern.

Limits: `max_steps_per_run` tool rounds (then *paused*), and `max_parallel_helpers` helpers at once (also bounded by engine capacity).

The system prompt is rebuilt each turn but changes only when a skill is loaded or saved, so backends with prefix caching can reuse it.

**Context compaction.** When the estimated prompt exceeds about 85% of the window, older history is summarised by the model into a `Compaction` event. The cut lands on a message boundary so tool-call pairs stay intact, and the summary replaces the older events in later prompts. If the server reports overflow, KodoKuru compacts and retries once.

**Resume.** Run state is an event. On start or unlock, the main agent is woken if it was running, waiting, or has unanswered input. Helpers that were mid-task are marked stopped; the main agent's interrupted `delegate` call gets an "interrupted" result and it decides whether to delegate again. A tool call with no recorded result (KodoKuru stopped mid-call) gets a synthetic result saying it was interrupted and its outcome is unknown, so the agent checks state before retrying.

**Approvals.** Tools can require approval depending on workspace policy (`command_policy`, `paid_engine_policy`, `skill_policy`; host environments always ask). The run waits, and the UI shows an approval card with an optional note to the agent.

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

**Evals.** An eval case is a TOML file: template, skill, prompt, seed files, and checks (`file_exists`, `file_absent`, `file_contains`, `file_not_contains`, `file_equals`, `reply_contains`, `reply_not_contains`, `state_matches`, and `judge`, where the engine grades against a rubric). Built-in cases live in the binary, user cases in `home/evals/` or a skill's `evals/` folder. A suite runs each case several times (agents aren't deterministic) in throwaway workspaces under `home/evals/runs/`, with approvals on auto, optionally overriding the engine or verification mode. Reports in `home/evals/results/` record pass rate, duration, tokens, LLM and tool calls, helpers used and skills loaded per run, so you can compare an engine, a verification mode or a skill edit on your own hardware.

## Environments

The `Environment` trait has three implementations:
- `none`: file tools only.
- `host`: commands on the KodoKuru machine in `files/`. Unisolated; approval required.
- `lima`: a Lima VM (QEMU/KVM on Linux) driven through `limactl`.

For Lima:
- The **recipe** (`env.toml`: image, CPUs, memory, disk, provision script) lives in the workspace, so the VM can always be rebuilt.
- With `keep_disk = true` the instance directory (disk included) lives in `envs/<name>/lima/`, so the exact VM state travels with the workspace. `LIMA_HOME` points to a short symlink in the cache because unix socket paths must stay short.
- On every start the shared-folder mount is re-pointed at the current `files/` path (`limactl edit --set`), so a workspace copied to another machine keeps working.
- Commands run as `limactl shell --workdir /workspace/... bash -lc …` with a guest-side `timeout` plus a host-side safety timeout. The whole process group is killed on timeout or stop.
- The first command auto-starts the VM; progress streams to the UI.

`kodokuru doctor [--fix]` checks KVM access, QEMU, `qemu-img`, the SFTP server (needed for shared folders), ssh, non-root, and Lima. Missing apt packages can be installed after confirmation, and Lima can be downloaded into the cache with SHA-256 verification against the official `SHA256SUMS`.

## Process model and updates

- `kodokuru.sh` (repo root) is the launcher for source checkouts. It does `git pull --ff-only` (and re-execs itself if it changed), installs system packages via sudo/apt (build tools, QEMU, ssh, SFTP server), handles the `kvm` group (re-running under `sg kvm`), installs Rust via rustup and Node 22 into the cache (SHA-256 verified) when missing, rebuilds the web UI and binary when sources changed, then execs `kodokuru` with the original arguments. It reads but never consumes options; `--no-update` and `--no-doctor` are global flags of the binary, so they pass through to any subcommand.
- `kodokuru start` runs the update check, then the prerequisite check (interactive prompts need a terminal), then re-launches itself detached (`setsid`) and waits until the port answers. `--foreground` is for development and systemd.
- Updates come from GitHub releases (`kodokuru-<arch>-linux.tar.gz` + `.sha256`). The binary is verified, swapped atomically (previous kept as `kodokuru.prev`), and KodoKuru re-execs. Updates apply only at start; a restart doesn't lose work. Source builds skip the check.
- SIGTERM/SIGINT pause runs without marking them stopped, so they resume next start.

## Web UI

React + TypeScript, built by Vite and embedded in the binary (`rust-embed`). It's a thin client: REST for actions and state, plus one WebSocket carrying events, streamed deltas, VM logs, engine health and lock changes. It catches up with `events?after=seq` after reconnecting. Light and dark themes follow the system.

## Status

Built and tested:
- **Unit tests:** vault, sandboxing, parsing, context rebuilding.
- **Integration tests against a scripted mock engine:** checklist nudge, skill loading and tool unlocking, parallel helpers, reviewer FAIL then PASS, resume after a crash, locked runtime, an eval suite end to end.
- **End-to-end:** setup, login, lock and recovery over HTTPS, and UI flows in headless Chrome.
- **Lima:** create/edit commands checked against Lima 2.2.1.

Not yet verified or not built:
- Booting Lima VMs on real KVM (needs the Proxmox guest with nested virtualization).
- Network isolation for VMs (`network = false` is recorded but **not enforced**).
- Checkpoints / rewind (restore files, conversation and memory to an earlier point).
- Long-term memory across tasks, beyond the task ledger and compaction.
- File upload/attachments in the UI.
- Multi-user accounts (single user today).
- macOS host support (Lima works there; untested).

## Roadmap

1. First real runs against oMLX; tune prompts, skills and verification with real models, using the evals.
2. Lima VM boot on the Proxmox guest; network isolation.
3. Checkpoints and rewind using the event log plus file snapshots.
4. Attachments and file editing in the UI; diff views for edits.
5. MCP client so agents can use existing tool servers.
6. Channels and visibility rules for games (player-visible table vs. GM-private notes).
7. Automatic skill suggestions from eval failures and repeated corrections.
