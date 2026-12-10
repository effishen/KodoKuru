# KodoKuru

A local LLM harness written in Rust. You talk to **one agent per workspace**. It loads skills when a task needs them, hands self-contained jobs to fresh-context helpers when that genuinely helps, and can have an independent reviewer check its work before it reports back. Its conversation, tool calls, helper transcripts and checklist are visible in a web UI modelled on the Claude interface.

Each **workspace** is an isolated, portable folder with its own agent, skills, files, VM environments and history. Use it for software projects, reverse engineering, an LLM-run game, or anything else: templates choose the skills, verification mode and environments.

- **Works like a careful engineer.** Agents plan with a checklist, work one step at a time, verify each step with tools, and their reply is checked before it counts as done: a self-check, or an independent reviewer (optionally on another model) that didn't see how the work was done. Only a reviewer's pass is shown as *Verified*; a failed, unclear or impossible review says so.
- **Your model, as configured.** Temperature, reasoning and extra parameters reach the server unchanged. Context and output limits are read from the server where it reports them, shown, and adjustable. A reply cut off by the output limit is never taken as done, and its unfinished tool calls never run. Slow prefill gets its own timeout.
- **You stay in control.** Optional *plan first* mode: the agent investigates, proposes a plan you can edit, and can't change anything until you approve (enforced by KodoKuru, not the prompt). Every budget is a setting. The Inference panel shows the exact prompt, tools, limits and every model call.
- **Durable memory and undo.** A ledger of requirements, decisions, known failures and regression tests survives compaction and goes to reviewers. Files are checkpointed before every run; rewind (and undo the rewind) from the History panel.
- **Skills, loaded on demand.** Only skill descriptions sit in the prompt; the agent loads a skill's instructions (and the tools it unlocks) when it needs them, and can write new skills. A skills report flags unused, oversized, overlapping or untested skills.
- **Helpers for the right jobs.** Independent checks, context-heavy exploration and parallel subtasks go to short-lived helpers with a fresh context; several run at once.
- **Evals.** Small end-to-end test tasks, including real build-and-test tasks in disposable VMs, run several times each in throwaway workspaces, to see whether an engine, prompt profile, verification mode or skill edit actually helps on your hardware. Skill edits are promoted to the library only if they score at least as well as the previous version.
- **Any OpenAI-compatible engine** (oMLX, llama.cpp, vLLM, Ollama…), plus text-to-speech and image engines as tools.
- **Claude, with your own subscription.** A `claude_code` engine runs the official Claude Code program as the workspace's agent, sandboxed to that workspace. KodoKuru's tools reach it over MCP: commands in the workspace's VMs, the ledger, plans and approvals. Hand delegated work to local models with a *helper engine*, so Claude orchestrates while your hardware does the rest. Sign in once with `kodokuru claude login` (Anthropic's own sign-in); usage counts against your plan, and when a limit is reached the agent waits for the reset.
- **Survives restarts and outages.** Agent work resumes after a restart, waits while an engine is offline, and compacts long conversations in stages (old tool output first, then a structured summary) without losing the originals, which the agent can recall.
- **Work happens in the workspace's own VMs.** While designing, the agent proposes the VMs the work needs; you edit or approve them, KodoKuru creates them (with Lima), and from then on commands run only inside them. Workspace files are shared into the VMs at `/workspace` (and read-only inputs at `/inputs`), never copied. VMs set to no network really have none (an egress firewall the agent can't lift).
- **One password** logs you in and decrypts your secrets, Proton-style, with a recovery key.
- **Post-quantum where possible.** The web UI and all outbound HTTPS use TLS 1.3 with the hybrid ML-KEM key exchange (X25519MLKEM768); the vault uses 256-bit symmetric keys; release updates must carry both an Ed25519 and an ML-DSA-65 signature. Settings → Security shows what your connection actually got. Workspace data isn't encrypted by KodoKuru: put the home folder on an encrypted disk (see [the assessment](docs/DESIGN.md#at-rest-protection-assessment)).
- **Portable.** Everything, VM disks included, lives in the home folder. Stop KodoKuru (it shuts the VMs down) and copy the folder to another Ubuntu machine.

## Quick start (Linux)

```sh
git clone https://github.com/effishen/KodoKuru.git
cd KodoKuru
./kodokuru.sh            # same as ./kodokuru.sh start
```

`kodokuru.sh` is the only thing you run, the first time and every time after. Before handing over to the `kodokuru` binary it:

