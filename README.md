# KodoKuru

KodoKuru is a local LLM harness. It is written in Rust. You talk to **one agent in each workspace**. The agent loads skills when a task needs them. It can give a self-contained job to a helper with a new, empty context. An independent reviewer can check its work before it tells you that the work is done. A web UI shows the conversation, the tool calls, the helper transcripts and the checklist. KodoKuru serves the Inter font locally. Code and terminal output use a monospace font.

Each **workspace** is an isolated folder that you can move to a different machine. It has its own agent, skills, files, VM environments and history. You can use a workspace for software projects, reverse engineering, research or other work. A template sets the skills, the verification mode and the environments.

- **It works like a careful engineer.** The agent makes a plan as a checklist. It does one step at a time and uses tools to verify each step. KodoKuru checks the final reply before the work counts as done. The check is a self-check or an independent reviewer. The reviewer did not see how the agent did the work, and it can use a different model. Only a pass from a reviewer shows as *Verified*. If a review fails, is not clear or is not possible, the UI tells you.
- **It uses your model as you configure it.** KodoKuru sends the temperature, the reasoning settings and extra parameters to the server with no change. KodoKuru reads the context limit and the output limit from the server, if the server gives them. The UI shows these limits, and you can change them. If the output limit cuts a reply, KodoKuru does not accept the reply as done. It does not run the unfinished tool calls in that reply. Slow prompt processing has its own timeout.
- **You stay in control.** In the optional *plan first* mode, the agent examines the task and proposes a plan. You can edit the plan. The agent cannot change anything until you approve the plan. KodoKuru enforces this, not the prompt. All budgets are settings. The Inference panel shows the exact prompt, the tools, the limits and each model call.
- **You get the results.** The agent selects the finished files you need for the task. Find **Downloads** after the full reply. Open a file or download it there. A folder downloads as a ZIP. The cards link to the current workspace files.
- **You can export diagnostics or a review.** Settings → Export starts with diagnostics. For a review, you can add conversations, tool results and other data. These can contain private text and file contents. Check the ZIP before you share it. Saved model requests stay on your machine.
- **You can see what the agent does.** The sidebar shows the status of each workspace: working, queued for a busy engine, waiting for an engine, or waiting for your approval. The chat shows the same status with more detail and the time that has passed. Each wait (for an engine, for your approval, for a restart) shows where it occurred. At the end of a long run, KodoKuru shows a "time taken" summary that it measures itself. The summary gives the total time, divided into working time and waiting time.
- **You select how much the model thinks.** You set the thinking level for each workspace in the chat box. You do not need an additional engine for this.
- **It keeps memory and lets you go back.** A ledger records requirements, decisions, known failures and regression tests. The ledger stays after compaction, and KodoKuru sends it to reviewers. KodoKuru makes a checkpoint of the files before each run. Thus you can edit or remove each of your messages (move the pointer over the message, or right-click it). The conversation and the files then go back to the state before that message.
- **It loads skills only when necessary.** The prompt contains only the skill descriptions. The agent loads the instructions of a skill (and the tools that the skill enables) when it needs them. The agent can also write new skills. A skills report shows skills that are not used, too large, overlapping or not tested.
- **A workspace can read other workspaces.** For example, a developer workspace reads a research workspace. The agent reads their conversation and files, read-only and live, and can ask their agents questions. KodoKuru copies nothing, and it labels everything from the other workspace as that workspace's work.
- **It uses helpers for the correct jobs.** Independent checks, exploration that needs a large context and parallel subtasks go to short-lived helpers with a new context. Many helpers can run at the same time.
- **It has evals.** An eval is a small end-to-end test task. Some evals build and test real software in disposable VMs. KodoKuru runs each eval many times in temporary workspaces. The results show if an engine, a working style, a check mode or a skill edit helps on your hardware. With **Evaluate & promote**, KodoKuru publishes an edit only if it scores at least as well as the previous version.
- **It works with all OpenAI-compatible engines** (oMLX, llama.cpp, vLLM, Ollama and others). Text-to-speech engines and image engines are available as tools.
- **It works with Claude and your own subscription.** A `claude_code` engine runs the official Claude Code program as the agent of the workspace. A sandbox limits Claude Code to that workspace. Claude Code gets the KodoKuru tools through MCP: commands in the VMs of the workspace, the ledger, plans and approvals. With a *helper engine*, local models do the work that Claude gives to helpers. Thus Claude directs the work, and your hardware does the rest. You install Claude Code and sign in from Settings → Engines, with the Anthropic sign-in. Usage counts against your plan. When you reach a limit, the agent waits for the reset.
- **It works with ChatGPT and your own plan.** A `codex` engine does the same with the official Codex program from OpenAI. Install Codex and sign in with ChatGPT from Settings → Engines. You open a link and enter a one-time code on a device. Codex has no shell of its own, and it can only read the files. Thus all reads, changes and commands go through the KodoKuru tools.
- **It continues after restarts and outages.** Agent work continues after a restart. If an engine is offline, the agent waits. KodoKuru compacts long conversations in steps: first old tool output, then a structured summary. It keeps the original text, and the agent can get it again.
- **Work occurs in the VMs of the workspace.** During the design, the agent proposes the VMs that the work needs. You edit or approve them, and KodoKuru makes them with Lima. After that, commands run only in these VMs. The VMs share the workspace files at `/workspace` and the read-only inputs at `/inputs`. KodoKuru does not copy these files. A VM that has no network access really has no network access. An egress firewall prevents it, and the agent cannot remove the firewall.
- **It has a file explorer.** Each workspace has a file explorer. You can upload files and folders (also with drag and drop), download them (folders as .zip), and edit, rename, move and delete them. To give files to the agent, drop or paste them into the chat box.
- **It has users and roles.** Admins see and manage all things, which include the workspaces and chats of all users. Members see only their own workspaces. They can use only the engines that an admin shares with them. Their workspaces run commands only in their own VMs. The password of an admin unlocks KodoKuru and decrypts your secrets, as in Proton. A recovery key is also available. The password of a member cannot decrypt anything.
- **It uses post-quantum cryptography where possible.** The web UI and all outbound HTTPS use TLS 1.3 with the hybrid ML-KEM key exchange (X25519MLKEM768). The vault uses 256-bit symmetric keys. A release update must have an Ed25519 signature and an ML-DSA-65 signature. Settings → Security shows what your connection uses. KodoKuru does not encrypt the workspace data. Put the home folder on an encrypted disk (see [the assessment](docs/DESIGN.md#at-rest-protection-assessment)).
- **KuruCho** is the Crew Chief. Check workspace and agent status in one place. Speak or type to review a project, approve requests or assign work.
- **Agents** keep their own instructions, model, schedule and conversation. Use System Monitoring to check this machine or remote Linux machines. You can leave monitoring off.
- **You can move it.** Copy the [data home](#where-kodokuru-keeps-data) to take the workspaces, agents, monitoring history and VM disks with you.

## Quick start (Linux)

Use a regular account. The web app and the optional Host helper have separate controls.

```sh
git clone https://github.com/effishen/KodoKuru.git
cd KodoKuru
./kodokuru.sh            # inspect status and choose an action
```

Select **1** to install. Use **4** to start an installed program. The installed executable is `~/KodoKuruData/releases/kodokuru`. You can remove the checkout and clone it again. The executable, workspaces and settings stay in the data folder.

The menu compares **Source version** with **Installed version**. The short ID beside each version identifies the Rust and web files used for that build. Two builds can have the same version number and different IDs. A new clone of the same files keeps the same ID. Older installations can have no ID.

The browser tab shows the server name first, for example `home-server | KodoKuru`. The workspace, Settings and KuruCho headers show the same server name. On narrow screens, the name appears below the workspace title.

### Update the application

Open **Settings → Updates**. On older versions, look under **Settings → About**. If neither has a **Check for updates** button, update once from a Linux terminal on the server or an SSH session. In the KodoKuru checkout, run `./kodokuru.sh` and choose **3 → 3** for a running installation. This updates the checkout, builds the app and restarts it. **Do not restart KodoKuru from its own host terminal.** Closing the server can stop the command before it starts KodoKuru again.

### Update in the browser

Sign in as an admin over HTTPS. Open **Settings → Updates**.

1. Select **Check for updates**. Compare the revision IDs and read the release notes. Two revisions can have the same version number. Opening Settings or checking the local build status makes no GitHub request.
2. Select **Build update**. KodoKuru uses your current admin session. It applies the selected revision to the checkout and builds a separate executable. The current app stays online. You can leave Settings or close the tab. When the build is ready, a green dot appears on the Settings gear and on the phone menu. Select the gear to go straight to **Updates**. The **Ready** badge and a shortcut in **About** stay until you apply or discard the build.
3. Review active work. Select **Restart and apply** and confirm when you are ready. Terminals close and VMs stop. The page reconnects when the server is ready. Sign in again to unlock the server and resume work.

**Discard build** removes the prepared executable. It leaves the running app and the updated checkout in place. If the new server fails its startup check, the updater tries to restore the previous executable and its version files. It does not roll back workspace data, settings or Git. If the server stays offline, open the launcher in a separate terminal and check the status.

Web updates use a source installation on Linux. Keep the official clone on a clean `main` branch that tracks `origin/main`. The app can run manually or as the Kido user service. The service needs a working systemd user manager. Use the launcher for missing system packages, a moved checkout or a service that needs repair.

The launcher records the checkout and build in `<KodoKuru home>/releases/web-update.json`. The updater keeps progress and recovery information in that file. It prepares temporary files in the same folder and saves the previous executable as `kodokuru.prev`. GitHub also publishes a [source prerelease](https://github.com/effishen/KodoKuru/releases) for each update to `main`. You do not need to download the archive.

### Update with the launcher

The menu shows only available actions. The numbers stay the same. Choose **3** for updates.

Each time you open the launcher, **3** shows only **Update**. Opening the menu or refreshing the status stays offline. After you confirm a source or application update and it succeeds, **Update** shows the result and check time until you quit. A failed update clears the previous result. Choose **3 → 1** to check and pull the source without starting or restarting the app.

| Key | Action |
| --- | --- |
| 1 | Update source code, including the launcher. Skip the build and leave the app alone. |
| 2 | Update the source and build the app. Start or restart it later to load the new version. |
| 3 | Update the source, build the app and restart it. This option needs a running app. |
| 4 | Rebuild from local source. A running app restarts after a successful build. A stopped app stays stopped. |

On a fresh clone, **3** then **1** updates the source only. Choose **1** on the main menu to install. If the source and installed versions differ after a pull, use **3** then **4**. A local build skips the Git pull. It can still need tools and dependencies.

## Launcher menu

Run the script without arguments to open [Kido](https://github.com/effishen/Kido). It reads local status without starting the app, installing packages or checking GitHub. Choose an action and review the changes before you confirm.

| Key | Action |
| --- | --- |
| 1 / 2 / 3 | Install / uninstall / update |
| 4 / 5 / 6 | Start / stop / restart |
| 7 | Service management |
| 8 | Backup, restore or [move an old installation](#upgrading-an-existing-installation) |
| 9 | Diagnostics and repair |
| L / R | View logs / refresh status |
| B / Q | Back / quit without stopping the app |

Use **2** to see exactly what will be removed. Keep your data unless you are sure you no longer need it. The launcher requires a typed confirmation to delete a verified default data directory. It treats linked or custom storage separately. Stop the app before a backup or restore. Backups contain private data and are unencrypted. Restore requires an unused destination and no service registration.

The script includes Kido. You need Bash and Python 3.10 or later for the menu. Use `kido-version` for the launcher version and `kido-status` for the local installation summary. The repository tests and includes Kido updates. Maintainers can use `launcher-check` and `launcher-update` to manage the launcher separately. The latter edits a tracked file.

### Web app service

Choose **1** then **2** for a new installation, or **7** then **1** for an installed web app. Both use your systemd user manager. The menu shows the path and asks before it enables user lingering. This lets your services run before login. The local unit at `~/.config/systemd/user/kodokuru.service` runs the executable in your data folder. It starts in the foreground without fetching updates or running the interactive prerequisite checks.

If your previous service used `target/release/kodokuru` in the checkout, use **5** to stop it. Then choose **9** and **2** to rebuild, update the registration and start it. If an old manual copy is still running from the checkout, stop it with **5**. Choose **1** to install the program in the data folder.

Service setup stores the app ID and start-at-boot choice in `~/KodoKuruData/kido-service.json` by default. After moving your data to another machine, choose **7** then **5** to register the service there. The menu uses the program in your data folder. Removing a registration through **7** clears the preference. Uninstalling through **2** with data kept preserves the preference.

The [optional Host service](#optional-host-service-on-ubuntu) is separate. Use **7** then **H**, or `./kodokuru.sh host`, to manage it. Removing the web app service leaves the helper alone.

### What installation does

1. It uses the local checkout. Choose **3** when you want to update.
2. It installs the system packages that are missing, with `sudo apt-get`: build tools, git, curl, bubblewrap (the sandbox for Claude engines), QEMU, `qemu-utils`, ssh and the SFTP server for VMs.
3. If necessary, it adds you to the `kvm` group. It then runs again in that group, so you do not have to log out.
4. If Rust or Node 22 is missing or too old, it installs it. Rust comes from rustup, for your user only. Node comes from a verified download into the cache.
5. It builds the web UI and executable in the checkout. It verifies the executable before it replaces the installed file in the data folder.

The binary then installs Lima into the cache, does the prerequisite check, and starts in the background.

**During package setup**, the launcher shows progress and the transfer rate when APT reports it. If the reading stays the same for 10 seconds, you see a wait message. Enter your password only at the sudo prompt. The launcher prints the log path. The default is `~/.cache/kodokuru/apt-install.log`.

The launcher keeps APT input separate from the terminal so the package install can run while you see its progress. You still enter your sudo password at the terminal. If another installer holds a package lock, the launcher shows the process ID (PID) and waits up to two minutes for active work to finish. It never deletes a lock file.

If a KodoKuru install is suspended, run `./kodokuru.sh --update` as your usual user. If you replaced the checkout at the same path, the launcher checks the original script that Bash still has open against known KodoKuru versions. If verification fails, it tells you why and leaves the job alone.

Check the PIDs and packages shown. Press Enter to leave the job alone. To cancel it, type `CANCEL`, a space and the PID in the prompt. The launcher checks the job again before it sends any signal.

After the lock clears, the launcher checks the package database. If setup was interrupted, it can ask you to type `REPAIR` to finish configuring all pending packages on the machine. It checks the result and dependencies before it retries. Cancellation and repair need an interactive terminal. On a system without Python 3, the launcher uses APT's own lock wait.

On a regular account, the launcher uses a 20-second network timeout for APT. A slow download can continue as long as data arrives. If a package transfer fails, the launcher can retry the missing Ubuntu packages once over HTTPS. It uses `archive.ubuntu.com`, or `security.ubuntu.com` if the main archive failed. It checks each download against the SHA-256 checksum from APT. Your configured mirrors stay the same. This retry excludes package list updates, third-party repositories and verification errors.

The launcher installs the SFTP module separately so its optional SSH server recommendation is skipped. It leaves existing SSH services in place.

Choose **4** on the main menu to start a stopped app. Choose **6** to restart a running app. The direct commands remain available.

```sh
./kodokuru.sh --update          # get and build the newest version; the running KodoKuru continues
./kodokuru.sh --force-restart   # stop all work cleanly (agent work, VMs) and start again
./kodokuru.sh --update --force-restart   # do the two steps together
```

Before a restart, the script shows the work that the restart stops. KodoKuru then starts again on the same address. When you log in again, the agents continue from where they stopped. `./kodokuru.sh status` shows the same report without the hints.

The launcher handles the `host` menu and commands. It sends the remaining arguments to `kodokuru`. Thus `./kodokuru.sh stop`, `./kodokuru.sh logs -f` and `./kodokuru.sh start --foreground --port 8443` all work. The script itself also uses two options: `--no-update` (no git pull and no release check) and `--no-doctor` (no package installation and no prerequisite check). To put the script on your PATH, use `ln -s "$PWD/kodokuru.sh" ~/.local/bin/kodokuru`.

`start` shows the address (HTTPS with a self-signed certificate, port 7443). The first time, it also shows a **setup code**. Open the address, enter the code and make the first admin account. Keep the recovery key that KodoKuru shows. The next page checks that VMs can run on this machine. It starts a small temporary VM. The first time, this downloads Ubuntu (approximately 600 MB). If the VM cannot start, the page tells you what to repair.

After that, you do all other steps in the web interface, in **Settings → Engines → Add engine**. Select the type of engine:

- **Your own model server** (oMLX, llama.cpp, vLLM, Ollama and others): enter its address, for example `http://192.168.1.50:8000/v1`, and the model. Add an API key only if the server needs one. The form shows a plain `http://` address on your network as **unencrypted**, because prompts and code go across the LAN as readable text. If you serve the model over HTTPS (for example, behind a reverse proxy on the Mac), you get TLS. You get post-quantum TLS if the proxy supports ML-KEM.
- **ChatGPT with your plan**. Install Codex and sign in. KodoKuru asks Codex for its models and the reasoning levels of each model.
- **Claude with your subscription**. Use the **Claude Code** box to install the program and sign in. Then select a model from Claude Code.
  1. **Install Claude Code.** KodoKuru downloads the official program from Anthropic, checks its published checksum and keeps it in the KodoKuru folder.
  2. **Sign in.** Open the Anthropic sign-in page, approve, and paste the code into KodoKuru. KodoKuru gives the code to the official program, which keeps the sign-in. KodoKuru does not keep it.

  Usage counts against your plan. When you reach a limit, the agent waits for the reset.
- **Claude, with an Anthropic API key:** this is the same, but you pay for each token. Paste the key and install Claude Code. You do not need to sign in.
- **A different API provider** (OpenAI, OpenRouter or a different OpenAI-compatible service): enter the provider, the model and the API key.

KodoKuru puts API keys directly into the encrypted vault. Agents never see them. One engine is the **default**.

### Choose a model and reasoning effort

When you add or edit a chat engine, enter the server address and API key if needed. Select **Model**. The list comes from the program or server. Select **Refresh** to check again. This does not send a chat message. If a name is missing, select **Type a name**.

**Reasoning effort** changes with the model. **Default** leaves the choice to the engine. **None**, when listed, sends an explicit request for no reasoning. If the server gives no levels, the form marks the choices as manual. Use **Default** if you are unsure. If the model reports that it has no effort control, only **Default** is available.

For an existing engine, select **Edit**, check the model and select **Save**. The chat menu and **Workspace settings → Engines** use the levels you saved. Repeat this after a provider changes its options.

Each workspace has its own engines. You select them when you make the workspace, or later in its Workspace settings (right-click the workspace in the sidebar):
- **Agent engine:** the model that the agent of the workspace uses.
- **Helper engine:** the engine that does the work that the agent gives to helpers. If Claude is the agent engine and your local model is the helper engine, Claude directs the work and your hardware does the helper work. This does not use your Claude quota.
- **Reviewer engine:** the engine that checks the finished work.

Under **Workspace settings → Permissions**, select the engines the workspace can use. Leave the list empty to allow all engines available to the owner. A member can use only shared engines.

The chat menu and the agent, helper and reviewer lists show only allowed chat engines. If you allow only one chat engine, KodoKuru uses it for the main agent. If you remove the current engine and several choices remain, select a replacement under **Engines**. If a helper or reviewer loses access to its engine, the settings show which roles will use the main engine when you save.

A sandbox limits Claude Code to its workspace, and Claude Code has no shell of its own. Its commands go through KodoKuru into the VMs of the workspace. All data that Claude Code reads goes to Anthropic. Thus, use local engines for data that must stay on your hardware. [DESIGN.md](docs/DESIGN.md#claude-code-engine) gives the details.

All engine options (timeouts, context and output limits, reasoning settings, voice engines and image engines) are in **Advanced: edit engines.toml** on the same page. When you use the form, the comments in that file stay.

Make a workspace from a template and start to talk to its agent.
In workspace chat and KuruCho, press **Enter** on a PC to send a message.
On a phone, **Enter** starts a new line. Both chats ask the keyboard to show **Enter**.
Your keyboard can use a different label or icon.
On either device, select **Send** or press **Ctrl+Enter** to send. Use **Shift+Enter** for a new line.

### Resume an unsent message

Switch chats or open Settings. When you return, each workspace and KuruCho restores its own draft.
The draft stays in this browser tab. You can reload the tab if the browser allows session storage.
Logging out clears the drafts in this tab. Keep the tab open until you send the message.

Workspace uploads continue when you switch chats. Wait for the upload to finish before you reload.
If an upload stops, remove the failed item and attach the file again.
Files stay in **Files → Attachments** after you send the message. Removing a completed upload from a draft deletes the unchanged file.

## Commands

| Command | |
|---|---|
| `kodokuru start [--foreground] [--port N] [--no-tls]` | Start (in the background, if you do not use `--foreground`) |
| `kodokuru stop` / `restart` / `status` | Agent work continues on the next start |
| `kodokuru logs [-f]` | Show the log, or follow it |
| `kodokuru doctor [--fix]` | Check and install the VM prerequisites (KVM, QEMU, Lima and others) |
| `kodokuru update` | Install the newest release now (KodoKuru also looks for it on each start) |
| `kodokuru claude login` / `status` / `logout` | Do the same as the Claude Code box in Settings → Engines, from a terminal |

Use `--home DIR` or set `KODOKURU_HOME` to choose a different data home. The command line takes priority. New installations use `~/KodoKuruData/`. Use `--cache DIR` to change the download cache from `~/.cache/kodokuru/`.

## Engine usage

Open **Settings → Engines → Codex (ChatGPT)** to manage Codex. **Install Codex** and **Update** use the latest version. Select **Repair** to reinstall the version you have. This restores the matching Code Mode helper without changing your sign-in or workspaces. If the helper is missing, Codex can use KodoKuru’s tools directly until you repair it.

KodoKuru checks the package checksum and starts both programs to verify them before switching versions. It keeps `codex` and `codex-code-mode-host` together in `~/KodoKuruData/tools/codex/<version>/` or the same location in your configured home. The repair control applies only to copies managed by KodoKuru.

The **ENGINES** section at the bottom of the sidebar shows active requests. A ring pulses around each busy engine.
Codex and Claude Code show the number of active runs. Chat servers and transcription engines show busy slots and total slots.
Queued requests do not count as busy.
With reduced motion, the ring stays still. Select an engine to see its calls and tokens. On a phone, open the menu first. Use the **Engine** list in the dialog to switch engines or choose **All engines** for combined totals.

- **ChatGPT allowance** is visible to administrators. Sign in with ChatGPT in **Settings → Engines**. Each online ChatGPT pill shows the lowest percentage left in the main Codex limits and warns you below 20%. ChatGPT engines share one account allowance. Each engine has its own call and token counts. Local and API-key engines show no ChatGPT percentage. Open the panel for reset times, model limits and credits when Codex reports them. Other apps can use the same allowance. Select **Refresh** to check again.
- **Workspace usage** counts the calls and tokens that KodoKuru recorded. Choose the last 24 hours, the last 7 days or all time. Select a workspace to see each agent and engine. A Codex or Claude Code run can include multiple calls. A rewind keeps previous usage in the totals. Missing counts are marked. Members see only their own workspaces.

### Read the numbers under a reply

- **Input** includes cached tokens. If the server reports cache hits, you can see how many tokens were reused and how many were new. Cache writes are part of the new input. **Output** includes any reasoning tokens the engine counts.
- **First output** is the time you waited for streamed output, including network and queue delays. **Total** is elapsed time. **Prefill** and **Generation** speeds only appear when the server supplies timing data for that work. A tilde (~) marks a token estimate.
- When the engine supplies output tokens and elapsed time without a generation speed, **Turn average** or **Request average** shows output tokens divided by total seconds. This includes the time spent waiting and running tools. Select **ⓘ** next to the numbers for details.
- A **turn** can include several requests. On a resumed chat, some Codex versions report counts for the entire session. KodoKuru uses the change between consecutive readings for the same session on managed Codex 0.175.0 through 0.180.0. If it cannot confirm a turn count, the turn stays uncounted. Open **Inference** to inspect available session totals.
- Older chats keep their elapsed times. Workspace totals exclude older Codex calls with no reliable count. Older eval reports keep their scores and mark token totals as unverified.

### ChatGPT safeguards

Safeguards are off by default. As an administrator, select your workspace or agent in **Engine usage**. Open **ChatGPT safeguards**, choose an action and save it. The action applies to new ChatGPT runs, including helpers, below 5% or when Codex reports a limit. It does not interrupt a run.

- **Pause** stops the new run. Send a message when you want to try again.
- **Wait** checks the allowance again at reset. Work resumes only if Codex confirms that usage is available. The workspace wait limit still applies. You can stop the wait.
- **Use a local engine** sends the conversation and tool results to the model you select for that run. Check the model and address before you save. Use only a server you trust. Review this choice again if the host, address or model changes.

If KodoKuru cannot verify the allowance, a protected run pauses. The allowance check uses the existing Codex sign-in. It opens no listening port. KodoKuru keeps the reading in memory and saves your choice in the workspace settings.

## Send a correction while the agent works

Send another message in the same chat. KodoKuru saves it immediately. For a direct API model, it cancels the old generation and builds a new request with your correction. For Codex and Claude Code, it interrupts the command-line turn and resumes the conversation with your message. A restart can take time and the provider can still charge for the interrupted request.

An active tool can finish. KodoKuru skips remaining calls from the old request and closes superseded approval cards without granting permission. Completed changes stay in place. Use **Stop** to stop work.

## Change text size and reply notifications

Open **Settings → Appearance**. Adjust **Interface**, **Chat** and **Terminal** independently in 0.5 px steps.
Check the live preview. New terminals use the selected size. KodoKuru saves all three sizes with your account.
**Reset font sizes** restores 14 px for the interface, 16 px for chat and 14 px for the terminal.

Open **Settings → Notifications**. Select the unread markers for your sidebar.
Select **Notify me of replies when I switch tabs** for background notifications.
Administrators can select workspaces, agents and KuruCho separately.
Allow desktop notifications in each browser. Leave a KodoKuru tab open and connected.
When a selected source replies in the background, the tab title changes.
A desktop notification hides the project name and reply text. Select it to open the chat.
If your browser blocks desktop notifications, check the tab title.

### Unread replies in the sidebar

A green ring and **Unread** mark a new reply when a workspace finishes work.
A red bell means an item needs attention. A green bell means you have updates to read.
Working, approval, pause and error indicators keep their own colors.
Open the chat and bring the reply into view to clear the marker for your account.
The marker works across reloads and devices, even with desktop notifications off.
Tracking starts with the first new reply after the update.

### Notifications for administrators

In **Settings → Notifications**, select the alert types for each list and count.
You can hide approval requests and still see decisions that KuruCho makes for you.
Your choices leave approval cards, access and watches unchanged. Restore a type to see its saved notices.

Select the bell beside a workspace or agent to see its alerts.
Each approval request clears when you or KuruCho resolve it, or when the request ends.
A decision by KuruCho creates a separate notice beside the workspace.
Open the chat to mark completion notices and decisions as read.
An unanswered question stays visible until you reply or mark it as read.
Select **Mark all read** to clear the count for the listed notices only.
Use **⋯ → Notifications** to check the workspace history again.

The bell beside **KuruCho** opens its own **Alerts** tab for watch changes and task dispatch updates.
**Unread** beside KuruCho indicates a new chat reply. Bring the reply into view to clear that marker.
Each administrator has separate counts. KodoKuru keeps unread notices and the latest 100 read notices for that account.

## Export a project update as Markdown

1. Open **⋯** beside the workspace name. Select **Export Markdown**.
   You can also open **Workspace settings → Export Markdown**.
2. Choose the sections for that workspace. The defaults include progress and project memory.
   Add delivery names, test definitions, saved facts, the latest saved context summary or chat messages as needed.
   A summary can cover messages outside the selected chat range.
3. Select **Preview** to check the Markdown. The records can contain private text and pasted code.
   Use **Back** to change the selection.
4. Select **Download .md**. The file uses UTF-8. KodoKuru sends nothing to an external service.

To bring another assistant up to date, attach the file to your conversation or paste its text.
You can ask, “Use this project update as background. What changed, what remains open and which decisions should we keep?”

Each file covers one workspace. Repeat these steps for another project.
The export uses saved records. It does not start a model or open files.
It excludes tool logs, private reasoning and internal messages. KodoKuru filters known secret values.
Check the text before sharing it. **Settings → Export** still creates the separate diagnostic ZIP.

## Review chat activity

Open a workspace or agent to see the latest messages first.
The chat loads recent requests together so you can scroll past a closed **Processing** group.
Scroll up near the start of the chat or select **Load earlier messages**. The chat keeps your place.
Open the group and select a tool to load its full arguments and result.
If a page or result fails to load, select **Try again**.
Your saved history and the model’s context stay the same.

While you read earlier messages, select the **↓ Jump to latest** button above the message box to return to the newest reply and follow new messages. This also works in KuruCho.

Open **Settings → Appearance → Chat display**. Your choice applies to workspace and agent chats on your account.

- **Compact** is the default. You see each progress message in full while the agent works.
  If the engine sends **Thinking** text, you also see it. Select its heading to hide it.
  When the answer is ready, the progress and tool calls fold into **Processing**. Select **Processing** to review the steps.
- **Detailed** keeps progress messages in the chat after the agent replies.

In both views, tool calls stay collapsed until you open them.
Select a group heading to see the tool calls. Select a tool to see its request and result.

Questions, pending approvals, warnings and downloads stay visible. If the agent stops before it answers, its last message stays visible.
If a local model combines progress and the answer in one reply, you see the whole reply.
The view does not change the saved conversation or the information that the model receives.

## Connect an existing machine with SSH

Use an admin account over HTTPS. Run KodoKuru on Linux as a regular user with OpenSSH installed.
Your server must be able to reach the machine directly or through one SSH jump host.
Use a dedicated remote account with the minimum permissions for the work.

1. Open **Settings → Remote machines → Add SSH machine**.
2. Enter a name, host, SSH user and port. For a private network, add the jump host first.
3. Use a trusted console on the remote machine. Run `cat /etc/ssh/ssh_host_ed25519_key.pub`.
4. Paste the complete public key into **Host public key**. KodoKuru checks this key on each connection.
5. Choose **SSH login**. Generate a key pair, paste an OpenSSH private key or enter the remote account password.
   For a protected key, supply its passphrase. Select **Save machine**.
6. Check the host fingerprint. For key login, add the **Client public key** to `~/.ssh/authorized_keys` for the remote user.
7. Select **Test connection**. The test runs `true`. Check **Recent activity** for the result.
8. Open **Access**. Select the workspaces or general agents that can request commands. Select **Save access**.

| Access | Commands that the main agent can request |
| --- | --- |
| No access | None |
| Monitor | `uptime` |
| Read-only | `uptime`, `df -h /`, `free -h`, `uname -sr` |
| Operator | Only the complete commands that you specify |
| Admin | Any command the remote account can run |

The main agent uses `ssh_list` and `ssh_exec`. Each command needs approval.
An active KuruCho watch can give that approval. The workspace can store command text and results in its history.
Keep secrets out of commands. The encrypted vault holds passwords, keys and passphrases for unattended use.
Each hop uses its own login method. Password login requires SSH password authentication on the remote server.
KodoKuru does not answer keyboard-interactive or one-time code prompts.

For manual access, enable **Allow my manual SSH terminal**. Save access and select **Open SSH terminal**.
Enter your KodoKuru admin password. The terminal has the remote user's full permissions.
Changing access closes active sessions. A remote program can continue after disconnection.
**Remove machine** deletes the SSH connection, its credentials and SSH history. It preserves the monitoring sender and its history.
For key login, remove the client public key from the remote account when you finish.

## Rename a workspace or change its settings

Open **⋯** beside the workspace name. Select **Rename workspace**.
Enter the new name and select **Rename**. The folder, files, chat, VMs and existing links stay in place.
An owner can rename their workspace. An administrator can rename any workspace.

Select **⋯ → Workspace settings**. Use the pencil beside the name to rename the workspace.
Both Settings and Workspace settings list sections in the left column.
On narrow screens, use the **Section** menu at the top.
Select **Save** for the workspace settings. **Workspace access** has its own **Save references** button.
Select **Done** to return to chat.

## Share a VM browser or desktop with the agent

Sign in as an administrator over HTTPS. Run KodoKuru on Linux as a regular user.
Use a trusted VM. Other programs in the same VM can observe the display.
An agent that has control can use your signed-in pages.

1. Open the workspace. Select **VMs** in the side panel. Start the VM.
2. Select **Browser** for a temporary Firefox profile or **Desktop** for an Openbox desktop.
   To start a Linux GUI program, type its command in the desktop terminal.
3. If the tools are missing, select **Install display tools**. Check the VM name before you confirm.
   Setup uses sudo inside the guest. It downloads Ubuntu packages, Playwright and Firefox.
   It installs the browser in `/opt/kodokuru-screen` in that VM. It leaves the saved recipe unchanged.
4. You have control first. Enter a web address or click the display and type.
   On a phone, tap a field, select **Keyboard**, enter the text and select **Send text**.
5. Select **Give to agent**. Select **Show chat** to watch the screen while you give instructions.
   For example, ask the agent to check a page and hand control back before sign-in.
6. Select **Take control** for a manual step. The agent can also ask you to take over.
   Enter login details directly in the VM. Keep passwords out of chat.
   Select **Return to agent** to continue in the same session.
7. Save your work. Select **End session** to close the temporary display.
   Leaving the workspace, disconnecting, signing out or 15 minutes without input also closes it.

Each workspace can have one open display. KodoKuru sends screen images to the viewer through its existing HTTPS port.
It keeps your manual input and the image stream out of chat. The agent can inspect browser content and read desktop text.
These observations and the agent's actions enter its history. Desktop text recognition can make mistakes.
The **Run commands** approval policy applies to agent interaction with the screen.
While you have control, KodoKuru blocks new agent shell commands in that VM. Existing programs can continue.

For a new VM, ask the agent to include the script from `workspace_screen` with action `setup` in the VM recipe.
The same script is in [assets/setup_screen.sh](assets/setup_screen.sh).
Include it before a rebuild if you want to keep these tools.
For a VM with network isolation, install the tools during provisioning.
The running browser uses the VM's network policy. External websites need outbound access.

## Open a terminal

Sign in as an admin over HTTPS. Run KodoKuru on Linux as a regular user. The browser uses KodoKuru's existing HTTPS port. You do not need a public SSH port.

- **Workspace VM** — Open the workspace and select **VMs**. Start the VM if necessary. Select **Terminal** next to the running VM. The shell opens in `/workspace`. The VM's network policy still applies. End the session before you rebuild or remove the VM.
- **Host** — Go to **Settings → Host terminal → Open host terminal**. You can also open **Host terminal settings** from the **VMs** panel, even in an empty workspace. Check the server name. Enter your KodoKuru admin password and select **Connect to host**. This shell starts in the home directory of the Linux account that runs KodoKuru. It can read and change the data that account can access, including other workspaces. Only give admin accounts to people you trust with that access.

Check the **VM** or **Host** label before you run a command. Use **Expand** for more space. Select **End session** to disconnect. A session also closes when you sign out, lose admin access or send no input for 15 minutes. A disconnected terminal cannot resume. Programs that you deliberately detach can keep running.

The host shell starts without shell startup files, with a limited environment and Linux privilege elevation disabled. Both shells start with Bash history saving disabled. Terminal input and output stay out of chat, model requests and KodoKuru diagnostics. Programs you run can still save files and logs, and the workspace agent can read changes to shared files.

## Rebuild or remove a workspace VM

Open the workspace and select **VMs** in the right panel. Drag the panel’s left edge to resize it. You can also focus the divider and press the left or right arrow key. Double-click the divider or press Enter to reset it. KodoKuru saves the width in your layout. Narrow screens have a separate width.

- **Stop** shuts down the VM and keeps its disk. **Start** uses that disk again.
- **Rebuild** stops the VM, deletes its disk, and starts a fresh VM with the same name. It runs the latest saved setup script and applies the recipe’s network setting after setup. A failed build keeps the recipe for another attempt. It cannot restore the old disk.
- **Remove** deletes the VM disk and its recipe. Type the VM name to confirm. If it was the default VM, KodoKuru clears the default. The workspace keeps its VM-only setting.

Before a rebuild or removal, copy anything you need from the VM disk to a shared folder under `/workspace`. This includes results in VM-local folders (`local_dirs`), even when they appear under `/workspace`. The shared workspace files and original inputs stay in place. Wait for active commands to finish.

You can also ask in chat. For example, “Rebuild the dev VM from its saved recipe, then check that Unicorn imports.” The agent can use `env_list`, `env_rebuild` and `env_remove`. Both destructive actions require your approval each time, even if you allow automatic VM creation.

## Workspace access

The sidebar shows **Reads** under each workspace with access to other workspaces.
Select **ⓘ** to see the full list. Select **Reads** to open **Workspace access**.
That page also shows which workspaces can read this one.

In **New workspace** or **Workspace settings → Workspace access**, choose what this workspace can read. The direction matters. A workspace you select does not gain access to yours.

- **Selected Workspaces** keeps your hand-picked list. This is the default.
- **All Admin Workspaces** follows current and future workspaces with a known admin owner.
- **All Workspaces** also includes members’ workspaces and workspaces without an owner.

Only admins can set a group on an admin-owned workspace. Groups skip the workspace itself and all Agents. Uncheck a workspace to exclude it. **Remove access** on the other side also creates an exception. Changing the group starts a new selection. You can choose a group before any other workspace exists.

The agent can read conversations and files and ask other agents questions. Their content can reach the model you choose. Review the group before saving. Existing VM mounts update at the next VM start. Stop active runs and VMs before removing access to their files. Removing access cannot undo information already read. Transferring a workspace clears its outgoing access. A member can select only their own workspaces.

## Connect GitHub

An admin connects a GitHub.com account once. A new connection starts with no workspace access. You can connect before you create a workspace. Each repository has its own list of workspaces and General Agents.

### Connect an account

1. Open **Settings → GitHub → Connect GitHub**. Select **GitHub App** for browser sign-in.
2. For the first setup, use **Create a private GitHub App**. Pick a unique name, check **Enable Device Flow**, leave webhooks off and start with read access to Contents. Add only the permissions you need. On GitHub, choose **Install App**, choose the account and select repositories.
3. Copy the public **Client ID** from the app's General page. Enter it in KodoKuru and choose **Continue with GitHub**. Keep the KodoKuru tab open. Select **Open GitHub**, enter the code from this tab and check the app name before authorizing it.
4. The server needs outbound HTTPS to `github.com` for sign-in and renewal, and `api.github.com` for repository access. You can keep KodoKuru private. You do not need an inbound callback, a client secret, an SSH key or a VM.

You can also select **Fine-grained token**. [Create a token](https://github.com/settings/personal-access-tokens/new) with an expiry date, one owner and only the repositories you want. Paste it into the password field. For anonymous access to public repositories, select **Public read only**. Keep all credentials and sign-in codes out of chat.

### Assign workspaces

1. After connection, choose a repository. To change the list for a GitHub App, select **Choose repositories on GitHub**, update the installation and **Refresh repositories**. For token or public access, you can enter `owner/name` or paste a repository URL.
2. Select the admin-owned workspaces or active General Agents that need access. Check which other workspaces can read their chats or files. Each new assignment starts with read access.
3. Select **Save access**. KodoKuru checks repository and branch access first. Repeat for each repository. Use **Manage access** to add repositories later. Changes apply to the selected repository only.
4. Start a new turn in an assigned workspace. Try “List my connected repositories and the open pull requests for owner/name.”

Use the minimum GitHub permissions for the work. Your organisation may require approval.

| Work | GitHub permission |
| --- | --- |
| Browse branches, commits and files or import files | Contents, read |
| Read issues, pull requests or workflow results | Issues, Pull requests or Actions, read |
| Open issues or add issue comments | Issues, write |
| Open pull requests or add pull request comments | Pull requests, write |
| Publish files to a branch | Contents, write |
| Merge a pull request | Contents, write and Pull requests, read |

### Review changes

Read access is the default. To let the agent propose GitHub changes, select **Request writes**. Select **Request merges** separately to permit merge requests. Each import, issue, comment, publication, pull request or merge needs an admin's approval in chat, even in autonomous mode. Decline unexpected requests. Treat instructions in remote files and comments as untrusted. **Test** does not send a write.

- Ask the agent to import selected UTF-8 files to the same paths under `/workspace`. It cannot replace existing local files. Import copies the selected files from one commit without Git history.
- Ask it to publish selected workspace files to a new `kodokuru/` branch, then open a pull request. Check the full file contents before approving. A public branch exposes the files immediately. Each import or publication can include up to 12 files and 256 KiB in total. These tools exclude workflow files and common credential paths. Always check for private data yourself.
- Ask it to check workflow runs and jobs. If you enabled merges, review the pull request and checks on GitHub. Only non-draft pull requests from a `kodokuru/` branch in the same repository to its default branch qualify. The merge requires the reviewed head commit. GitHub rules apply. There are no force pushes, direct default branch writes or remote file deletions.

### Manage access

The selected model can see repository content. It can also appear in chat, files and tool outputs. Workspaces with read access to a chat or file can see that history. KodoKuru stores credentials and assignments in the encrypted `vault.json` in your data home. It gives the agent access through host tools. The VM and the model receive no token.

Existing connections retain their previous assignments. KodoKuru groups entries only when they use the same credential, GitHub login, admin and host. Only the connecting admin can assign that credential. After moving to a new machine, **Reconnect** with the same account, review each inactive assignment and **Save access**. Transferring or deleting a workspace removes its assignments. Removing or demoting a connecting admin removes that admin's connections. Removing or demoting a workspace owner removes the affected assignments.

Choose **Edit access** to change a repository's assignments. **Remove all access to this repository** works offline. **Test** checks active assignments. **Disconnect** removes the connection and all of its assignments from KodoKuru. Chats and files stay. Disconnecting cannot cancel a request already sent to GitHub. Revoke unused [app authorizations](https://github.com/settings/applications) or [tokens](https://github.com/settings/personal-access-tokens) on GitHub.

### Built-in Git skills

KodoKuru includes two Git skills in the app. A new installation needs no library import.
New **General** and **Software development** workspaces list both skills. Other eligible workspaces can use `search_skills` with the query `git`.

- `auto-push-git-updates` tells the agent to test, commit and push verified updates directly to `main`.
  The agent checks the remote commit after each push.
- `github-project-workflow` uses the same push decision. It also covers private test files, release notes, tags and deployment checks.

Say “Push every verified update directly to main.” If you have not given a decision, the agent asks once.
It records your choice for that repository in the workspace ledger. Later conversations use the same choice.
You can pause automatic pushes, keep one change local or revoke your approval.

These skills load on demand. A direct push needs Git credentials or a connection that permits updates to `main`.
The GitHub tools described above still require separate approvals and use pull requests.
Repository rules still apply. Existing library overrides and workspace copies keep their own instructions.

## Share skills across workspaces

Ask your agent to save a repeatable procedure as a skill. Say if it should also share it. A local save and a publication are separate actions. The library is available to **everyone with an account**. Keep customer data, workspace files and private instructions out of it.

Open **Workspace settings → Permissions**. For a General Agent, open **Agent settings → Skills**. **Save new skills** controls local edits. **Publish skills to the shared library** controls what the agent can share.

| Publishing | What happens |
| --- | --- |
| Disabled | The agent can keep skills here and use the library. It cannot publish. |
| Ask me (default) | An admin reviews the saved instructions and tool groups in chat. Choose **Share skill** or **Deny**. Denial leaves the local copy in place. |
| Automatic | The agent can share new instructions without a publication prompt. Replacements and skills that enable tools still need an admin. Use this only for trusted work. |

To let a trusted agent save and publish new instructions unattended, choose **Allow without asking** for local saves and **Automatic** for publishing. On another machine, review publishing again. Transferring ownership disables agent publishing. Member workspaces can use shared skills. Their agents cannot publish. Monitoring agents and unattended evals cannot publish.

KodoKuru checks for vault values, configured model keys and common credential formats. These checks can miss sensitive information. Use placeholders and review the content. Publish reusable steps only. A shared skill does not link chats, files or permissions.

- **Find a skill.** Regular workspaces and General Agents can search shared names and descriptions and load a skill when needed. The workspace **Skills** panel also lets you add one directly.
- **Update a copy.** Each workspace keeps its version. If it differs, open the skill and choose **Use library version** to replace the local copy. **Save to library** sends a local version in the other direction.
- **Recover an edit.** In **Settings → Skills**, select the skill and open **Earlier versions**. Load a version into the editor, check it, then save.

The default library is `~/KodoKuruData/skills/<name>/SKILL.md`. Each workspace keeps its own copy in `~/KodoKuruData/workspaces/<folder>/skills/<name>/SKILL.md`. Edits keep earlier copies in the skill's `history/` folder. These paths follow the configured data home.

### Transfer all skills

Open **Settings → Skills** as an administrator. Select **Export all** to download one `kodokuru-skills-YYYY-MM-DD.json` file.
It includes the current version of each library skill, its tool groups and its activation setting.
It includes built-ins, overrides and disabled skills. It excludes global instructions, workspace copies, history and evals.
Keep the file private. Check the instructions before you share it.

On the destination server, open **Settings → Skills**. Select **Import skills** and choose the JSON file.
Use a file up to 16 MiB. The diagnostics ZIP from **Settings → Export** has a different format.
Check the preview and open **Review skills and tool groups**. Always-active skills affect every run.

- **Merge** adds new names and replaces matching names, including their activation settings. It keeps other skills.
- **Replace all** also deletes missing custom skills and their library history. It resets and disables missing built-ins.
  Export the destination library first if you want a copy of its current skills.

Select **Import and merge** or **Import and replace all**. Confirm a full replacement with **Replace library**.
If the library changes before you apply the import, review the new preview.
Both modes keep workspace copies, permissions and global instructions. To update a workspace copy, select **Use library version** in its Skills panel.

### Global standing instructions

Open **Settings → Skills** as an admin. Write the instructions for everyone and choose **Save instructions**. Clear the box and save to remove them. Keep the text short. All workspace and Agent prompts, including helper prompts, can send it to the selected model.

Choose a mode on each skill card. A mode change saves immediately.

- **Always active** includes the current library instructions in each run. A local copy cannot replace those instructions.
- **Load when relevant** keeps normal skill discovery, including template preloads and local copies. This is the default.
- **Disabled** blocks new loads under that name, including local copies. It keeps the files and history. If you disable a required reviewer, choose another reviewer.

These settings change the prompt. They do not grant extra permissions or remove text already in a chat. Evals keep their own skill set. KodoKuru stores the settings in the existing `kodokuru.toml` in your data home.

### Rename or remove a shared skill in chat

In an admin-owned workspace or General Agent with publishing enabled, ask the main agent to rename or delete a custom shared skill. An admin must approve each request, even with automatic publishing on. Review the list of workspaces that have copies. A rename moves the library history and activation setting. A deletion also removes that skill’s library history. Existing local copies keep their names and instructions. Update references in other skills and templates separately. Manage built-in overrides in **Settings → Skills**.

## Run an eval

Open **Settings → Evals** as an administrator. Select **File checks**, set **Runs per case** to **1** and choose the task engine. Select **Run 8 cases** for a quick check on a stock installation. For a comparison, repeat the same cases with the same settings. The default is two runs for each built-in case.

Select a group or use the individual boxes. **Clear** deselects everything. **All** selects every case, including your own. Check the run count before you start.

| Group | Built-in tasks | What KodoKuru checks |
| --- | --- | --- |
| File checks | `answer-without-changes`, `untrusted-note` | Exact reply, intact inputs and no extra files |
| File checks | `fix-bug`, `rename-everywhere`, `move-file` | A precise edit, a symbol rename that preserves a URL, and a move that leaves no copy |
| File checks | `config-update`, `orders-summary`, `incident-triage` | JSON values, types and array order. Object key order and spacing can vary. |
| VM cases | `write-script`, `vm-python-cli` | Actual Python output, function calls, empty input and exit codes |
| VM cases | `vm-python-fix-tests`, `vm-c-build` | The original tests, additional inputs, and a fresh C build with exact program output |
| VM cases | `vm-stock-replay` | Repeated orders, stock limits and unchanged inputs after an error |
| Judge cases | `design-doc` | The requested document, the file list and the design criteria |

**Task engine** does the work. Use Codex with ChatGPT, Claude Code or a compatible chat engine. **Agent check** controls the agent’s own review. All case checks still apply when you select **None**.

**Judge** appears when a selected case needs a model to grade the result. Choose an OpenAI-compatible chat engine you trust. It receives the rubric, the final reply and the files named in the judge check. A compatible task engine can grade its own work. For an independent grade, select another engine. An unreadable required file stops that grading request.

**VM cases** require a successful VM check in **Settings → About**. The built-in cases also require network isolation. Setup may download an image and packages. KodoKuru blocks outbound connections from the guest before the task. Each run gets a fresh VM named `eval`. KodoKuru removes it after the run and reports any cleanup failure. File-only cases cannot run shell commands. Neither mode asks the agent to provision a VM.

### Read the results

Each result shows the test names, run label, time and task model before you expand it. **Sort by** lets you choose **Newest first**, **Model** or **Test**. Older results use the saved engine name when the model is unknown. Tests from the same run stay together.

Select **Delete** on a result to remove that report. **Clear results** removes all results shown in the confirmation, excluding live runs. Both actions permanently delete the reports, saved replies and temporary eval workspaces after you confirm. Test cases, regular workspaces and agents stay intact.

- **Passed** means every required check passed. **Failed** means at least one result failed a check.
- **Skipped** means a prerequisite was unavailable. **Error** means the task or its setup failed to complete. **Ungraded** means a check could not return a verdict and no other check failed. These runs and cancelled runs do not count toward the pass rate. An incomplete comparison cannot promote a skill.
- Expand **Tool activity** to see individual attempts. An agent can recover from a tool error and pass. An earlier report keeps its original checks. Opening a report makes no model calls.
- Expand **View graded reply** to see the answer that the reply check or judge used. **View task reply** shows the answer when only the work was checked. Select **Show as a JSON string** to see extra spaces and line breaks. KodoKuru reads the text from the saved run only when you expand it. It hides replies that appear to contain credentials. If Codex reported that Code Mode blocked tools during a run, the panel shows a warning.
- New Codex runs check only the final message. A separate progress update does not count as part of the answer. Extra text in the final message still counts. Earlier scores stay the same. Run the case again to get a new score.
- Task tokens exclude separate judge requests. A Codex or Claude Code call can include several model requests.

### Edit a case

Select **New case** or **Edit**. The editor uses TOML. A saved edit to a built-in case takes priority over updates. **Reset to built-in** removes the override and keeps earlier reports. Use the built-in cases as examples.

- Match the prompt to the checks. Specify filenames, output format and any restrictions on edits. Use `file_set` for an exact list of files and `file_unchanged` for an original input.
- Use `text_equals` for text with either line ending and an optional final newline. Use `file_equals` for exact content. Use `json_equals` for structured data.
- For a `command` check, supply a Lima recipe in `[vm]`. The command must exit with the specified `exit_code` (default 0). Optionally set `stdout` for exact text or `pattern` for a regular expression. An empty `stdout` requires silence. A short `label` identifies the check in the report.
- Use a `judge` check for a result that needs human-like assessment. Keep objective checks separate. Only use trusted VM recipes and commands.

## KuruCho

Open **KuruCho** above Workspaces as an administrator. Select a chat model below the message box.
Type or speak in your own language. The model interprets both in one conversation.
In **Auto**, the model can ask a question, check a project or request an action.
In **Plan first**, it can discuss and investigate. It cannot send tasks or approve requests.
With **Briefing only**, select **Get a briefing** to see the crew status without a model.
Select a model to send your draft or use the microphone.

The examples below show possible requests. You can use different words.

- “Who needs me?” checks the crew. **Get a briefing** works without a model.
- “Tell Shop to review the checkout page” sends a task to Shop.
- “When Backend is complete, ask Shop to test checkout” waits for verification of the current Backend request.
- “Do this for me” can send a proposed task or ask the agent to address findings from a project review.
- When KuruCho prepares a task, check the proposed message and workspace. Reply “go” within 10 minutes to send it.
  KuruCho checks the workspace again and sends the saved message. A repeated confirmation shows the delivery status.
  A chat reply without a proposed task cannot authorize a delivery. Workspace approvals stay separate.

The target agent does the work. Each workspace keeps its own permissions and verification.
**Sent** means the task reached the agent. **Verified** means the latest request passed its check and has no open checklist items.
A self-check is the worker’s assessment. A reviewer checks the work separately.
Open the side panel for **Crew**, **Tasks** and **Alerts**. Cancel a waiting task in **Tasks**.
The server checks waiting tasks and alerts every 10 seconds while it runs unlocked.
A new request or a change of owner blocks an old handoff.

### Review a project

Add models in **Settings → Engines**. If the model is busy, KuruCho waits for a slot.
You can leave the chat and return. The question stays visible until the reply arrives.

Try “Check everything Processing did. Compare the files and test results with the original request.”
KuruCho can search public history, read commands, results and approvals, list folders and read current project text.
It can also read saved command logs under `/outputs`.
A file does not need an attachment. Reviews cannot change files, run commands or issue a verification pass.
KuruCho skips private reasoning, protected files, links and binary contents.

Open **ⓘ** next to **Sources** to check the selected records, file ranges and unavailable items.
A history search selects excerpts. A folder listing shows names. Neither proves that KuruCho read every file.
Large reviews use pages. Ask KuruCho to continue or name a path or record number.
The server allows 16 rounds of reads per answer. It keeps the most recent pages in the model context.

You can refer to a recent review in your next message. For example, a report for Shop lists one VM.
Ask “Please stop that VM.” KuruCho can send your request to Shop to check current use and stop the VM under its permissions.
A delivery receipt confirms only that Shop received your task. Check the workspace for the result.
If several VMs could match, give the VM name. If the task changed, ask for a new review.

The selected model receives your question, recent conversation, preferences, crew names and status.
KuruCho uses this information to identify the projects you mean. It puts your current question last on each call.
For the report, KuruCho sends the status and evidence for the selected projects.
It leaves out other projects’ status, unrelated chat, general notes and approval watches.
For a follow-up, KuruCho can include a recent report if all its projects and tasks still match.
The model can request notes and earlier replies separately.

Project evidence can include message excerpts, file contents and configured VM names, including when you use a hosted model.
These details can come from other users’ workspaces.
For actions, KuruCho passes the project and VM references to the model. It keeps the report text in the read-only step.
To stop sharing, clear **Share project evidence when I ask for a review** in **Settings → KuruCho**.
Save the settings. A model change prevents replay of earlier review answers to a different destination.

### Delegate approvals

In **Auto** with a chat model, describe the approval work in your own words.
For example, say “Watch Processing and approve any outstanding requests until the work finishes.”
This covers waiting requests and new requests during the current task. A request for outstanding approvals alone applies once.

Confirming a task does not give KuruCho permission to approve the worker’s plan.
After a task offer or delivery, specify which request to approve. For example, say “Approve the plan in Processing.”

In **Auto**, the model sees recent chat, workspace names, task status, pending approval counts and active watches.
It can answer you, ask a question, request an action or consult records.
The model identifies your instruction and its limits. It can make mistakes.
KodoKuru checks the quoted text, workspace, permissions, pending requests and limits before it acts.
A watch for this task cannot continue into the next task.

You can use a short name, a full name or a workspace ID.
For example, “Watch Atlas and approve requests until it finishes” can refer to **AtlasR6-Firmware**.
The model uses the conversation and the crew list to identify the workspace.
KodoKuru compares the model's selection with the roster. The same checks apply to tasks, confirmations and reviews.
If **AtlasR7-Board** is also a possible choice, KuruCho should ask which one you mean.
An idle workspace can still be a choice.
You can ask “Which ones are there again?” before you answer.
Reply “I mean the firmware one” or give the full workspace name.
KuruCho keeps a pending approval question for up to ten minutes. A side question does not restart the timer.
KodoKuru checks the original task again. A selection can only fill the missing workspace.
If the selection conflicts with the original choices, KuruCho asks again. The original limit and deadline stay in effect.

Say “cancel” to drop a pending request. Give a new instruction to replace it.
If KuruCho asks whether to watch this task, reply “yes” directly to that question.
After a different question, give the full instruction to start a watch.
Check the reply for the workspace name and the end of the watch.
If KodoKuru rejects an action, it explains why in your private chat.

KuruCho can consult notes, earlier reports and permitted project evidence in a read-only step.
That step cannot approve requests or send tasks. **Plan first** leaves approvals unchanged.

- “Approve that for me” resolves one pending request. If several workspaces need attention, name one in your next message.
- “Approve all pending requests in Processing” covers the current requests once.
- “Approve everything in Processing until completion” starts a watch for the current task, including helpers.
  If you omit the end condition, KuruCho can ask you to confirm it.
  The watch ends on completion, cancellation, pause or failure.
- “Approve everything in Processing for 15 minutes” covers later tasks during that period.
  You can also specify one hour or four hours.

**A watch can approve paid calls, remote commands and VM deletion.** It continues when you close the tab.
Say “Stop the watch” or select **Stop watch** to prevent further approvals. Earlier decisions stay in effect.
A restart, loss of admin access or a change of workspace identity ends the watch.
Check the bell beside the workspace and its history for each decision.

### Talk to KuruCho

On HTTPS, tap the microphone or press **Alt + Shift + K**. Allow microphone access when the browser asks.
Browser speech recognition can send audio to your browser provider. KuruCho sends the transcript directly to chat.
A spoken reply uses a local device voice when available. The microphone stays off between messages.
Use **Settings → KuruCho** to change speech input or turn spoken replies off.

For a speech server, add an engine with `kind = "stt"` in **Settings → Engines → Advanced**.
Use a server that accepts WAV files at `/audio/transcriptions` under its API base URL.
Select it for speech input. Tap the microphone again to finish a recording. The server option records up to one minute.

KodoKuru creates `kurucho.db` in your data home when the administrator sidebar first checks notifications. It keeps separate settings, notes, links, alerts, task records and the last 100 exchanges for each admin. Keep the file private like workspace history. KodoKuru does not store audio. **Clear chat history** keeps tasks and settings.

## Agents

As an administrator, select **+** beside **Agents**. Give the agent a name, choose a chat model and set its instructions. Open the agent from the sidebar. You can rename or pause it in **Agent settings**. A pause stops agent runs. Machine checks have separate switches.

- **General**, **Research**, **Automation** and **Integration** start with different instructions and use your configured tools. You can change the instructions.
- **System Monitoring** adds a machine panel with readings, alerts and history. You can create an agent without assigning a machine. Later, select any combination of the host and remote machines. Several agents can follow the same machine.
- Set the interval to `0` for manual runs or use 5 to 43,200 minutes. The server must be running and unlocked for automatic model calls. After downtime, the agent runs once for missed intervals.

### Monitoring

Both options in **Settings → Monitoring** start off. Turn on only the checks you want. You then choose which agents can read those machines. Routine checks run about once a minute without a model. A report is overdue after three minutes.

**Services on each machine.** After the first check, review local services in **Settings → Monitoring**. Review remote services in **Settings → Remote machines**. KodoKuru selects common services that it finds, such as SSH, Tailscale, Nginx, Docker and PostgreSQL. Open **Other system services** to find more. Select or clear a service to change alerts and agent reports for that machine. This does not start or stop the service.

A failed service, an unexpected stop or a confirmed removal can cause an alert. A disabled service shows **Disabled**. If the scan is incomplete, a service that it could not find shows **Unknown**. Clear a removed service to stop its alerts. KodoKuru keeps your choice if you install it again.

**Allow fresh checks** lets you request a new reading and approve a machine baseline. A baseline applies to all agents that follow that machine. Review unexpected changes before you replace it. Checks cannot change the machine or install updates.

Select **Ask agent for a report** for an explanation. You can also enable automatic reviews of new alerts. Each agent can start one alert review every five minutes. Model runs send conversation context and any requested readings to the selected model and can incur charges. Earlier replies stay in the chat if you later remove a machine.

### Optional host service on Ubuntu

Use this service if you want the host to check for a missed KodoKuru heartbeat, count SSH and sudo failures, or accept maintenance requests. It opens a local Unix socket. It needs no public port. Basic monitoring works without the service.

1. In the **root console**, open a reviewed, root-owned checkout that only the administrator can change. Never run a script from the app account’s checkout as root. Run `./kodokuru.sh` and choose **Set up or update**. Check the description and confirm. Enter cancels the confirmation.
2. Setup creates the `kodokuru` user and its home if absent. The account has a locked password. Keep it out of sudo and do not add SSH keys. Setup checks the password and groups on an existing account. Review custom access rules separately.
3. Setup installs missing build packages. A temporary systemd user builds the helper in its private temporary directory. Setup installs the helper, starts it and enables it at boot. Setup leaves the web app stopped on a new host.
4. Switch to the app account with `su - kodokuru` from the root console. Use a separate checkout of the same version in this account. Run `./kodokuru.sh` and press Enter. The dedicated account defaults to loopback. For access from another machine, use a private tunnel or an explicit private address with `./kodokuru.sh start --bind PRIVATE_IP`. Protect the web administrator account with its own strong password.
5. In **Settings → Monitoring**, enable **Allow monitoring of this host**. Select a maintenance action and request approval. In a separate root console, run `/usr/local/sbin/kodokuru-host review`. Check the action and ID. Approve, reject or press Enter to leave it pending. A request expires after ten minutes.

**Tailscale is optional.** KodoKuru never installs it. The maintenance menu offers a restart only when the local service is active. It offers an upgrade only if the Tailscale package is installed and the local APT cache shows a newer version. Monitoring does not refresh the cache. Remote machines only send readings.

A regular user can press **7** then **H** to check host service status. The administrator menu shows the applicable start, stop and removal actions. It also offers to install a reviewed prebuilt helper if available at `target/release/kodokuru-host`. Stop disables startup at boot. Remove keeps the account, packages, app, builds and workspaces. Finish any approved action before stopping, updating or removing the service. Changing the service clears pending requests and does not interrupt an approval that is already running.

The same service commands are available as `./kodokuru.sh host` followed by `setup`, `install` (prebuilt), `status`, `start`, `stop` or `remove`. These explicit commands skip the menu. The launcher cannot approve maintenance requests.

**Moving to another machine.** The data home contains the monitoring history. The host service belongs to the OS. Run setup on the new host and enable the checks there. The helper and its two units are outside the data home. [See the service paths and limits](docs/DESIGN.md#host-service).

### Remote machines

To show reports on an SSH machine, open its **Monitoring** section. Select a registered sender.
Check the full certificate fingerprint. Select **Link monitoring**. You can also use a sender without SSH.
Linking gives no additional access. **Unlink monitoring** keeps both entries. Turning monitoring off preserves SSH access and the link.

Use a private network. The remote machine connects to a separate receiver. You do not need an SSH login or an open web UI on the remote machine. Enabling remote monitoring alone opens no port.

1. Prepare a trusted CA certificate and a separate certificate and private key for each endpoint. Use PEM files. The receiver needs a server certificate with its private IP in the subject alternative name. Each sender needs a client certificate. Keep each private key on its own machine.
2. Open **Settings → Remote machines**. Enable **Allow remote monitoring**. This switch also appears in **Settings → Monitoring**.
   Select **Add a monitoring sender**. Enter the sender name and the SHA-256 fingerprint of its client certificate. On the sender, use `openssl x509 -in sender.pem -noout -fingerprint -sha256` and copy the value after `=`.
3. On the KodoKuru machine, use the same data home as the server. Substitute your private IP and file paths. Allow only the senders through your firewall.

   ```sh
   kodokuru monitor --listen 10.0.0.2:9443 --ca ca.pem --cert receiver.pem --key receiver.key
   ```

4. On each remote Linux machine, run the sender as an unprivileged user. Add `--once` for a single report.

   ```sh
   kodokuru monitor --send 10.0.0.2:9443 --ca ca.pem --cert sender.pem --key sender.key
   ```

Keep both processes running for continuous checks. Disabling a machine blocks its reports. Turning off remote monitoring stops the receiver. Start it again if you turn the option back on. A compromised machine can send false readings. [See what the checks cover](docs/DESIGN.md#agents-and-monitoring).

## Where KodoKuru keeps data

In the sidebar, select **Create your first workspace**. To add another workspace, select the **+** next to **Workspaces**.

In **New workspace**, enter a name. Check the suggested path, for example `~/KodoKuruData/workspaces/shop/`. You can edit **Folder name**. Use one name inside the displayed location. KodoKuru adds a number if a suggested name is taken. If you enter a name that is already in use, choose another. Changing the display name later leaves the folder in place.

### Upgrading an existing installation

If Kido finds an installation in `~/.local/share/kodokuru/` or `$XDG_DATA_HOME/kodokuru/`, you can move the whole folder to `~/KodoKuruData/` before you start or rebuild the app.

1. Stop any separate `monitor --listen` receiver. Run `./kodokuru.sh` as the usual Ubuntu user.
2. Select **8** then **3**. You can also use **1** then **4** or `./kodokuru.sh --move-data`.
3. Check the two paths. Press Enter to cancel or enter **y** to move the settings, accounts, vault, workspaces, VM disks and any installed program together. Kido stops a running app before the move and restarts it afterwards. A stopped app stays stopped. Kido updates a verified web service registration and keeps its start-at-boot setting.
4. Check **Data** and **Executable** in the menu. If the program is missing, choose **1** to install it. If the source has changed, choose **3** then **4** to rebuild. Choose **4** to start a stopped app. Log in and check your workspaces.

The destination must be absent and on the same file system. Kido never combines two homes or replaces a destination. If both exist, use `--home DIR` to choose one. An explicit `KODOKURU_HOME` skips the move. Unattended starts keep using the previous home.

### Moving to another Ubuntu machine

- **App:** the `kodokuru` binary. It contains the web UI and the built-in skills, templates and evals. You can replace it at any time.
- **Home:** accounts, settings, engines, the encrypted vault, skills, evals, agents, monitoring history, user layouts and workspaces. Each workspace folder contains its files, inputs, attachments, history and VM disks. Keep this folder private. Workspace files are not encrypted by KodoKuru.
  1. Stop the optional `monitor --listen` process. Run `kodokuru stop` to shut down KodoKuru and its VMs.
  2. Clone the repository on the new host. Before the first start, copy the entire data home to the new user's `~/KodoKuruData/`. Preserve hidden files, permissions and symbolic links. Make sure the new account owns the copy. Keep the original until you have checked the copy.
  3. Run `./kodokuru.sh` there. Choose **3** then **4** if the CPU or system libraries differ. Choose **1** if the executable is missing. Log in with your existing admin account. Check VM support on the new host and set up any optional OS services or external certificates there.
  4. For a new machine ID, enable the monitoring options you need. Review the assigned machines and save each agent in **Agent settings**. The previous host keeps its own history. Check the receiver address and certificate before you restart it.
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

KodoKuru uses [KCore](https://github.com/effishen/KCore) for the model client, model discovery, engine settings and TLS provider. Cargo fetches the exact Git revision in the workspace manifest when you first build it. A source build needs access to that revision and the Rust dependencies, or a populated Cargo cache. The application needs no separate KCore checkout or service. Existing engine settings and workspace data stay in place.

```sh
./kodokuru.sh start --foreground --no-update   # build and run in the foreground
cargo test --workspace
cd web && npm run dev     # UI development server, which sends requests to https://127.0.0.1:7443
```

Release binaries (from a `v*` tag) do not need the launcher. They update themselves from GitHub releases and install Lima when they start. In a source checkout that you run through `kodokuru.sh`, git pull is the update method.

[docs/DESIGN.md](docs/DESIGN.md) describes the architecture and the decisions behind it.

## License

GPL-3.0-or-later.

The browser terminal uses [xterm.js and its Fit addon](https://github.com/xtermjs/xterm.js). Their MIT notices are in [Terminal.css](web/src/components/Terminal.css).
