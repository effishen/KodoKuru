# KodoKuru

A local LLM harness written in Rust. You talk to **one agent per workspace**. It loads skills when a task needs them, hands self-contained jobs to fresh-context helpers when that genuinely helps, and can have an independent reviewer check its work before it reports back. Its conversation, tool calls, helper transcripts and checklist are visible in a web UI modelled on the Claude interface.

Each **workspace** is an isolated, portable folder with its own agent, skills, files, VM environments and history. Use it for software projects, reverse engineering, an LLM-run game, or anything else: templates choose the skills, verification mode and environments.

- **Works like a careful engineer.** Agents plan with a checklist, work one step at a time, verify each step with tools, and their reply is checked before it counts as done: a self-check, or an independent reviewer (optionally on another model) that didn't see how the work was done. Only a reviewer's pass is shown as *Verified*; a failed, unclear or impossible review says so.
- **Your model, as configured.** Temperature, reasoning and extra parameters reach the server unchanged. Context and output limits are read from the server where it reports them, shown, and adjustable. A reply cut off by the output limit is never taken as done, and its unfinished tool calls never run. Slow prefill gets its own timeout.
- **You stay in control.** Optional *plan first* mode: the agent investigates, proposes a plan you can edit, and can't change anything until you approve (enforced by KodoKuru, not the prompt). Every budget is a setting. The Inference panel shows the exact prompt, tools, limits and every model call.
- **Results come to you.** Agents attach the files you asked for to the conversation, to preview, open or download.
- **Export for review.** Settings → Export makes one .zip of what you choose (conversations, prompts, skills, ledger, model-call record…) to share for review or with a bug report; never your files or secrets.
- **You can see what it's doing.** Each workspace in the sidebar says whether it is working, queued for a busy engine, waiting for an engine or needs your approval; the chat says the same in more detail, with how long it has been. Waits (for an engine, your approval, a restart) show where they happened, and long runs end with a "time taken" summary measured by KodoKuru: the total, split into working and waiting.
- **Choose how hard it thinks** per workspace, right in the chat box, without adding another engine.
- **Durable memory and undo.** A ledger of requirements, decisions, known failures and regression tests survives compaction and goes to reviewers. Files are checkpointed before every run, so you can edit or remove any of your messages (hover or right-click it): the conversation and the files go back to just before it.
- **Skills, loaded on demand.** Only skill descriptions sit in the prompt; the agent loads a skill's instructions (and the tools it unlocks) when it needs them, and can write new skills. A skills report flags unused, oversized, overlapping or untested skills.
- **Helpers for the right jobs.** Independent checks, context-heavy exploration and parallel subtasks go to short-lived helpers with a fresh context; several run at once.
- **Evals.** Small end-to-end test tasks, including real build-and-test tasks in disposable VMs, run several times each in throwaway workspaces, to see whether an engine, prompt profile, verification mode or skill edit actually helps on your hardware. Skill edits are promoted to the library only if they score at least as well as the previous version.
- **Any OpenAI-compatible engine** (oMLX, llama.cpp, vLLM, Ollama…), plus text-to-speech and image engines as tools.
- **Claude, with your own subscription.** A `claude_code` engine runs the official Claude Code program as the workspace's agent, sandboxed to that workspace. KodoKuru's tools reach it over MCP: commands in the workspace's VMs, the ledger, plans and approvals. Hand delegated work to local models with a *helper engine*, so Claude orchestrates while your hardware does the rest. Install and sign in from Settings → Engines (Anthropic's own sign-in); usage counts against your plan, and when a limit is reached the agent waits for the reset.
- **ChatGPT, with your own plan.** A `codex` engine does the same with OpenAI's official Codex program: install it and sign in with ChatGPT from Settings → Engines (a link and a one-time code you enter on any device). Codex gets no shell of its own and a read-only view of the files, so everything it reads, changes and runs goes through KodoKuru's tools.
- **Survives restarts and outages.** Agent work resumes after a restart, waits while an engine is offline, and compacts long conversations in stages (old tool output first, then a structured summary) without losing the originals, which the agent can recall.
- **Work happens in the workspace's own VMs.** While designing, the agent proposes the VMs the work needs; you edit or approve them, KodoKuru creates them (with Lima), and from then on commands run only inside them. Workspace files are shared into the VMs at `/workspace` (and read-only inputs at `/inputs`), never copied. VMs set to no network really have none (an egress firewall the agent can't lift).
- **Files.** A file explorer for each workspace: upload (drag and drop, folders too), download (folders as .zip), edit, rename, move and delete. Drop or paste files into the chat box to hand them to the agent.
- **Users and roles.** Admins see and manage everything, including every user's workspaces and chats. Members see only their own workspaces, use only the engines an admin shares with them, and their workspaces run commands only inside their own VMs. An admin's password unlocks KodoKuru and decrypts your secrets, Proton-style, with a recovery key; a member's password can't decrypt anything.
- **Post-quantum where possible.** The web UI and all outbound HTTPS use TLS 1.3 with the hybrid ML-KEM key exchange (X25519MLKEM768); the vault uses 256-bit symmetric keys; release updates must carry both an Ed25519 and an ML-DSA-65 signature. Settings → Security shows what your connection actually got. Workspace data isn't encrypted by KodoKuru: put the home folder on an encrypted disk (see [the assessment](docs/DESIGN.md#at-rest-protection-assessment)).
- **Portable.** Everything, VM disks included, lives in the home folder. Stop KodoKuru (it shuts the VMs down) and copy the folder to another Ubuntu machine.