1. updates the checkout (`git pull --ff-only`, skipped if you have local changes) and restarts itself if the launcher changed;
2. installs missing system packages through `sudo apt-get`: build tools, git and curl, plus QEMU, `qemu-utils`, ssh and the SFTP server for VMs;
3. adds you to the `kvm` group if needed and re-runs itself under that group, so you don't have to log out;
4. installs Rust (rustup, your user only) and Node 22 (verified download into the cache) if they're missing or too old;
5. rebuilds the web UI and the binary when the sources changed (the first build takes a few minutes; later starts take about a second).

The binary then installs Lima into the cache, runs the prerequisite check, and starts in the background.

All arguments are passed to `kodokuru` unchanged, so `./kodokuru.sh stop`, `./kodokuru.sh logs -f` and `./kodokuru.sh start --foreground --port 8443` all work. Two options are also honoured by the launcher itself: `--no-update` (no git pull, no release check) and `--no-doctor` (no package installs or prerequisite checks). Put it on your PATH with `ln -s "$PWD/kodokuru.sh" ~/.local/bin/kodokuru`.

`start` prints the address (HTTPS with a self-signed certificate, port 7443) and, the first time, a **setup code**. Open the address, enter the code and choose your password. Save the recovery key it shows. The next page checks that VMs work on this machine: it boots a small throwaway VM (downloading Ubuntu once, about 600 MB) and tells you what to fix if it can't.

Then in **Settings**:

1. **Secrets:** add your engine's API key, for example `omlx`.
2. **Engines:** describe your model server, for example oMLX on a Mac:

   ```toml
   default_chat = "omlx"

   [[engine]]
   id = "omlx"
   kind = "chat"
   base_url = "http://192.168.1.50:8000/v1"
   model = "Qwen3-Coder-30B-A3B-Instruct-4bit"
   api_key = "secret:omlx"
   context_window = 65536
   max_concurrent = 1
   notes = "Local coding model on the Mac. Good tool use."
   # Optional, all shown with their effect in Settings → Engines and the Inference panel:
   # max_output_tokens = 8192            # per reply; a reply that hits it is continued, never accepted
   # context_headroom = 0.05             # margin for token-estimate error
   # first_token_timeout_secs = 1800     # long prompts on local hardware take a while to read
   # idle_timeout_secs = 300             # max gap between tokens once generating
   # reasoning_history = "tool_loop"     # for models that need their reasoning back between tool calls
   # temperature = 0.7                   # omitted = the server's default
   # extra = { top_k = 20 }              # passed through as is (fields KodoKuru owns are refused)
   ```

   A plain `http://` address on your network is flagged **unencrypted**: prompts and code cross the LAN readable. Serving oMLX over HTTPS (for example behind a reverse proxy on the Mac) gets you TLS, post-quantum when the proxy supports ML-KEM.

3. **Optional: Claude as an engine.** Install [Claude Code](https://code.claude.com) on the KodoKuru machine, run `kodokuru claude login` there once, and add:

   ```toml
   [[engine]]
   id = "claude"
   backend = "claude_code"
   model = "opus"            # optional
   notes = "Claude via my subscription: orchestrates complex work"
   ```

   Pick it as a workspace's engine. To have Claude orchestrate and your local model do delegated work, set that workspace's **helper engine** to your local engine (Settings → Workspace). Claude Code runs sandboxed to the workspace, with no shell of its own: its commands go through KodoKuru into the workspace's VMs. Whatever it reads goes to Anthropic, so use local engines for anything that must stay on your hardware. Details are in [DESIGN.md](docs/DESIGN.md#claude-code-engine).

Create a workspace from a template and start talking to its agent.

## Commands

| Command | |
|---|---|
| `kodokuru start [--foreground] [--port N] [--no-tls]` | Start (in the background unless `--foreground`) |
| `kodokuru stop` / `restart` / `status` | Agent work resumes on the next start |
| `kodokuru logs [-f]` | Show or follow the log |
| `kodokuru doctor [--fix]` | Check and install VM prerequisites (KVM, QEMU, Lima…) |
| `kodokuru update` | Install the newest release now (also checked on every start) |
| `kodokuru claude login` / `status` / `logout` | Sign Claude Code in for Claude Code engines (your Claude subscription), check it, sign out |

Global options: `--home DIR` (default `$KODOKURU_HOME` or `~/.local/share/kodokuru`) and `--cache DIR` (default `~/.cache/kodokuru`).

## Where things live

- **App:** the `kodokuru` binary, including the web UI and built-in skills, templates and evals. Replace it any time.
- **Home:** settings, engines, encrypted vault, skill library, evals and workspaces. Each workspace folder holds its files, its read-only `inputs/`, its history and its VMs' disks. To migrate, run `kodokuru stop` (VMs shut down cleanly), copy the home folder, and start KodoKuru on the new machine.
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
