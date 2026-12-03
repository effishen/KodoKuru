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
| Session tokens, CSRF | random 256-bit values | Not applicable (no public-key crypto). |

Implementation: every TLS connection goes through rustls with the aws-lc-rs backend (`kk_core::crypto`), installed as the process default before any client or server is built; `ring` is no longer a dependency. Tests handshake a client against the real server configuration and check that an ML-KEM-capable client gets `X25519MLKEM768` over TLS 1.3, and that an X25519-only client still connects and is reported as classical.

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

**Running commands.** `limactl shell --workdir /workspace/... bash -lc …` with a guest-side `timeout` plus a host-side safety timeout; the process group is killed on timeout or stop. The first command auto-starts a stopped VM; progress streams to the UI.

**VM check.** The setup wizard (and Settings → About) runs a check:
1. prerequisites;
2. Lima;
3. boot a throwaway Ubuntu VM in the cache;
4. write through `/workspace`, read `/inputs`, and confirm `/inputs` is read-only;
5. delete the VM.

The base image stays cached for the first real VM. The result is stored per machine (`machines/<id>/vm-check.json`), so a home folder moved to a new machine shows "not checked" there.

`kodokuru doctor [--fix]` checks KVM access, QEMU, `qemu-img`, the SFTP server, ssh, non-root, and Lima. Missing apt packages can be installed after confirmation, and Lima can be downloaded into the cache with SHA-256 verification against the official `SHA256SUMS`.

## Process model and updates

- `kodokuru.sh` (repo root) is the launcher for source checkouts. It does `git pull --ff-only` (and re-execs itself if it changed), installs system packages via sudo/apt (build tools, QEMU, ssh, SFTP server), handles the `kvm` group (re-running under `sg kvm`), installs Rust via rustup and Node 22 into the cache (SHA-256 verified) when missing, rebuilds the web UI and binary when sources changed, then execs `kodokuru` with the original arguments. It reads but never consumes options; `--no-update` and `--no-doctor` are global flags of the binary, so they pass through to any subcommand.
- `kodokuru start` runs the update check, then the prerequisite check (interactive prompts need a terminal), then re-launches itself detached (`setsid`) and waits until the port answers. `--foreground` is for development and systemd.
- Updates come from GitHub releases (`kodokuru-<arch>-linux.tar.gz` + `.sha256`). The binary is verified, swapped atomically (previous kept as `kodokuru.prev`), and KodoKuru re-execs. Updates apply only at start; a restart doesn't lose work. Source builds skip the check.
- SIGTERM/SIGINT pause runs without marking them stopped, so they resume next start, then stop the workspace VMs cleanly.

## Web UI

React + TypeScript, built by Vite and embedded in the binary (`rust-embed`). It's a thin client: REST for actions and state, plus one WebSocket carrying events, streamed deltas, VM logs, engine health and lock changes. It catches up with `events?after=seq` after reconnecting. Light and dark themes follow the system.

## Status

Built and tested:
- **Unit tests:** vault, sandboxing, parsing, context rebuilding.
- **Integration tests against a scripted mock engine:** checklist nudge, skill loading and tool unlocking, parallel helpers, reviewer FAIL then PASS, resume after a crash, locked runtime, an eval suite end to end, and VM proposals (refused before any VM exists, edited on the card, created and started with a fake `limactl`, used for commands, stopped on shutdown), the memory budget, and read-only `/inputs`.
- **TLS:** post-quantum handshake against the real server config; real Chrome negotiates `X25519MLKEM768` over TLS 1.3 with a running KodoKuru.
- **End-to-end:** setup, login, lock and recovery over HTTPS, and UI flows in headless Chrome.
- **Lima:** create/edit/list/delete with the real Lima 2.2.1, including a workspace moved to another path.

Not yet verified or not built:
- Booting Lima VMs on real KVM (needs the Proxmox guest with nested virtualization): the VM check and the first real proposal will be the first boots.
- The static musl release build with aws-lc-rs (CI builds it; not built locally).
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