## Quick start (Linux)

```sh
git clone https://github.com/effishen/KodoKuru.git
cd KodoKuru
./kodokuru.sh            # same as ./kodokuru.sh start
```

`kodokuru.sh` is the only thing you run, the first time and every time after. When KodoKuru isn't running yet, it prepares everything and starts it. Before handing over to the `kodokuru` binary it:

1. checks for an update (`git fetch`). If there is one, it lists the new commits and asks **Update now? [y/N]**. It never updates unasked: without a terminal to ask in, or when you answer no, it starts the version you have and tells you to run `./kodokuru.sh --update`;
2. installs missing system packages through `sudo apt-get`: build tools, git and curl, bubblewrap (the sandbox for Claude engines), plus QEMU, `qemu-utils`, ssh and the SFTP server for VMs;
3. adds you to the `kvm` group if needed and re-runs itself under that group, so you don't have to log out;
4. installs Rust (rustup, your user only) and Node 22 (verified download into the cache) if they're missing or too old;
5. rebuilds the web UI and the binary when the sources changed (the first build takes a few minutes; later starts take about a second).

The binary then installs Lima into the cache, runs the prerequisite check, and starts in the background.

**When KodoKuru is already running**, `./kodokuru.sh` first tells you:
- what is in progress: which workspace's agent is working, and on which engine; what is waiting for your approval, for an engine or for you to log in; and whether an eval run, the VM check or a Claude Code install is going;
- whether a newer build is waiting.

Then it asks two questions and does what you chose:
1. **Restart KodoKuru now?**
2. **Update?** Only asked when an update is available. With a restart, the update is pulled and built first, so the restart runs the new version. Without one, it is built and the running KodoKuru keeps going until you next restart.

Both default to no; answering no to both changes nothing. Without a terminal to ask on (in a script, say), it changes nothing and prints the flags instead. The same choices as flags, without questions:

```sh
./kodokuru.sh --update          # pull and build the newest version; the running KodoKuru keeps running
./kodokuru.sh --force-restart   # stop everything cleanly (agent work, VMs) and start again
./kodokuru.sh --update --force-restart   # both in one go
```

A restart first lists what it interrupts. It comes back on the same address, and agents carry on where they left off once you log in again. `./kodokuru.sh status` shows the same report without the hints.

All other arguments are passed to `kodokuru` unchanged, so `./kodokuru.sh stop`, `./kodokuru.sh logs -f` and `./kodokuru.sh start --foreground --port 8443` all work. Two options are also honoured by the launcher itself: `--no-update` (no git pull, no release check) and `--no-doctor` (no package installs or prerequisite checks). Put it on your PATH with `ln -s "$PWD/kodokuru.sh" ~/.local/bin/kodokuru`.

`start` prints the address (HTTPS with a self-signed certificate, port 7443) and, the first time, a **setup code**. Open the address, enter the code and create the first admin account. Save the recovery key it shows. The next page checks that VMs work on this machine: it boots a small throwaway VM (downloading Ubuntu once, about 600 MB) and tells you what to fix if it can't.

Then everything else happens in the web interface, in **Settings → Engines → Add engine**. Pick what kind of engine it is:

- **Your own model server** (oMLX, llama.cpp, vLLM, Ollama…): its address, for example `http://192.168.1.50:8000/v1`, and the model. Add an API key only if the server needs one. A plain `http://` address on your network is flagged **unencrypted**, because prompts and code cross the LAN readable. Serving it over HTTPS (for example behind a reverse proxy on the Mac) gets you TLS, post-quantum when the proxy supports ML-KEM.
- **Claude, your Claude subscription:** choose the model (Opus, Sonnet, Haiku or Claude Code's default). In the **Claude Code** box below the engines:
  1. **Install Claude Code.** KodoKuru downloads Anthropic's official program, checks its published checksum and keeps it inside the KodoKuru folder.
  2. **Sign in.** Open Anthropic's sign-in page, approve, and paste the code back. KodoKuru passes the code to the official program, which keeps the sign-in; KodoKuru doesn't store it.

  Usage counts against your plan, and when a limit is reached the agent waits for the reset.
- **Claude, Anthropic API key:** the same, billed per token. Paste the key and install Claude Code; no sign-in is needed.
- **Another API provider** (OpenAI, OpenRouter, any OpenAI-compatible service): the provider, the model and the API key.

API keys go straight into the encrypted vault; agents never see them. One engine is the **default**.

Each workspace chooses its own engines, when you create it or later in its Workspace settings (right-click the workspace in the sidebar):
- **Agent engine:** the model the workspace's agent runs on.
- **Helper engine:** where delegated work runs. With Claude as the agent and your local model here, Claude orchestrates while your hardware does the delegated work, without using your Claude quota.
- **Reviewer engine:** who checks finished work.

Claude Code runs sandboxed to its workspace, with no shell of its own: its commands go through KodoKuru into the workspace's VMs. Whatever it reads goes to Anthropic, so use local engines for anything that must stay on your hardware. Details are in [DESIGN.md](docs/DESIGN.md#claude-code-engine).

Every engine option (timeouts, context and output limits, reasoning settings, voice and image engines) is in **Advanced: edit engines.toml** on the same page. Form changes keep your comments in that file.

Create a workspace from a template and start talking to its agent.

## Commands

| Command | |
|---|---|
| `kodokuru start [--foreground] [--port N] [--no-tls]` | Start (in the background unless `--foreground`) |
| `kodokuru stop` / `restart` / `status` | Agent work resumes on the next start |
| `kodokuru logs [-f]` | Show or follow the log |
| `kodokuru doctor [--fix]` | Check and install VM prerequisites (KVM, QEMU, Lima…) |
| `kodokuru update` | Install the newest release now (also checked on every start) |
| `kodokuru claude login` / `status` / `logout` | The same as the Claude Code box in Settings → Engines, from a terminal |

Global options: `--home DIR` (default `$KODOKURU_HOME` or `~/.local/share/kodokuru`) and `--cache DIR` (default `~/.cache/kodokuru`).

## Where things live

- **App:** the `kodokuru` binary, including the web UI and built-in skills, templates and evals. Replace it any time.
- **Home:** settings, engines, encrypted vault, skill library, evals and workspaces. Each workspace folder holds its files, its read-only `inputs/` (Attachments in the UI), its history and its VMs' disks. To migrate, run `kodokuru stop` (VMs shut down cleanly), copy the home folder, and start KodoKuru on the new machine.
- **Cache:** the managed Lima, Ubuntu base images and other downloads. Safe to delete; it is filled again as needed.

## VMs on Proxmox

KodoKuru runs its VMs with Lima inside the KodoKuru machine, so a Proxmox guest needs **nested virtualization**. You only do this once.

**1. On the Proxmox host** (its shell, as root), check whether nesting is on:

```sh
cat /sys/module/kvm_intel/parameters/nested    # Intel CPU
cat /sys/module/kvm_amd/parameters/nested      # AMD CPU
```

`Y` or `1` means it's on; skip to step 2. If you see `N` or `0`:

```sh
echo "options kvm-intel nested=Y" > /etc/modprobe.d/kvm-intel.conf   # Intel
echo "options kvm-amd nested=1"   > /etc/modprobe.d/kvm-amd.conf     # AMD
```

Then shut down all VMs and reload the module (`modprobe -r kvm_intel && modprobe kvm_intel`, or `kvm_amd`), or simply reboot the host. Check again; it should say `Y`/`1`.

**2. Set the KodoKuru VM's CPU type to `host`.** In the web UI: select the VM → **Hardware** → **Processors** → **Edit** → **Type: host**. Or on the host: `qm set <vmid> --cpu host`. Then **shut the VM down and start it again** from Proxmox; a reboot from inside the guest doesn't apply hardware changes.

**3. Check inside the VM:**

```sh
grep -cE 'vmx|svm' /proc/cpuinfo   # more than 0
ls -l /dev/kvm                     # exists
```

Run KodoKuru as your normal user, not root: Lima refuses to run as root. `kodokuru.sh` handles the `kvm` group and packages.

## Development

```sh
./kodokuru.sh start --foreground --no-update   # build and run in the foreground
cargo test --workspace
cd web && npm run dev     # UI dev server proxying to https://127.0.0.1:7443
```

Release binaries (from a `v*` tag) don't need the launcher: they update themselves from GitHub releases and install Lima on start. In a source checkout run through `kodokuru.sh`, git pull is the update mechanism.

See [docs/DESIGN.md](docs/DESIGN.md) for the architecture and the decisions behind it.

## License

GPL-3.0-or-later.
