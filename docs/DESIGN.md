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
  claude/          Claude Code engine only: this workspace's Claude Code transcripts (projects/) and its skills plugin
  envs/<name>/     env.toml recipe + lima/ (Lima's LIMA_HOME: the VM disk, its config and ssh key)
  attachments/
  .lock            held while open; prevents two KodoKuru processes sharing it
```

## Security

- **Vault, modelled on Proton.** A random 256-bit master key encrypts the secrets (XChaCha20-Poly1305). The master key is stored wrapped once per **admin**, under a key derived from that admin's password (Argon2id, 64 MiB, 3 passes), and once under a key derived from the **recovery key**. Only ciphertext, salts, wrapped keys and password hashes are on disk. A wrong password fails authentication. Changing a password re-wraps only the master key.
- **Users and roles** (`vault.json` version 2; a version-1 vault becomes one admin called `admin` on first start):
  - Every user has an Argon2id password hash. **Admins** also have their own wrap of the master key, so an admin's password unlocks KodoKuru after a restart. **Members** have no wrap: they log in only while KodoKuru is unlocked, and their password can never decrypt anything. While locked, a member's correct password gets "an admin needs to log in first".
  - A member made admin gets their wrap at their next login (it needs their password). An admin made member loses it at once. KodoKuru always keeps at least one admin who can unlock it, and admins can't remove or demote themselves.
  - The recovery key sets a new password for an admin. Admins reset members' passwords. A reset or password change ends that user's other sessions; removing a user ends all of theirs.
  - Removing an admin doesn't rotate the master key: someone who kept a copy of `vault.json` and knows that admin's password can still decrypt it. After removing an admin, rotate the API keys in the vault.
- **Workspace ownership.** `workspace.toml` records the owner's user id. Admins see every workspace, grouped by owner in the sidebar, and can give one to another user (right-click the workspace in the sidebar → Workspace settings → Owner). Members see and act only in their own: every workspace route, file download and live message checks the owner, and someone else's workspace is "not found". Workspaces with no owner, or an owner this KodoKuru doesn't know (copied from elsewhere), are for admins only.
- **Member workspaces are confined**, whatever their stored settings say:
  - only engines an admin marked *shared with members* (`shared = true` in `engines.toml`); members don't see other engines, keys or addresses;
  - commands only inside the workspace's own VMs, because the host and its other workspaces belong to everyone;
  - no saving skills to the shared library, no secrets, engines, evals, users or VM check.
  A Claude subscription engine shouldn't be shared: the plan is for one person.
- **Locked at start.** After a (re)start the engine is locked. The first admin login decrypts the master key in memory, and queued agent work resumes. **Log out** ends the browser session only; agents keep working. There is no lock button: the key is forgotten only when KodoKuru stops (it is never written to disk), and someone who can read the machine's memory could equally read the files or catch the password at the next login, so a lock would add little. Unattended auto-unlock was deliberately left out.
- **First-run setup** needs a one-time code printed in the terminal, so nobody else on the LAN can claim the instance.
- **Sessions:** HttpOnly + SameSite=Strict cookie. State-changing requests require an `X-KodoKuru` header (CSRF), and the WebSocket checks Origin. Login attempts back off after failures.
- **HTTPS by default**, TLS 1.3 only, with a per-machine self-signed certificate; its SHA-256 fingerprint is printed at startup.
- **Agents never see secrets.** KodoKuru resolves `secret:<name>` itself when calling engines.
- File tools are sandboxed to the workspace `files/` folder: `..`, absolute paths and symlink escapes are refused.
- **File explorer** (side panel → Files, and a large window): browse, open, edit and save text files, upload (button, or drag and drop with folders), download (folders as .zip), new file or folder, rename/move, delete, with multi-select in the window. Two roots, each explained in the explorer: *Files* (the agent's working folder, `files/`, `/workspace` in VMs) and *Attachments* (files you give the agent to read, chat attachments included; it can't change them: `inputs/`, `/inputs` in VMs). The same path checks apply as for the agent's tools. Uploads stream to a temporary file and are renamed into place, so a broken upload never leaves half a file; there is no size limit. Saving an edit sends the file's timestamp and is refused if the file changed since it was opened (by the agent, say). Downloads of HTML, SVG and XML are forced to download with a sandboxing Content-Security-Policy, so a workspace file can never run as a page on KodoKuru's origin.
- **Attachments in the chat box**: drop files or folders anywhere on the chat, paste (screenshots too) or use the paperclip. They upload into the attachments (`inputs/`; a taken name gets " (2)"), show as chips with progress, and the message lists them as `/inputs/...` paths for the agent. Removing a chip before sending deletes the upload.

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
| Claude Code engine → Anthropic | Claude Code's own TLS (not KodoKuru's rustls) | Claude Code 2.1.341 offers and negotiates **X25519MLKEM768** when the server supports it (tested against KodoKuru's own PQ server). Whether Anthropic's API servers choose it could not be checked from the build environment. |
| Claude Code ↔ KodoKuru tools | Unix socket in the home's `run/` folder (mode 0600), one-time token per run | Local only: never on the network. |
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

`engines.toml` lists every engine. It is edited from Settings → Engines:
- an **Add engine** form for your own server, Claude (subscription), Claude (API key) or another API provider;
- edit, make default and remove on each engine.

**Thinking level.** Each engine can set `reasoning_effort`. A workspace can override it for its agents (`thinking`: minimal, low, medium, high, xhigh, max) from the row under the chat box or its Workspace settings. It applies from the next model call, for the agent and its helpers; reviewers and compaction keep their engines' settings. Each backend gets the nearest level it has: Claude Code has no minimal (→ low), and Codex and OpenAI-compatible servers stop at high (xhigh and max → high). For OpenAI-compatible servers it's sent as `reasoning_effort`, which servers that don't support it may ignore.

**Choosing a model.** Once a server address is filled in (and a key, if it needs one), the form asks the server for its models (`POST /engines/models`, admin only; `GET <address>/models` with the typed key or, when editing, the stored one) and offers them in a list with each one's context size where the server reports it. "Type a name instead" is always there; if the server can't be reached, the form says why and the field stays a text box.

Form changes go through `toml_edit`, so comments and hand-written keys stay. Keys typed in the form go to the vault, never into the file. Each workspace picks its agent, helper and reviewer engines from dropdowns, and its agent engine already at creation. The raw file stays editable under *Advanced*, for every option and for voice and image engines.

 **Chat** engines are an agent's brain; other kinds (TTS, image) are capabilities the agent can use through the `media` tools once a skill unlocks them. Each engine has `max_concurrent`, and the scheduler holds one inference slot per request. With one slot (one Mac running oMLX), agents take turns, request by request.

**Speeds.** While a reply streams, KodoKuru notes when each part (thinking, reply, tool calls) starts and ends and how long it is. Under each turn the chat shows tokens, time and tokens/s for each part, the prompt's size and processing time (time to the first token, with prefill tokens/s), and the total. The server's completion count is shared out between the parts by length (marked `~`); when it reports none, ~4 characters per token. Spans shorter than 250 ms show no speed.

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
- context window: the configured `context_window`, or the server's own figure from `/models` (`max_model_len`, `context_length`, …) when that is smaller. With none configured, the server's figure is used however large (a 1,048,576-token model gets its full context), and 32,768 only when the server reports nothing; Settings → Engines says which;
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

## Claude Code engine

An engine with `backend = "claude_code"` runs the official, unmodified **Claude Code** CLI (`claude`) for the agent, instead of KodoKuru calling a model itself. The point is to use your own Claude subscription (Claude Code draws from the plan's usage limits) or an Anthropic API key, with KodoKuru still owning the project: workspace, VMs, permissions, ledger, checkpoints and verification. It is opt-in per engine. The built-in loop stays the default, and both can be mixed: Claude as the agent, local models as helpers.

```toml
[[engine]]
id = "claude"
backend = "claude_code"
model = "opus"              # optional: alias or full name (--model)
reasoning_effort = "high"   # optional: low | medium | high | xhigh | max (--effort)
# api_key = "secret:anthropic"   # optional: an API key instead of the subscription sign-in
# base_url = "https://…"         # optional: ANTHROPIC_BASE_URL (gateway)
# command = "/path/to/claude"    # optional: default is `claude` on PATH
```

Sampling settings (`temperature`, `extra`) are refused for this backend rather than silently ignored: Claude Code doesn't take them.

### Division of labour

- **Claude Code runs the agent loop**, including model calls, its own context compaction and its own subagents. KodoKuru sends it the agent's new messages and records its stream as ordinary assistant and tool events, so the chat, history, checkpoints, rewind and the Inference panel work unchanged. Each agent keeps one Claude Code session (`--resume`). A conversation rewind, or switching engines, starts a new session, which is given the visible conversation so far.
- **KodoKuru's tools reach Claude Code over MCP.** Claude Code starts `kodokuru mcp-bridge` (from KodoKuru's binary) as a stdio MCP server inside the sandbox. The bridge relays to the daemon's Unix socket after sending the run's one-time token, which identifies the workspace, agent and run.

  Claude Code gets these KodoKuru tools:
  - `run_command` (in the workspace's VMs);
  - `delegate`;
  - the checklist, ledger, `submit_plan` and VM proposals;
  - task board, state, media, and saving skills.

  KodoKuru's file tools are left out, because Claude Code's own Read, Write, Edit, Glob and Grep do the same inside the sandbox. Tool calls run through `execute_tool`, the same path as KodoKuru's own loop, so approvals, plan-first, read-only and output caps all apply.
- **KodoKuru's checks still decide when a reply is final.** New messages, open checklist items and verification work as for the built-in loop, through one shared function (`gate_final`):
  - a self-check is a turn in Claude's session;
  - a review is a fresh read-only helper, on `reviewer_engine` or the agent's engine.
- **Orchestration.** `helper_engine` (workspace setting) chooses the engine for delegated helpers. With Claude as the agent and a local engine there, Claude plans and checks while local models do the delegated work, at no cost to the Claude quota. Claude Code's own subagents (Task) still work and use the quota.

### Sandbox

Claude Code runs under **bubblewrap** (`bwrap`; `kodokuru doctor --fix` installs it). The run is refused if bubblewrap is missing; there is no unsandboxed fallback.

The root is an empty tmpfs. Only these are mounted:
- system folders (`/usr`, `/etc`, `/opt`, `/lib*`, …), read-only;
- the Claude Code program itself, if installed elsewhere, read-only;
- the workspace files at `/workspace`, read-only for read-only agents;
- `/inputs`, read-only;
- `/outputs`;
- Claude Code's config folder from the home (`claude-code/`, holding its sign-in), with this workspace's transcript folder mounted over its `projects/`;
- the workspace's skills, as a Claude Code plugin;
- the bridge program and socket.

The vault, other workspaces, VM disks, the rest of the home and the user's home folder are not visible. Other isolation:
- PID, IPC and UTS namespaces are separate;
- all capabilities are dropped;
- the sandbox dies with KodoKuru.

The network is shared, because Claude Code has to reach Anthropic.

Claude Code itself runs with:
- `--restricted`: no shell or code-running tools, file tools confined to the working folders, user and project settings ignored;
- `--strict-mcp-config`: only KodoKuru's MCP server;
- an explicit `--tools` list, without Bash, Claude's task list or questions to the user;
- KodoKuru as its `--permission-prompt-tool`.

The permission gate allows reads, search and skills. Edits are allowed only under `/workspace` and `/outputs`, and only while no restriction applies (plan-first before approval, read-only agents). `WebFetch` follows `command_policy`: with *ask*, the user approves each URL. Anything unknown is refused.

The environment is cleared: only PATH, HOME, the config folder, proxy settings and an optional API key are set. Telemetry and other non-essential traffic are off, as is self-update inside the sandbox.

Commits and PRs stay the user's: KodoKuru sets Claude Code's attribution settings to empty, and its prompt forbids AI attribution lines.

### Sign-in, limits and terms

- **Install** (Settings → Engines → Claude Code → Install; nothing is installed until then). Anthropic publishes the native `claude` program per platform as an npm package (`@anthropic-ai/claude-code-linux-x64`, …). KodoKuru:
  1. downloads that package from the npm registry over TLS, with no npm or Node.js involved;
  2. checks the SHA-512 the registry publishes for it;
  3. unpacks only the program into `<home>/tools/claude-code/<version>/`;
  4. checks that it runs and reports that version;
  5. switches `current` to it, keeping the previous version.

  The install moves with the home folder. An engine's `command`, or a `claude` on PATH, is used if there's no managed copy. Update is the same button.
- **Subscription sign-in** (Settings → Engines → Claude Code → Sign in). KodoKuru runs the official `claude auth login` with its config folder (`<home>/claude-code/`, so the sign-in moves with the home). It shows the sign-in link the program prints, and passes the code the user pastes back to the program's input. The program exchanges the code with Anthropic and stores the credentials. KodoKuru never stores or logs the code, and doesn't put it or the link in error messages. Settings shows only the version, whether it is signed in, and the plan type. `kodokuru claude login|status|logout` does the same from a terminal.
- **API key:** entered in the engine form, stored in the vault as `engine-<id>` and referenced from `engines.toml`. It is passed from the vault to the sandboxed process only.
- **Usage limits.** When the plan's limit is reached (Claude Code's `rate_limit_event`), the run waits until the reported reset time and continues the same session. It pauses instead if `engine_wait_minutes` is shorter. Usage warnings appear as notices, and API retries show as *waiting for engine*.
- **Terms.** This is the use Anthropic's terms describe: the unmodified Claude Code binary, signed in by its owner through Anthropic's flow, for their own individual use. KodoKuru doesn't extract or reuse tokens, doesn't offer Claude to anyone else, and doesn't present itself as Claude Code. Subscription limits assume ordinary individual use; many unattended agents in parallel is the user's call to make.
- **Data.** Whatever Claude reads (workspace files, command output, delegated reports) is sent to Anthropic. Choosing this engine for a workspace is that decision; local engines keep everything on your hardware.

### What differs from the built-in loop

- No sampling or output-limit control, and no KodoKuru compaction: Claude Code manages its own context.
- The Inference panel shows the engine, session, sandbox, KodoKuru's prompt addition, the per-turn context and the MCP tools. Its runs table has one row per Claude Code run, with the reported tokens.
- `max_concurrent` doesn't limit Claude Code runs. The plan's limits do, and holding a slot across a whole run could deadlock a run that delegates.
- Single model calls (eval judges) need an OpenAI-compatible engine.

### Tested

These tests run the real `claude` 2.1.341, offline, against a fake Anthropic API with a dummy key (`crates/kodokuru/tests/claude_e2e.rs`; skipped where `claude` or `bwrap` is missing):
- native writes land in the workspace, and writes to `/inputs` are refused;
- the ledger, checklist and `delegate` (to a local OpenAI-compatible helper engine) work over MCP;
- the self-check runs as a session turn;
- a follow-up resumes the same session with its history;
- plan-first blocks Claude's edits until the plan is approved, then allows them in the same session;
- the engine status reports the sign-in method;
- the request Claude Code sends has KodoKuru's prompt addition and no shell tool.

Unit tests cover the stream parser (including subagent messages, block merging and tool calls recorded before they run), the classification of usage limits, sign-in and failures, the command line, and the sandbox mounts. A headless-browser run against the same fakes checked the chat, the Inference panel and the engine status.

Setup from the web interface is tested too:
- the managed install against the real npm registry (download, SHA-512 check, unpack, version check, no-op reinstall; an ignored test, since it downloads ~100 MB);
- the sign-in relay with the real `claude auth login` in a throwaway home: the link is shown, the code is passed on, and a failure is reported without echoing the code;
- engine add, edit and remove keep comments and hand-written keys, and refuse invalid input without writing;
- a browser run: add a local, a Claude-subscription and a Claude-API-key engine through the form, install Claude Code from the button, start the sign-in, create a workspace with Claude as its engine, and set a local helper engine.

**Not verified:**
- **Completing a subscription sign-in, and real usage-limit messages:** they need a real Claude account. Parsing follows the Agent SDK's documented `rate_limit_event`, plus the classic `usage limit reached|<epoch>` text.
- **Real-model behaviour:** for example, how well Claude follows the orchestration guidance.
- **Bubblewrap as a non-root user** on Ubuntu 24.04+ (AppArmor's user-namespace restriction; Ubuntu's bwrap profile allows it). The tests ran as root.

## Codex engine (ChatGPT plan)

`backend = "codex"` runs OpenAI's official Codex program (`codex exec --json`) as an agent, the same way as Claude Code: KodoKuru keeps the event log, tools, approvals, checkpoints, verification and sessions; Codex runs the turns.

- **Install** (Settings → Engines → ChatGPT): OpenAI publishes the native program in the npm package `@openai/codex`, version `<version>-linux-x64` (or `-arm64`). KodoKuru downloads it from the npm registry, checks the SHA-512 the registry publishes, unpacks only `vendor/<target>/bin/codex` into `<home>/tools/codex/<version>/`, checks that it reports that version, and switches `current`. About 150 MB to download.
- **Sign-in**: `codex login --device-auth` prints a link and a one-time code. The UI shows both; the user opens the link on any device, signs in to ChatGPT and enters the code, and the program finishes by itself (the page polls). Credentials stay in Codex's folder, `<home>/codex/` (so they move with the home); KodoKuru never reads them. Device codes must be allowed in the ChatGPT account's security settings; if they're off, Codex would fall back to a browser callback on the KodoKuru machine, so KodoKuru stops and says how to turn them on. With `api_key` set, the key from the vault is passed as `CODEX_API_KEY` instead.
- **Sandbox**: bubblewrap as for Claude Code, but the workspace's files are **read-only** to Codex, and its shell is off (`-c features.shell_tool=false`, `features.unified_exec=false`). So every read, change and command goes through KodoKuru's tools over MCP (the full set, file tools included), where checkpoints, plan-first, read-only agents, approvals and VM-only commands apply. Codex's own approvals and sandbox are off (`--dangerously-bypass-approvals-and-sandbox`) because bubblewrap and KodoKuru's rules replace them. `<home>/codex` is mounted with this workspace's own `codex/sessions/` over its `sessions/`, so workspaces never see each other's sessions.
- **Turns**: the prompt goes on stdin; later turns use `codex exec … resume <thread_id> -`. KodoKuru's instructions are passed as `developer_instructions`. The JSON events map onto KodoKuru's: `reasoning` and `agent_message` items become the assistant turn, `mcp_tool_call` (and any `command_execution`, `file_change`, `web_search`, `todo_list`) items become tool calls and results, `turn.completed` carries the token usage.
- **Usage limits**: Codex runs with `TZ=UTC`, so the reset time in its "You've hit your usage limit … try again at 3:45 PM" message reads back exactly; the run waits until then (within the workspace's engine wait limit) and continues. Sign-in errors pause the run with a pointer to Settings.
- **Tested**: unit tests cover the event mapping, usage-limit and sign-in classification, the command line (TOML quoting, options before `resume`), the sandbox mounts and the device-code prompt; the UI steps were checked with the Codex API faked in the browser. It has not been run against a real ChatGPT account in development.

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

Only `pass` from a reviewer is shown as **Verified**. Everything else is shown as what it is: a self-check pass reads "Self-assessed: complete (not independently verified)", and a failed or impossible review is never shown as success.

**Reviewers and helpers are confined by KodoKuru, not by instructions.**
- A reviewer is a *read-only* helper, and any helper it starts inherits that.
- For a read-only agent, tools that change things are refused before they run (`Tool::changes_things`).
- Its `run_command` runs with `/workspace` and `/inputs` re-mounted read-only in a private mount namespace, as the unprivileged user with `no_new_privs`, so `sudo` can't undo it (`kk_env::confine`, tested against the real kernel). The VM's own disk (`/tmp`, home, `local_dirs`) stays writable, so the reviewer can build and run tests there.
- Read-only helpers run in parallel. Helpers that may change files run one at a time, so their edits can't interleave, and every change keeps its provenance in the event log.

**Budgets** (all per workspace, in its Workspace settings: right-click it in the sidebar):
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

Before every agent run KodoKuru takes a checkpoint of the workspace `files/` (`auto_checkpoints`).
- Checkpoints are content-addressed: unchanged files cost nothing, and files over 256 MiB are listed as skipped.
- They record the event sequence number at that moment.
- The newest `keep_checkpoints` (30) automatic ones are kept.

**Edit or remove a message.** Each of your messages to the agent has a menu (hover for ⋯, or right-click): *Edit* or *Remove*. Either one shows a warning first, because it rewinds the workspace to just before that message and can't be undone (`POST /workspaces/{id}/messages/{seq}/rewind` with `action` `edit` or `remove`):
1. stops the agent if it is running;
2. restores the files from the first checkpoint taken after the message (the one taken when the agent started on it), removing files created since; with none, the files are left as they are;
3. emits a `Rewind` event that takes the message and everything after it out of the conversation: hidden from the agent's context and not shown in the chat (the events stay in the event log);
4. for *Edit*, sends the edited text as a new message.

No undo point is kept. External agent programs (Claude Code, Codex) start a fresh session that is given the visible conversation. VM disks are not part of checkpoints.

The older checkpoint API (`/workspaces/{id}/checkpoints`, rewind to a checkpoint with an undo point) is still there for scripts; the UI no longer has a History panel.

## What's happening, and how long it took

**Activity.** Under the conversation, while the agent runs, KodoKuru says what it is doing and for how long:
- **Queued for <engine>** (highlighted): every slot of the engine is in use (`max_concurrent`, "Requests at a time"). The run state is `waiting_engine` with `queued: true`, and the reason gives how many requests it is busy with. It starts by itself when a slot frees up.
- **Waiting for <engine>**: the engine is offline or at a usage limit; KodoKuru retries.
- **Reading the prompt**: the request was sent and the first token hasn't arrived yet (prefill).
- **Running `<tool>`**, with the command or path.
- **Waiting for helpers**, with each helper's own state.

The sidebar shows the same under each workspace's name (`status` in `GET /workspaces`): *Working* (with the number of agents if more than one), *Queued for <engine>*, *Waiting for <engine>*, *Needs your approval*, *Paused*, or *Stopped: error*. A main agent that is only waiting for its helpers takes their state. The list refreshes as soon as a run state or approval changes in any workspace. `kodokuru status` reports queued agents too.

**Waits in the conversation.** Every finished wait shows as a line where it happened, between the tool call and the reply it held up. It gives how long it lasted and why: *Waited 14 s queued for slowy: busy with 1 other request*, *for your approval*, *for local: offline*, *while KodoKuru restarted*, *while stopped, until you continued*. A wait that's still going shows in the activity box instead.

**Time taken.** When a run ends with a final reply, KodoKuru adds a "Time taken" summary under it (`TimeTaken` event; `kk_agent::timing`). It's measured from the event log, not by the model:
- start and end times, in the viewer's time zone;
- the **total is wall-clock time**, waits included, split into:
  - **Working**, by phase. With a checklist, each item runs from when it was started (or the previous item finished) to when it was completed, plus "Getting started" and "Final checks and reply" when those took 30 s or more. Without one, the phases are model time and tools and helpers. Waits inside a phase are taken out of it, and anything left over is "Other".
  - **Waiting**, by kind: your approval, queued for a busy engine, waiting for an offline engine (or a usage limit), KodoKuru restarting, stopped or paused until you continued.

Working and waiting add up to the total. The kinds come from the agents' run states. A main agent that's only waiting for its helpers takes their state. KodoKuru records a `Shutdown` marker for agents that were mid-run when it stopped, so the downtime and the wait to be unlocked count as waiting, not working.

Workspace setting `time_summary`: `long` (default: 2 min or more, a checklist of two or more items, or eight or more tool calls), `always` or `off`.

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

**Export** (Settings → Export; the old per-workspace "Download diagnostics" is its *Diagnostics only* preset). One .zip, with what you choose:
- always: versions, engines (without keys), engine health, `README.md` saying what's inside;
- *Model-call record* (timings, engines, tokens, errors; no text);
- *Conversations*: per workspace a readable `transcript.md` (every agent, rewound parts marked) and raw `events.jsonl`; optionally the models' *thinking* and *tool results* (cut at 20 kB each; they can quote file contents);
- *Prompts* (profiles, each workspace's extra instructions), *Skills* (library and workspace), *Ledger, tasks and checklists*, *Evals*;
- *Saved request bodies* (off by default).

Workspaces: all you can see, or chosen ones. Members export only their own workspaces, and never the profiles, library or evals. Never included: workspace files, attachments (`inputs/`), command outputs, checkpoints, VM disks, the vault and API keys; every secret value in the vault is replaced by `«secret:NAME»` wherever it appears in the text. `GET /export?ws=…&inc=…` builds it in a temporary file and streams it. KodoKuru sends no telemetry anywhere.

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

**Starting and stopping, in the UI.** Start, Stop and Rebuild each ask first, in a dialog that says what happens (the first start builds the VM; stopping cuts off running commands; rebuilding deletes the VM). While a VM starts, its card shows a progress bar with the current step (preparing, downloading the image, creating, booting, connecting with "check N of M", running setup, finishing), read from Lima's log lines; stopping shows a moving bar. The raw log is under a collapsed *Log* section.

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

- `kodokuru.sh` (repo root) is the launcher for source checkouts. When KodoKuru isn't running, it:
  1. checks for an update with `git fetch`, lists the new commits and asks before pulling. Without a terminal, or on "no", it starts the current version and says how to update. Updating is always deliberate: `--update`, or "yes" here. After a pull it re-execs itself if the launcher changed;
  2. installs system packages via sudo/apt (build tools, QEMU, ssh, SFTP server, bubblewrap);
  3. handles the `kvm` group, re-running under `sg kvm`;
  4. installs Rust via rustup and Node 22 into the cache (SHA-256 verified) when missing;
  5. rebuilds the web UI and binary when sources changed;
  6. starts it.

  **When it is already running, a plain run asks before changing anything.** It prints `kodokuru status` (the instance, what is in progress, whether a newer build is waiting), then asks "restart now?" and, only if `git fetch` finds new commits, "update?" (worded "update first?" after a yes to restarting). Both default to no. The answers map onto the flags below and run through the same code; they are also passed on if the update replaces the launcher and it re-executes itself. No to both changes nothing. With no terminal on stdin and stderr, nothing is asked or changed: the binary's `start` prints the report and the flags. The flags:
  - `--update`: pull and build only; the running instance keeps the old program.
  - `--force-restart`: `kodokuru restart`, optionally combined with `--update`.

  Those two flags belong to the script and are consumed. Every other option goes to the binary unchanged; `--no-update` and `--no-doctor` are global flags of the binary that the script also honours.
- **Activity report.** The server writes `run/activity.json` (0600), rewritten on every change and every 30 s:
  - agents that are working, or waiting for an engine, approval or login, or paused, with the engine each uses;
  - whether the vault is locked;
  - eval runs, the VM check and Claude Code installs.

  `start`, `status` and `restart` read it, so the command line can say what a restart would interrupt without logging in. Agents marked running while the vault is locked are reported as waiting for login, since nothing runs until then. A **newer build** is detected from `/proc/<pid>/exe`: the replaced program shows as deleted, or the file is newer than the process.
- `kodokuru restart` lists what it interrupts, stops cleanly (SIGTERM: runs pause and VMs shut down, with SIGKILL after 4 minutes) and starts again on the same bind address, port and TLS setting (kept in `run/info.json`).
- `kodokuru start` runs the update check, then the prerequisite check (interactive prompts need a terminal), then re-launches itself detached (`setsid`) and waits until the port answers. `--foreground` is for development and systemd.
- **Signed updates.** Releases carry a `release-manifest.json` listing each archive's version, size and SHA-256, plus `release-manifest.sig.json` with an **Ed25519 and an ML-DSA-65 signature** (FIPS 204, via aws-lc-rs). An update is installed only if:
  - **both** signatures verify against a key built into the running binary (`assets/release-keys.json`), or one added by an earlier signed manifest;
  - the version is newer than both the running one and the newest ever accepted (rollback protection, kept in `home/update-state.json`);
  - the downloaded archive matches the manifest exactly.

  GitHub is only the transport. Manifests can add and revoke keys (rotation). Installing is always deliberate: `kodokuru start` only checks, says that an update exists and asks "Update now? [y/N]", and never installs without a terminal; `kodokuru update` installs. The binary is swapped atomically (previous kept as `kodokuru.prev`) and KodoKuru re-execs.

  Until the first release key is configured, builds trust no keys and never self-update from downloads. Source checkouts update with `git pull` in `kodokuru.sh`, which trusts the git remote (see Intentional limits). Maintainer steps are in [RELEASING.md](RELEASING.md).
- SIGTERM/SIGINT pause runs without marking them stopped, so they resume next start, then stop the workspace VMs cleanly.

## Web UI

React + TypeScript, built by Vite and embedded in the binary (`rust-embed`). It's a thin client: REST for actions and state, plus one WebSocket carrying events, streamed deltas, VM logs, engine health and lock changes. It catches up with `events?after=seq` after reconnecting. Light and dark themes follow the system.

UI conventions (every screen follows them):
- **Workflow order.** When one action depends on another, the later one doesn't appear until the earlier one is done. Example: a new Claude engine shows "Install Claude Code" first; signing in appears once it is installed, and the name, model and **Add engine** appear once it is signed in, or after "sign in later". A numbered step strip shows where you are. The next action is the primary (filled) button.
- **Spacing and sizing.** Buttons in a column keep their natural width (only `.btn.wide` spans it). Groups of buttons go in `.row-actions` or `.actions-row`. Text areas fill their container. Check-box labels are block-level.
- **Narrow screens.** Below 860 px, the workspace list and the side panel open as overlays.
- **The chat box.** The message box has Send (and Stop while running). The row under it has **+** (attach) on the left. On the right are quick pickers for this workspace: the agent's **engine** (shown by model name), the **thinking** level and the way of working (**Auto** or **Plan first**). Each opens a menu with the current choice checked. A change saves the workspace settings and applies from the next model call. An agent with an engine of its own shows it but can't switch here.
- **No browser pop-ups.** Questions and confirmations use the app's own dialog (`confirmDialog` in `components/Dialog.tsx`), never `alert`, `confirm` or `prompt`. Destructive actions have a red button and say what is lost; Escape or a click outside cancels.

**Attachments from the agent.** `attach_file` (main agent only) shows a file or folder of the workspace files as a card in the conversation: name, path, size, optional caption, an image preview for pictures, **Open** (the file window at that file) and **Download** (a folder as .zip). The card points at the live file, not a copy. The system prompt tells agents to attach the results the user asked for before the final report, not scratch files.

## Status

Built and tested (124 automated tests, plus browser runs against a mock engine):
- **File explorer** (the real HTTP API, `kk-server/tests/files.rs`): upload into new folders, no silent overwrite, stale saves refused, binary detection, mkdir/rename/delete, moving a folder into itself refused, the top folder and paths outside it refused, the inputs root, folder downloads as .zip, HTML forced to download, and members locked out of others' files.
- **Users and roles** (the real HTTP API, `kk-server/tests/users.rs`): members can't reach secrets, users, evals, Claude Code, Codex or engine changes; see only shared engines, without configuration; see only their own workspaces, and every route into someone else's answers "not found"; can't pick unshared engines at creation or in settings; can't unlock after a restart (tested with a second server on the same home). Admins see everything and reassign workspaces. Password changes and resets end other sessions; removing a user ends theirs; admins can't remove or demote themselves. Vault tests cover version-1 migration, promotion and demotion, and the always-an-unlocking-admin rule.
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
  - editing a message rewinds files and conversation to just before it (only your own messages; no undo point);
  - `attach_file` adds a card for a workspace file, and refuses `/inputs` and missing paths;
  - the export has what was chosen and never workspace files or secret values (scrubbed), and a member's export holds only their own workspaces (`kk-server/tests/export.rs`);
  - the time-taken summary follows its setting and lands under the final reply; its total includes waits (approval, queue, restart, helpers' waits), which are listed by kind and taken out of the phases (`timing` unit tests);
  - the workspace thinking level reaches the model call, mapped per backend; its phases (checklist, approvals not counted, model/tools/engine waits) have unit tests;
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
  - the Inference panel, and editing and removing a message (light, dark and narrow);
  - two workspaces on a one-slot engine: the second shows *Queued* in the chat and the sidebar, then a time summary;
  - attachment cards (file, image preview, folder) and opening one in the file window; the engine form's model list and its error; Settings → Export; a starting VM's progress bar, its collapsed log and the Stop confirmation (VM state and log injected into the page).

Claude Code engine: see "Claude Code engine → Tested" above for what was run against the real CLI, and what was not.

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

Also not built yet: macOS hosts.

## Roadmap

1. First real runs against oMLX; tune profiles, skills and verification with real models, using the evals.
2. Lima VM boot on the Proxmox guest; run the VM evals there.
3. Attachments and file editing in the UI; diff views for edits.
4. MCP client so agents can use existing tool servers.
5. Channels and visibility rules for games (player-visible table vs. GM-private notes).
6. Automatic skill suggestions from eval failures and repeated corrections.
7. Optional per-workspace encryption at rest; signed git tags for source updates.
