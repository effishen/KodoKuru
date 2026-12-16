# KodoKuru

KodoKuru is a local LLM harness. It is written in Rust. You talk to **one agent in each workspace**. The agent loads skills when a task needs them. It can give a self-contained job to a helper with a new, empty context. An independent reviewer can check its work before it tells you that the work is done. A web UI shows the conversation, the tool calls, the helper transcripts and the checklist. The UI is similar to the Claude interface.

Each **workspace** is an isolated folder that you can move to a different machine. It has its own agent, skills, files, VM environments and history. You can use a workspace for software projects, reverse engineering, a game that an LLM runs, or other work. A template sets the skills, the verification mode and the environments.

- **It works like a careful engineer.** The agent makes a plan as a checklist. It does one step at a time and uses tools to verify each step. KodoKuru checks the final reply before the work counts as done. The check is a self-check or an independent reviewer. The reviewer did not see how the agent did the work, and it can use a different model. Only a pass from a reviewer shows as *Verified*. If a review fails, is not clear or is not possible, the UI tells you.
- **It uses your model as you configure it.** KodoKuru sends the temperature, the reasoning settings and extra parameters to the server with no change. KodoKuru reads the context limit and the output limit from the server, if the server gives them. The UI shows these limits, and you can change them. If the output limit cuts a reply, KodoKuru does not accept the reply as done. It does not run the unfinished tool calls in that reply. Slow prompt processing has its own timeout.
- **You stay in control.** In the optional *plan first* mode, the agent examines the task and proposes a plan. You can edit the plan. The agent cannot change anything until you approve the plan. KodoKuru enforces this, not the prompt. All budgets are settings. The Inference panel shows the exact prompt, the tools, the limits and each model call.
- **You get the results.** The agent attaches the files that you asked for to the conversation. You can preview, open or download them.
- **You can export diagnostics or a review.** Settings → Export starts with diagnostics. For a review, you can add conversations, tool results and other data. These can contain private text and file contents. Check the ZIP before you share it. Saved model requests stay on your machine.
- **You can see what the agent does.** The sidebar shows the status of each workspace: working, queued for a busy engine, waiting for an engine, or waiting for your approval. The chat shows the same status with more detail and the time that has passed. Each wait (for an engine, for your approval, for a restart) shows where it occurred. At the end of a long run, KodoKuru shows a "time taken" summary that it measures itself. The summary gives the total time, divided into working time and waiting time.
- **You select how much the model thinks.** You set the thinking level for each workspace in the chat box. You do not need an additional engine for this.
- **It keeps memory and lets you go back.** A ledger records requirements, decisions, known failures and regression tests. The ledger stays after compaction, and KodoKuru sends it to reviewers. KodoKuru makes a checkpoint of the files before each run. Thus you can edit or remove each of your messages (move the pointer over the message, or right-click it). The conversation and the files then go back to the state before that message.
- **It loads skills only when necessary.** The prompt contains only the skill descriptions. The agent loads the instructions of a skill (and the tools that the skill enables) when it needs them. The agent can also write new skills. A skills report shows skills that are not used, too large, overlapping or not tested.
- **A workspace can read other workspaces.** For example, a developer workspace reads a research workspace. The agent reads their conversation and files, read-only and live, and can ask their agents questions. KodoKuru copies nothing, and it labels everything from the other workspace as that workspace's work.
- **It uses helpers for the correct jobs.** Independent checks, exploration that needs a large context and parallel subtasks go to short-lived helpers with a new context. Many helpers can run at the same time.
- **It has evals.** An eval is a small end-to-end test task. Some evals build and test real software in disposable VMs. KodoKuru runs each eval many times in temporary workspaces. The results show if an engine, a working style, a check mode or a skill edit helps on your hardware. KodoKuru adds a skill edit to the library only if it scores the same as the previous version or better.
- **It works with all OpenAI-compatible engines** (oMLX, llama.cpp, vLLM, Ollama and others). Text-to-speech engines and image engines are available as tools.
- **It works with Claude and your own subscription.** A `claude_code` engine runs the official Claude Code program as the agent of the workspace. A sandbox limits Claude Code to that workspace. Claude Code gets the KodoKuru tools through MCP: commands in the VMs of the workspace, the ledger, plans and approvals. With a *helper engine*, local models do the work that Claude gives to helpers. Thus Claude directs the work, and your hardware does the rest. You install Claude Code and sign in from Settings → Engines, with the Anthropic sign-in. Usage counts against your plan. When you reach a limit, the agent waits for the reset.
- **It works with ChatGPT and your own plan.** A `codex` engine does the same with the official Codex program from OpenAI. Install Codex and sign in with ChatGPT from Settings → Engines. You open a link and enter a one-time code on a device. Codex has no shell of its own, and it can only read the files. Thus all reads, changes and commands go through the KodoKuru tools.
- **It continues after restarts and outages.** Agent work continues after a restart. If an engine is offline, the agent waits. KodoKuru compacts long conversations in steps: first old tool output, then a structured summary. It keeps the original text, and the agent can get it again.
- **Work occurs in the VMs of the workspace.** During the design, the agent proposes the VMs that the work needs. You edit or approve them, and KodoKuru makes them with Lima. After that, commands run only in these VMs. The VMs share the workspace files at `/workspace` and the read-only inputs at `/inputs`. KodoKuru does not copy these files. A VM that has no network access really has no network access. An egress firewall prevents it, and the agent cannot remove the firewall.
- **It has a file explorer.** Each workspace has a file explorer. You can upload files and folders (also with drag and drop), download them (folders as .zip), and edit, rename, move and delete them. To give files to the agent, drop or paste them into the chat box.
- **It has users and roles.** Admins see and manage all things, which include the workspaces and chats of all users. Members see only their own workspaces. They can use only the engines that an admin shares with them. Their workspaces run commands only in their own VMs. The password of an admin unlocks KodoKuru and decrypts your secrets, as in Proton. A recovery key is also available. The password of a member cannot decrypt anything.
- **It uses post-quantum cryptography where possible.** The web UI and all outbound HTTPS use TLS 1.3 with the hybrid ML-KEM key exchange (X25519MLKEM768). The vault uses 256-bit symmetric keys. A release update must have an Ed25519 signature and an ML-DSA-65 signature. Settings → Security shows what your connection uses. KodoKuru does not encrypt the workspace data. Put the home folder on an encrypted disk (see [the assessment](docs/DESIGN.md#at-rest-protection-assessment)).
- **You can move it.** All data, which includes the VM disks, is in the home folder. Stop KodoKuru (this shuts down the VMs). Then copy the folder to a different Ubuntu machine.

## Quick start (Linux)

```sh
git clone https://github.com/effishen/KodoKuru.git
cd KodoKuru
./kodokuru.sh            # same as ./kodokuru.sh start
```

A manual start leaves service installation off. The launcher shows the install command. In a terminal, it waits three seconds and continues automatically. You do not need to press a key. Automated runs, status checks and service starts skip the delay.

If KodoKuru is stopped, the launcher prepares the first manual start as follows.

1. It checks for updates with `git fetch`. If an update is available, it shows the new commits and asks if you want to update. Press Enter to keep the current version. Without a terminal it keeps your version.
2. It installs the system packages that are missing, with `sudo apt-get`: build tools, git, curl, bubblewrap (the sandbox for Claude engines), QEMU, `qemu-utils`, ssh and the SFTP server for VMs.
3. If necessary, it adds you to the `kvm` group. It then runs again in that group, so you do not have to log out.
4. If Rust or Node 22 is missing or too old, it installs it. Rust comes from rustup, for your user only. Node comes from a verified download into the cache.
5. If the source code changed, it builds the web UI and the binary again. The first build can take several minutes.

The binary then installs Lima into the cache, does the prerequisite check, and starts in the background.

### Run as a service

On a Linux host with systemd, run the installer from the checkout you want to keep. Use your usual account. The launcher calls `sudo` when necessary.

```sh
./kodokuru.sh --install-service
```

This starts KodoKuru now and at boot. If a manual instance is running, you can review its work before you agree to stop it. Press Enter to cancel the change. The service uses your account and keeps your data. If you use custom folders, specify the same `--home` and `--cache` when you install. You can also specify `--bind` and `--port`.

Use the same launcher to manage the service. At boot, systemd runs the built program directly. It skips update checks and installation prompts. After a restart, log in as an admin to unlock the vault and resume queued work.

```sh
./kodokuru.sh status                # Show the service, web address and current work
./kodokuru.sh logs -f               # Follow the application log
./kodokuru.sh stop                  # Stop now and keep startup at boot
./kodokuru.sh                       # Start again or review current work
./kodokuru.sh --uninstall-service   # Stop and remove the service. Keep your data and cache.
```

Remove the service before you move the checkout or change its start options. Then run the installer again. If startup fails, check `journalctl -u kodokuru.service`.

### Restart and update

If KodoKuru is running, `./kodokuru.sh` shows the active agents, queued work and pending approvals. It asks if you want to restart. If it finds new commits, it asks separately if you want to update. Press Enter for no. With no terminal, a running instance stays as it is.

If you select both, the launcher builds the update before it restarts KodoKuru. If you only update, the running instance keeps its current version until you restart it.

```sh
./kodokuru.sh --update          # get and build the newest version without a restart
./kodokuru.sh --force-restart   # stop all work cleanly (agent work, VMs) and start again
./kodokuru.sh --update --force-restart   # do the two steps together
```

Before a restart, the script shows the work that the restart stops. KodoKuru then starts again on the same address. When you log in again, the agents continue from where they stopped. `./kodokuru.sh status` shows the same report without the hints.

For a manual foreground run, use `./kodokuru.sh start --foreground --port 8443`. Use `--no-update` to skip update checks. Use `--no-doctor` to skip system package installation and prerequisite checks. To put the launcher on your PATH, use `ln -s "$PWD/kodokuru.sh" ~/.local/bin/kodokuru`.

### First login

The launcher shows the address (HTTPS with a self-signed certificate, port 7443). To see the first **setup code** again, run `./kodokuru.sh status` in a terminal. Open the address, enter the code and make the first admin account. Keep the recovery key that KodoKuru shows. The next page checks that VMs can run on this machine. It starts a small temporary VM. The first time, this downloads Ubuntu (approximately 600 MB). If the VM cannot start, the page tells you what to repair.

After that, you do all other steps in the web interface, in **Settings → Engines → Add engine**. Select the type of engine:

- **Your own model server** (oMLX, llama.cpp, vLLM, Ollama and others): enter its address, for example `http://192.168.1.50:8000/v1`, and the model. Add an API key only if the server needs one. The form shows a plain `http://` address on your network as **unencrypted**, because prompts and code go across the LAN as readable text. If you serve the model over HTTPS (for example, behind a reverse proxy on the Mac), you get TLS. You get post-quantum TLS if the proxy supports ML-KEM.
- **Claude, with your Claude subscription:** select the model (Opus, Sonnet, Haiku or the default of Claude Code). Then use the **Claude Code** box below the engines:
  1. **Install Claude Code.** KodoKuru downloads the official program from Anthropic, checks its published checksum and keeps it in the KodoKuru folder.
  2. **Sign in.** Open the Anthropic sign-in page, approve, and paste the code into KodoKuru. KodoKuru gives the code to the official program, which keeps the sign-in. KodoKuru does not keep it.

  Usage counts against your plan. When you reach a limit, the agent waits for the reset.
- **Claude, with an Anthropic API key:** this is the same, but you pay for each token. Paste the key and install Claude Code. You do not need to sign in.
- **A different API provider** (OpenAI, OpenRouter or a different OpenAI-compatible service): enter the provider, the model and the API key.

KodoKuru puts API keys directly into the encrypted vault. Agents never see them. One engine is the **default**.

Each workspace has its own engines. You select them when you make the workspace, or later in its Workspace settings (right-click the workspace in the sidebar):
- **Agent engine:** the model that the agent of the workspace uses.
- **Helper engine:** the engine that does the work that the agent gives to helpers. If Claude is the agent engine and your local model is the helper engine, Claude directs the work and your hardware does the helper work. This does not use your Claude quota.
- **Reviewer engine:** the engine that checks the finished work.

A sandbox limits Claude Code to its workspace, and Claude Code has no shell of its own. Its commands go through KodoKuru into the VMs of the workspace. All data that Claude Code reads goes to Anthropic. Thus, use local engines for data that must stay on your hardware. [DESIGN.md](docs/DESIGN.md#claude-code-engine) gives the details.

All engine options (timeouts, context and output limits, reasoning settings, voice engines and image engines) are in **Advanced: edit engines.toml** on the same page. When you use the form, the comments in that file stay.

Make a workspace from a template and start to talk to its agent.

## Commands

| Command | |
|---|---|
| `kodokuru start [--foreground] [--port N] [--no-tls]` | Start (in the background, if you do not use `--foreground`) |
| `kodokuru stop` / `restart` / `status` | Agent work continues on the next start |
| `kodokuru logs [-f]` | Show the log, or follow it |
| `kodokuru doctor [--fix]` | Check and install the VM prerequisites (KVM, QEMU, Lima and others) |
| `kodokuru update` | Install the newest release now (KodoKuru also looks for it on each start) |
| `kodokuru claude login` / `status` / `logout` | Do the same as the Claude Code box in Settings → Engines, from a terminal |

Global options: `--home DIR` (default `$KODOKURU_HOME` or `~/.local/share/kodokuru`) and `--cache DIR` (default `~/.cache/kodokuru`).

## Where KodoKuru keeps data

- **App:** the `kodokuru` binary. It contains the web UI and the built-in skills, templates and evals. You can replace it at any time.
- **Home:** the settings, the engines, the encrypted vault, the skill library, the evals and the workspaces. Each workspace folder contains its files, its read-only `inputs/` (Attachments in the UI), its history and the disks of its VMs. To move KodoKuru to a different machine, do these steps:
  1. Run `kodokuru stop`. This shuts down the VMs cleanly.
  2. Copy the home folder to the new machine.
  3. Start KodoKuru on the new machine.
- **Cache:** the managed Lima, the Ubuntu base images and other downloads. You can safely delete it. KodoKuru fills it again when necessary.

## VMs on Proxmox

KodoKuru uses Lima to run its VMs in the KodoKuru machine. Thus a Proxmox guest must have **nested virtualization**. You do these steps only one time.

**1. On the Proxmox host** (in its shell, as root), check if nesting is on:

```sh
cat /sys/module/kvm_intel/parameters/nested    # Intel CPU
cat /sys/module/kvm_amd/parameters/nested      # AMD CPU
```

If the result is `Y` or `1`, nesting is on. Go to step 2. If the result is `N` or `0`, do this:

```sh
echo "options kvm-intel nested=Y" > /etc/modprobe.d/kvm-intel.conf   # Intel
echo "options kvm-amd nested=1"   > /etc/modprobe.d/kvm-amd.conf     # AMD
```

Then shut down all VMs and load the module again (`modprobe -r kvm_intel && modprobe kvm_intel`, or `kvm_amd`). Alternatively, restart the host. Check again. The result must be `Y` or `1`.

**2. Set the CPU type of the KodoKuru VM to `host`.** In the web UI, select the VM → **Hardware** → **Processors** → **Edit** → **Type: host**. Alternatively, on the host, use `qm set <vmid> --cpu host`. Then **shut down the VM and start it again** from Proxmox. A restart from the guest does not apply hardware changes.

**3. Check in the VM:**

```sh
grep -cE 'vmx|svm' /proc/cpuinfo   # more than 0
ls -l /dev/kvm                     # the file is there
```

Run KodoKuru as your usual user, not as root. Lima does not run as root. `kodokuru.sh` sets the `kvm` group and installs the packages.

## Development

```sh
./kodokuru.sh start --foreground --no-update   # build and run in the foreground
cargo test --workspace
cd web && npm run dev     # UI development server, which sends requests to https://127.0.0.1:7443
```

Release binaries (from a `v*` tag) do not need the launcher. They update themselves from GitHub releases and install Lima when they start. In a source checkout that you run through `kodokuru.sh`, git pull is the update method.

[docs/DESIGN.md](docs/DESIGN.md) describes the architecture and the decisions behind it.

## License

GPL-3.0-or-later.
