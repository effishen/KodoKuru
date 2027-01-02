# KodoKuru design

KodoKuru is a local LLM harness. It is a server that you run on a Linux machine. It gives local (or remote) models a structured method to do work. In each workspace, one agent works with tools and with skills that it loads when necessary. The agent works in isolated environments. It can give a self-contained job to a helper with a new context when this helps. A web UI shows all the work. This document records the architecture and the decisions behind it.

## Goals

1. **Work like a strong, careful agent**, also with smaller local models. The agent makes a plan, keeps a checklist, does one thing at a time, verifies with evidence and reports honestly. The harness enforces what it can. The capability of the model is still the upper limit.
2. **Never limit the model or change its configuration without telling the user.** The engine settings of the user go to the server with no change. The user can see and adjust each limit that KodoKuru applies. If KodoKuru cannot do something, it refuses and gives the reason. It does not find a different method without telling the user.
3. **One agent, not an organization chart.** The user talks to one agent in each workspace. The agent loads skills when a task needs them. It gives work to short-lived helpers only for independent checks, exploration that needs a large context, or work that can really occur in parallel. The UI shows all of it.
4. **Independent of the domain.** The same core does software development, reverse engineering and system monitoring. Templates, skills and tools change. The core does not change.
5. **Isolated, portable workspaces.** Each workspace is one folder. To move a workspace, copy its folder.
6. **Robust.** KodoKuru continues after restarts, engine outages, cut generations and context limits. It does not lose work. It does not report success that nobody verified.

## KuruCho as the administrator's representative

The administrator types or speaks in one conversation. Both paths use the same chat endpoint.
The selected model interprets the request, including references to earlier work.
A list of verbs missed clear requests. Removing an entire report from the conversation also removed its subject.
The server must check exact resources and permissions without assigning a meaning to the user's words.

- Send every chat request to the selected model. Include recent conversation, crew, task status, watches and open choices.
  Supply the roster and status as context. Send the administrator's message separately as the last user message.
  Only the administrator's message can authorize a new action. The JSON supplies context.
  Use the same queue for native and text tools. Accept a normal answer or a question.
  Without a model, offer the crew briefing and explicit controls. Never run a text command or switch modes on failure.
  Plan first permits only answers and reads.
- Resolve a workspace reference once in the model call. Give the model the roster and recent subjects.
  A short name can omit a revision, a suffix or the start of a name. Context can identify a workspace without a name.
  For approvals, tasks, confirmations and reviews, compare the selected entries with all candidates the model reports.
  Accept only exact roster IDs or unique full names in these fields. Never search the conversation for a workspace name.
  Ask about conflicting or ambiguous choices. Keep the scope, original choices and expiry through a failed selection.
  Recheck the roster after a wait. A change must not transfer an action to another resource.
- Use `read_context` for notes, earlier reports and project evidence. The model selects targets and depth.
  Check project sharing, the model destination, workspace identity and access before reading.
  Limit page reads to the selected workspaces. Exclude private reasoning, rewound records, links and protected files.
  Redact known secrets. Show the sources and gaps with the reply. No read operation can dispatch work or grant authority.
- End each model call with the current question as a separate user message. Apply this rule to retries and each page of a review.
  Use the complete roster to resolve references in conversation. A status summary alone cannot establish what an agent did.
  After selection, build fresh context from the checked workspace IDs. Include only their status, updates and requested evidence.
  Keep the time, mode and administrator's reporting preferences. Leave out open actions, watches, general notes and unrelated history.
  Reusing the conversation data can make an old request look current. A wording filter cannot resolve references reliably.
  Let the model request the previous report for a follow-up. Check project identity and the current task for every source first.
  Never reuse a combined report for just one of its projects. Use only the selected projects' page positions to continue reading.
  A lookup without a project can read notes and permitted earlier conversation. Neither path can authorize an action.
- Store the reviewed workspace and its configured VM names with the sources. Give Auto structured references for a follow-up.
  Keep report prose, project records, notes and script content out of calls that can act.
  A name identifies a resource. It does not prove that the VM is running.
  Give the model a list of VM names from the permitted review. Require a separate VM selection for an action on that VM.
  An assignment to the same workspace with an empty selection uses only the administrator's own instruction.
  Route a request about that VM to its workspace. The worker checks the current state, permissions and safety before acting.
  Ask for a choice when a reference is ambiguous. Reject stale or mismatched references.
- The model identifies a direct assignment, a draft, a missing target or a follow-up to a review.
  Bind each operation to the current message. Preserve the user's request and evidence references for a review follow-up.
  An offer waits for the administrator. A dependency waits for another workspace.
  Use one optional dependency with the source ID, full name and required result. Reject incomplete dependencies.
  The server checks IDs, owners, request numbers and delivery receipts.
  Keep execution and verification in the target. Report delivery separately from completion.
  A confirmation applies to one recent proposal. Send a saved draft unchanged. Preserve a single quoted message.
  For a prose offer, the model prepares the task and identifies its target when it makes the offer.
  A text answer alone cannot create a task. Repeated confirmations return the receipt.
  A pending card can appear as soon as the worker receives the task. A task confirmation gives no approval authority.
  While the model has a task offer or receipt, require separate evidence for a single approval action and its subject.
  Check both excerpts against the current message. Keep the original card open if the check fails.
  The model interprets the request. The server has no list of confirmation words.
- The model interprets approval authority and limits once. Require structured scope and evidence from the current request.
  Check that the action agrees with the declared permission. Check quotes, supported durations and exact resource identities.
  For timed watches, check digits against the original unit that the model identifies.
  A single request covers one original card. A group covers the original pending cards.
  A task watch cannot cross a task boundary. A timed watch can cover later tasks during its approved duration.
  Save each watch before it processes cards. Reject mixed actions, stale requests and invalid data.
  Keep the reason in the private conversation. Exclude raw tool arguments.
- Give the model explicit operations for selection, confirmation and cancellation. Keep original choices for up to ten minutes.
  A name can fill a missing target only. A side question invalidates a short confirmation of wider authority.
  The model must report unconditional consent to confirm the proposed scope. Punctuation cannot identify consent.
  Check permissions, the model, conversation and workspace again after the wait.
  The model can misinterpret an instruction. The server can check limits and identities but cannot prove the meaning of free text.

### Build and verification

Use the development VM with Rust, Node and Chromium. First test model requests and resource binding with an isolated server.
Capture both calls for a single project after an unrelated approval question. Check that the report receives only that project.
Repeat with several projects, a follow-up, an empty reply, more pages and a notes request. Check the last message each time.
Test a short name before a joined revision in all four paths. Compare IDs and names with the same message.
Test several candidates, conflicting selections, refusals, changed tasks, changed cards, private projects and malicious evidence.
Repeat with an indirect reference and a different language.
Check repeated confirmations, missing models, Plan first, speech and typed input. Run the web build and the Rust tests.
Run `cargo test --locked -p kk-server --test kurucho` for the conversation tests.
For the optional live tests, set `KK_TEST_CHAT_URL` and `KK_TEST_CHAT_MODEL` to an authorized test endpoint and model.
Run `cargo test --locked -p kk-server --test kurucho live_model_ -- --ignored`.
The tests use disposable projects. Only the selected model receives the sample messages.

## Personal settings, KuruCho and remote access

Users can change three text sizes and ask for a notification when they leave the tab.
Administrators can use existing SSH servers and delegate approvals for a specified workspace.
These features use the existing account settings, workspace approvals, encrypted vault and KuruCho database.

- **KuruCho.** Reserve one pending question per administrator. Wait in the engine queue before the model timeout starts.
  Check the question, engine, permissions and current project status again when the slot becomes available.
  A restart interrupts the question. Retrying the task could send it twice.
- **Approval watches.** Recognize an explicit request in the administrator's own question. Resolve one workspace and a limited duration.
  The server checks pending cards immediately and during its regular checks. Resolve the original cards without edits.
  Record each decision in the target history and show alerts in KuruCho.
  Stop on cancellation, expiry, restart, loss of administrator access or a change of target identity.
  A plain answer and project text cannot start a watch. Only a checked operation can start one.
- **Appearance.** Save the interface, chat and terminal sizes with the user's layout at `/me/ui`.
  Bound each value and preserve the existing defaults. Use CSS variables and the xterm font option.
- **Notifications.** Ask for browser permission only after a click. Use live public replies and a private KuruCho event.
  Exclude tool activity and history. Keep the content private. Open the source chat on a click.
  Notifications require a connected browser. No external push service receives conversation data.
- **Remote machines.** An administrator registers an SSH target, a pinned host key, an optional jump host and workspace grants.
  Keep secret material in a reserved vault entry. Give the agent a named command tool and a list of permitted operations.
  Each command needs approval and a fresh grant check. Keep monitoring, fixed diagnostics, operator commands and full shell access distinct.
  The remote account must enforce its own privileges. Local file protections cannot limit a remote shell.
  Use the existing authenticated terminal for manual access. Keep terminal contents out of history.
  A remote connection has no VM disk or lifecycle operations. A VM recipe would give imported files too much authority.
  A dedicated relay VM is optional because OpenSSH can connect directly.

Build on Linux with stable Rust, Node.js 22 and OpenSSH. Use an isolated server and temporary keys for tests.

1. Test contention with one occupied slot, release and cancellation.
2. Test the workspace binding, confirmation, expiry and audit trail of watches.
3. Build the web app and check sizes, persistence and notifications in a browser.
4. Test SSH pins, access checks, direct and jump connections, revocation and terminal sessions.
5. Run the full test suite and check the delivery files.

### SSH credentials and remote monitoring

An admin can choose a generated key, an existing OpenSSH key or a remote account password.
The key can have a passphrase. Keep the original key and its passphrase together in the encrypted vault for unattended use.
Existing entries have no password or passphrase and continue to use their saved keys.
The admin password for opening a terminal remains separate.

- Validate the key with `ssh-keygen` before saving it. Restrict each SSH connection to its selected login method.
- Use OpenSSH askpass for a single prompt. Give each hop a separate, short-lived socket in the private session directory.
  Keep passwords and passphrases out of command arguments, environment values, SSH configuration, logs and API responses.
  A second login method could send a credential to the wrong prompt. Disable fallback and keyboard-interactive authentication.
- Use the same connections for a test, a terminal and an approved agent command.
  Keep host key checks and access checks in place for each use.

Show SSH connections and monitoring senders in **Remote machines**. Share the installation switch with **Monitoring**.
An admin can link a remote sender by its certificate fingerprint. Names can change or repeat.
Store only the association with the SSH machine in the vault. Leave reports and service settings in the monitoring database.
A link grants no permission. Disabling monitoring keeps SSH available. Removing SSH preserves monitoring and history.

### Portable workspace update

Open **Export Markdown** from one workspace menu or its settings. The current workspace supplies the only ID.
Give the user a choice of memory, progress and history sections. Keep global diagnostics separate.
Start with the ledger, checklist, task board and latest check. Offer saved facts, the latest context summary,
delivery names, test definitions and a choice of recent or full chat history.

1. Add a read-only Markdown endpoint under the workspace. Check access and reject unknown or empty selections.
   Use the existing workspace records and public history. Exclude rewound chat, helpers, reasoning, prompts, file contents and tool logs.
   Remove known secret values. Label each record with its source, time or status where available.
2. Add the workspace controls. Preview the exact Markdown as plain text. Download a UTF-8 file without contacting an external service.
   Warn that selected records can contain private text. Keep unsaved settings intact.
3. Use the development VM to check the selected sections, chronology, secret removal and isolation with two users.
   Download a real file on desktop and mobile. Compare it with the preview and check the diagnostic ZIP separately.

### Workspace replies and access in the sidebar

Show the signed-in user which workspaces have an unread reply and which workspaces each one can read.
Use the main agent's final reply notification. An idle status alone can also mean a stopped run.
Save the public reply sequence and each user's last read sequence in the existing workspace database metadata.
Start with new replies only. A conversation rewind removes the marker if it hides that reply.

Return the unread sequence in the authorized workspace list. Acknowledge only that sequence for the current user.
Keep the marker across reloads. Clear it when the reply is in view in the focused chat.
Keep active status indicators and notification preferences independent.
Show only available outgoing references under **Reads**. Keep incoming access in Workspace settings.

In the development VM, test the database and HTTP routes first. Check two accounts and late acknowledgements.
Then build the web UI and server. Check switching chats, scrolling, hidden tabs and settings on desktop and mobile.
Test long names, changes to access and both color themes.

### Notifications by source

Keep each administrator's alert history in the existing private desk. Start observation with the sidebar.
Give each alert a stable ID and a source. Keep old targeted alerts with their workspace or agent.
Show errors, inactivity and approvals beside the affected workspace or agent.
Record a successful delegated approval there even if the watch acts before the next status check.
Keep watch changes, task dispatch and KuruCho replies beside KuruCho.
Use the existing unread reply indicator for ordinary workspace replies to avoid duplicate notices.

Fetch counts for the sidebar. Load the details for one source when the user opens its notifications.
Mark only the listed IDs for that account and source. Preserve unread notices when the read history fills up.
A visible reply clears its reply marker. Opening or closing a notification list leaves it unread.

Track a pending approval by its workspace and approval ID. Match it to the live card even when two cards arrive together.
Remove the pending notice when the card ends. Keep the decision in chat.
A delegated decision creates a separate notice in the workspace.
Keep alert IDs unique after a card closes. A late read must never apply to the next card.

When a focused chat opens, mark only visible completion and information notices through the last observed ID for that source.
These include agent replies, approvals that KuruCho handled, watch updates and successful task delivery.
Keep unanswered requests, errors and blocked tasks visible. Recheck the type and filter when an acknowledgement arrives.
Clear the input reminder when the user sends the next request. Clear an inactivity reminder when work resumes.
Test two simultaneous requests, both approval outcomes, delegated decisions and a late chat acknowledgement.

Test two workspaces, two administrators, a member, a direct approval and a watch.
Check a late read action, a reload and the two sidebar layouts in the browser.

### Choose notification types

Let each user choose which notifications appear in **Settings → Notifications**. Keep the current defaults after an update.
Give administrators separate choices for approval requests and decisions that KuruCho makes for them.
Keep watch changes and task delivery updates with KuruCho. A filter must never start, stop or authorize work.

Give each new notice a type when the event occurs. Recognize the previous fixed formats only when loading older records.
Keep unrecognized notices available under a separate choice. Store hidden types in the administrator's existing desk.
Update only the requested types with `PUT /kurucho/notifications`. Use the same filter for counts, lists and read actions.
Keep the original notices and read flags. Deleting muted events would lose the approval history.
A failed save must leave the controls usable and show an error.

Keep reply preferences with the existing account settings in `/me/ui`. Let users hide a sidebar marker independently of background notifications.
Distinguish workspace, standing agent and private KuruCho replies. Check the source before changing the tab title or sending a desktop notification.
Use the server name first in the browser title, followed by ` | KodoKuru`. If there is no name, use `KodoKuru`.
Append one temporary reply indicator when the tab is in the background. Remove it on return.
Keep live status, approval cards, access rules and the original browser permission check.

Use the existing development VM. Test the typed events and two administrator accounts first.
Then test old records, a delegated approval, stale reads, restored choices and member access through the API.
Build the web app and server. Check the counts, lists, reloads, background replies and settings on desktop and mobile.

### Status colors and chat shortcuts

Use red for approval requests and other items that need attention. Use green for completion and unread replies.
Keep the words and counts visible for users who cannot distinguish the colors.
If both states apply, keep the red action indicator and the green unread label.
Apply the selected notification types before assigning a color to a bell.
Test the result in light and dark themes with a pending approval and an unread reply.

Use the shared chat composer for both chats. Always request the Enter key on the virtual keyboard.
Check the key label separately from the shortcut. Test a phone that requests the desktop site and reports a large screen.
A narrow window on a PC must still support Enter to send. Plain Enter on a phone inserts a line.
Use Ctrl+Enter to send and Shift+Enter to insert a line. Keep the button available.
Test text composition, held keys, blocked sends and both input modes on the same builds.

### Chat display and text size

Use **Compact** as the default in Settings → Appearance. Save the choice with each account through `/me/ui`.
Use **Detailed** to keep each assistant message in the chat. KuruCho already shows one answer per turn.

Send the account ID of the open page on each layout request. Compare it with the signed-in account before reading or saving settings.
If another tab changed the login, reject the stale request and refresh the account. Test two tabs with different views and font sizes.

In Compact view, show all progress messages and the Thinking text that the engine supplies for display.
Keep tool calls and system details in closed groups. Opening a group to show progress would also open the tool list.
In `chatProgress`, track each agent and request separately. A tool call can accompany the text or follow it.
Keep progress visible during streaming, waits and retries. A draft answer can still fail a completion check.
At verification, the time summary or the end of the run, fold progress into **Processing**. Keep the answer visible.
Let the user reopen the group to see the messages and tools in order. Keep completed groups closed when another task starts.

Keep the last text visible if the agent stops without a separate answer.
Keep questions, pending approvals, warnings, incomplete replies and downloads outside the group.
Preserve a single reply that contains both progress and an answer. A text filter could hide an answer in any language.
Change only the display. Keep the event log, model inputs, verification, unread status and tool execution intact.

Set interface, chat and terminal sizes in 0.5 px steps. Use the existing limits and defaults for all three sliders.
Apply the same step when reading the saved values. Preview the sizes immediately. New terminals use the selected size.

Use the development VM. First test the event rules in Node. Then build the web app and KodoKuru.
Test live updates, expansion, approval and interruption on desktop and phone. Check both views, reloads and account isolation.
Verify the font steps, limits, preview and reset.

### Chat history

A long request can fill many pages of events but occupy one closed **Processing** row.
Counting more events per scroll still leaves the reader at the same place.
Download recent requests together when a workspace or agent opens and when the reader scrolls up.
Use the existing event cursor. Keep the newest reply in view and preserve the visible row when adding earlier messages.

For chat pages, count user requests and incoming workspace questions for the main agent.
Limit the number of events and bytes per page. Large tool arguments and results can fill a page before the preceding message.
Include a short preview of large arguments when possible. Keep the sequence, call ID and error status.
Fetch the full arguments and result when the reader opens that tool.
Check the response against the selected event. Allow a retry if the read fails.
Combine consecutive pages of a long request within a bounded window. Keep the cursor and the same access checks.
Keep full event reads and live replay separate from chat pages. Do not change the stored events.

Use the development VM. Test the history API first. Then test a completed request with hundreds of calls in the browser.
Check scrolling, expansion, a failed read, a workspace change, a live reply and both display modes.

### Unsent chat drafts

Keep the text and attachments when the user leaves a chat. Use the same rule for KuruCho text.
The signed-in app owns one draft per workspace ID and one for KuruCho.
Each composer subscribes to its draft. An upload or send updates the original draft even if the user switches chats.
Keep the upload in the existing workspace Attachments folder. Check its path, size and modification time before sending or removing it.
A failed send keeps the draft. A successful send clears only the submitted content. Voice input leaves typed text alone.

Use temporary `sessionStorage` in this tab for the text and file metadata. Separate each server instance and account.
The tab can restore a draft after a reload. Mark interrupted uploads for reattachment. Keep drafts in memory if browser storage fails.
Clear the tab’s drafts on logout. Remove the draft when the user deletes its workspace.
Account layout settings would send unsent text to the server. Saving file contents in the browser would duplicate large uploads.

Use the development VM. Test the draft state with Node 22 and the attachment checks with the server tests.
Build the web app and server. Test desktop and phone navigation, reloads, account changes, duplicate names and late responses.

### Sidebar activity

Label the sidebar **Engines**. Notify the browser when requests start and finish, including early exits.
Use the live count to animate busy engines only. Keep the count visible with reduced motion.
Preserve the existing access filter for shared engines and the usage dialog.

Separate live activity from the slot limit. Ordinary chat and transcription use the shared queue.
Codex and Claude Code run full agent turns. Media tools also report activity without taking a shared slot.
Report a null capacity when a slot limit does not apply to all callers. Keep the actual activity count.
If the user lowers a limit during a run, show the active count separately from the new limit.
Test three active runs, one busy slot, a waiting request, cancellation and idle engines.
Compare the chip, its accessible name and the usage dialog during live updates.

Build and check these changes in the Linux environment above.

1. Check vault compatibility, key import, invalid input and secret handling.
2. Test direct and jump connections with temporary credentials. Check approval and terminal access separately.
3. Check that only registered remote senders can link. Test unlinking and the monitoring switch.
4. Check the screens on desktop and mobile. Test busy, idle and reduced motion states.
5. Run the workspace tests and compare the delivery with the tested files.

### Approval watches for the current task

A task starts when the main agent processes a request. It includes steering and helpers until the run returns its answer.
Each task gets a new ID, even if the same worker starts another request immediately.
The workspace copies this ID to approval cards. It clears the active ID before it publishes the final reply.

KuruCho captures the active task when the admin asks for a watch. Older clients can still confirm a proposed watch.
A completion watch cannot start on an idle workspace or transfer to a different task.
At approval time, check the active ID and the card together under the workspace locks.
Stop on completion, pause, cancellation or failure. Keep the existing restart and owner checks.
Timed watches still cover later tasks during their selected duration.

Test a pending request, a second request in the same task, cancellation and an immediate new task.
Reject a stale proposal. Keep manual approval available for every request outside the watch.

## Hierarchy

```
Machine (one KodoKuru process for each home folder)
 ├── Engines catalog       chat, tts, image, stt, embeddings — global
 ├── Skill library         built-ins (in the binary) + user skills (home/skills)
 ├── Templates             built-ins + user templates
 ├── Evals                 built-ins + user cases (home/evals), results
 └── Workspaces            isolated from each other
      ├── Environments     0..n (none / host / lima), recipe in the workspace
      ├── Skills           copies of the skills that this workspace uses
      ├── Agent            the one agent that you talk to, plus short-lived helpers
      ├── Task board, world state, checklists
      └── Event log        all events, append-only (SQLite)
```

The "Workspace → Project/Chat" structure of HarnessyXO became "Workspace/Project → Agent". The isolation unit is the workspace. It has one conversation with one agent.

## Locations

| | Contents | Lifecycle |
|---|---|---|
| **App** | `kodokuru` binary: server, web UI (embedded), built-in skills, templates and evals | You can replace it at any time. It never writes to its own folder. |
| **Home** | `kodokuru.toml`, `engines.toml`, `vault.json`, `skills/`, `templates/`, `evals/` (+ `evals/results/`), `machines/<id>.toml`, optional `machines/monitoring.sqlite3`, `workspaces/`, `logs/`, `run/` | Portable: copy it to move KodoKuru. |
| **Cache** | Lima installation, Ubuntu base images (the Lima download cache), short `LIMA_HOME` folders with links to the VM data, temporary files of the VM check | Disposable: KodoKuru downloads or makes again all of its contents. |

Settings for each machine (VM CPU limits, port overrides, TLS certificate) are in the home folder, in `machines/<machine-id>`. KodoKuru gets the machine id from `/etc/machine-id`. Thus a copied home folder uses the correct settings on each machine, and it starts with the default settings on a new machine.

The home folder and the workspaces have a **schema version**. A newer KodoKuru upgrades older data. It makes a backup of the configuration first. An older KodoKuru refuses newer data, and does not damage it.

## Workspace folder

```
<workspace>/
  workspace.toml   id, name, template, schema version, settings (policies, limits)
  kodokuru.db      event log + projections (SQLite, WAL)
  files/           the project files — mounted read-write at /workspace in VMs
  inputs/          files that the agent can read but not change — read-only at /inputs
  outputs/         full command output and tool results that are too large, readable at /outputs (limit: 300 files / 2 GiB)
  checkpoints/     content-addressed file snapshots to go back to
  debug/requests/  exact request bodies, only while "capture requests" is on
  skills/<name>/   SKILL.md for each skill that the workspace uses (copied in, so the folder works on all machines)
  claude/          Claude Code engine only: the Claude Code transcripts of this workspace (projects/) and its skills plugin
  envs/<name>/     env.toml recipe + lima/ (the Lima data: the VM disk, its configuration and ssh key)
  attachments/
  .lock            held while the workspace is open; prevents two KodoKuru processes from sharing it
```

## Security

- **The vault works like Proton.** A random 256-bit master key encrypts the secrets (XChaCha20-Poly1305). KodoKuru keeps the master key wrapped one time for each **admin**. The wrapping key comes from the password of that admin (Argon2id, 64 MiB, 3 passes). KodoKuru also keeps the master key wrapped one time with a key from the **recovery key**. The disk contains only ciphertext, salts, wrapped keys and password hashes. An incorrect password fails authentication. A password change wraps only the master key again.
- **Users and roles** (`vault.json` version 2; at the first start, a version-1 vault becomes one admin with the name `admin`):
  - Each user has an Argon2id password hash. **Admins** also have their own wrap of the master key. Thus the password of an admin unlocks KodoKuru after a restart. **Members** do not have a wrap. They can log in only while KodoKuru is unlocked, and their password can never decrypt anything. While KodoKuru is locked, a member with the correct password gets the message "an admin needs to log in first".
  - If a member becomes an admin, the member gets a wrap at the next login (the wrap needs the password). If an admin becomes a member, the wrap is removed immediately. KodoKuru always keeps at least one admin who can unlock it. Admins cannot remove themselves or make themselves members.
  - The recovery key sets a new password for an admin. Admins reset the passwords of members. A reset or a password change ends the other sessions of that user. When you remove a user, all sessions of that user end.
  - When you remove an admin, KodoKuru does not replace the master key. A person who kept a copy of `vault.json` and knows the password of that admin can still decrypt it. Thus, after you remove an admin, replace the API keys in the vault.
- **Workspace ownership.** `workspace.toml` records the user id of the owner. Admins see all workspaces, grouped by owner in the sidebar. An admin can give a workspace to a different user (right-click the workspace in the sidebar → Workspace settings → Owner). Members see and change only their own workspaces. Each workspace route, file download and live message checks the owner. The workspace of a different user shows as "not found". Some workspaces have no owner, or an owner that this KodoKuru does not know (for example, after a copy from a different machine). Only admins can see these workspaces.
- **Member workspaces are confined**, whatever their stored settings are:
  - They use only the engines that an admin marked *shared with members* (`shared = true` in `engines.toml`). Members do not see other engines, keys or addresses.
  - Commands run only in the VMs of the workspace, because the host and its other workspaces belong to all users.
  - Members cannot save skills to the shared library, and they have no access to secrets, engines, evals, users or the VM check.

  Do not share a Claude subscription engine. The plan is for one person.
- **Locked at start.** After a start or restart, the engine is locked. The first admin login decrypts the master key in memory, and the queued agent work continues. **Log out** ends only the browser session. The agents continue to work. There is no lock button. KodoKuru forgets the key only when it stops, and it never writes the key to the disk. A person who can read the memory of the machine can also read the files or get the password at the next login. Thus a lock button would give little protection. We did not add an automatic unlock without a user. This is a decision.
- **First setup** needs a one-time code that KodoKuru shows in the terminal. Thus nobody else on the LAN can take the instance.
- **Sessions:** HttpOnly + SameSite=Strict cookie. Requests that change state must have an `X-KodoKuru` header (CSRF), and the WebSocket checks the Origin. After failed login attempts, KodoKuru waits longer before the next attempt.
- **HTTPS is the default.** KodoKuru uses only TLS 1.3, with a self-signed certificate for each machine. At start, KodoKuru shows the SHA-256 fingerprint of the certificate.
- **Agents never see secrets.** KodoKuru itself resolves `secret:<name>` when it calls engines.
- The file tools can use only the `files/` folder of the workspace. They refuse `..`, absolute paths and symbolic links that go outside it.
- **File explorer** (side panel → Files, and a large window): you can browse, open, edit and save text files. You can upload (with a button, or with drag and drop, folders too) and download (folders as .zip). You can make a new file or folder, rename or move, and delete. The window lets you select many items. The explorer has two roots, and it explains each root:
  - *Files*: the working folder of the agent (`files/`, `/workspace` in VMs).
  - *Attachments*: files that you give the agent to read, which include chat attachments. The agent cannot change them (`inputs/`, `/inputs` in VMs).

  The explorer uses the same path checks as the tools of the agent. An upload goes into a temporary file, and then KodoKuru renames the file into its location. Thus a broken upload never leaves half a file. There is no size limit. When you save an edit, the UI sends the timestamp of the file. If the file changed after you opened it (for example, because the agent changed it), KodoKuru refuses the save. HTML, SVG and XML files always download with a sandbox Content-Security-Policy. Thus a workspace file can never run as a page on the KodoKuru origin.
- **Attachments in the chat box:** drop files or folders on the chat, paste (also screenshots), or use the paperclip. KodoKuru uploads them into the attachments (`inputs/`). If a name is already used, KodoKuru adds " (2)". The files show as chips with progress. The message gives the agent their `/inputs/...` paths. If you remove a chip before you send the message, KodoKuru deletes the upload.

## Cryptography: post-quantum where possible

The rule is: use post-quantum protection where it is possible today, and clearly say where it is not possible.

| Item | Protection | Post-quantum? |
|---|---|---|
| Browser ↔ KodoKuru | TLS 1.3, preferred key exchange **X25519MLKEM768** (X25519 + ML-KEM-768) | Yes, for browsers that support it (Chrome 131+, Firefox 132+, Safari 26+). Older browsers use X25519. Settings → Security shows which key exchange *this* connection uses. |
| KodoKuru → engines, GitHub, Lima downloads | rustls with the same provider | Yes, if the server supports ML-KEM. If not, classical. Settings → Engines shows engines with plain HTTP on the network as **unencrypted**. |
| Vault (secrets) | XChaCha20-Poly1305 with a 256-bit master key; wrapping keys from Argon2id | Yes. Symmetric 256-bit keys keep approximately 128-bit security against the Grover search. |
| Recovery key | 260 random bits | Yes. It was 160 bits. We increased it for the same reason. |
| KodoKuru ↔ VMs | OpenSSH (Lima) over a local port; 9p shared folders over virtio | OpenSSH 9.x already uses the hybrid `sntrup761x25519-sha512` key exchange by default. This traffic never leaves the machine. |
| TLS certificate signature | ECDSA P-256 | No. Browsers do not accept ML-DSA certificates yet. Signatures are important only at connection time. Thus recorded traffic stays safe. |
| Release updates | Manifest with an Ed25519 signature **and** an ML-DSA-65 signature, both necessary | Yes. An attacker must break the two signatures. |
| Claude Code engine → Anthropic | The TLS of Claude Code (not the rustls of KodoKuru) | Claude Code 2.1.341 offers and negotiates **X25519MLKEM768** if the server supports it. We tested this against the PQ server of KodoKuru. We could not check from the build environment if the Anthropic API servers select it. |
| Claude Code ↔ KodoKuru tools | Unix socket in the `run/` folder of the home (mode 0600), one-time token for each run | Local only. It is never on the network. |
| Session tokens, CSRF | random 256-bit values | Not applicable (no public-key cryptography). |
| Workspace data at rest | KodoKuru does not encrypt it (see below) | Use full-disk encryption. AES-256 (LUKS, ZFS native encryption) is post-quantum safe. |

Implementation: all TLS connections go through rustls with the aws-lc-rs backend (`kk_core::crypto`). KodoKuru installs it as the process default before it builds a client or a server. `ring` is no longer a dependency. Tests connect a client to the real server configuration. They check that a client with ML-KEM gets `X25519MLKEM768` over TLS 1.3. They also check that a client with only X25519 can still connect, and that KodoKuru reports it as classical.

## At-rest protection assessment

The vault is the only data that KodoKuru encrypts itself. The remaining data in the home folder is **plaintext on the disk**:
- workspace files, inputs and outputs;
- the event log, which contains prompts, model replies, tool output and the ledger;
- checkpoints and captured requests;
- VM disks;
- `engines.toml`, but not the secrets, which are `secret:` references into the vault.

This is a decision for now:
- Agents, VMs (through shared folders), builds and the tools of the user need the files as usual files.
- KodoKuru must be able to read the event log while it runs without a user after the unlock.
- Encryption with the vault key would give little protection against an attacker who can read the disk while KodoKuru is unlocked. It would also make crash recovery and migration more difficult.

The risk is from a person who can read the disk while the machine is off, or who can read it as the KodoKuru user.

**Recommendation:**
1. Put the home folder on a volume with full-disk encryption: LUKS2 with AES-256-XTS on the Ubuntu VM, or ZFS native encryption (AES-256-GCM) on the Proxmox dataset that contains it. Quantum computers do not make 256-bit symmetric keys significantly weaker.
2. Keep the folder mode at 0700. KodoKuru sets new home and cache folders (and current home folders) to 0700. It never changes a shared folder such as `/tmp`.
3. Protect copies that you make for a migration in the same way as the original.

Encryption of each workspace with the vault key is on the roadmap, if a threat model needs it.

## Engines

`engines.toml` lists all engines. You edit it from Settings → Engines:
- an **Add engine** form for your own server, Claude (subscription), Claude (API key) or a different API provider;
- edit, make default and remove for each engine.

**Model list.** In Settings → Engines, KodoKuru reads the model list from Codex (`model/list`), Claude Code (the initialization response), the Anthropic Models API or an OpenAI-compatible `/models` endpoint. Only an admin can request a list. Discovery does not send a prompt or start a workspace. KodoKuru uses a stored server key only for the saved address. It does not follow redirects during discovery.

**Thinking level.** The engine form saves the selected model's reported levels in `supported_efforts` in the existing `engines.toml`. An empty list means the model has no effort control. If the provider omits the levels, KodoKuru leaves this field out and offers manual choices. Refresh and save the engine to update its list. A blank `reasoning_effort` selection uses the provider default.

Select a workspace override (`thinking`) below the chat box or in Workspace settings. The agent and helpers use it from the next model call. A model that reports the selected level gets that exact value. If its list excludes the level, it keeps its engine setting. For engines without a list, KodoKuru retains the compatibility mapping for older workspace settings. Reviewers and compaction keep their own engine settings.

**How to select a model.** When you enter a server address (and a key, if the server needs one), the form asks the server for its models. It uses `POST /engines/models` (admin only), which sends `GET <address>/models` with the key that you typed or, during an edit, the stored key. The form shows the models in a list, with the context size of each model if the server gives it. "Type a name instead" is always available. If KodoKuru cannot connect to the server, the form tells you why, and the field stays a text box.

Form changes go through `toml_edit`. Thus comments and keys that you wrote manually stay. Keys that you type in the form go into the vault, never into the file. Each workspace selects its agent, helper and reviewer engines from lists. It selects its agent engine when you make it. The raw file stays available for edits under *Advanced*, for all options and for voice and image engines.

**Chat** engines are the brain of an agent. Other types (TTS, image) are capabilities that the agent can use through the `media` tools after a skill enables them. For a chat server, `max_concurrent` sets the size of the shared pool. Each active request uses one slot. With one slot (one Mac that runs oMLX), the agents take turns, one request at a time.

**Speeds.** While a reply streams, KodoKuru records when each part (thinking, reply, tool calls) starts and ends, and how long it is. Below each turn, the chat shows tokens, time and tokens/s for each part. It also shows the size of the prompt and its processing time (the time to the first token, with prefill tokens/s), and the total. KodoKuru divides the completion count of the server between the parts by their length (marked `~`). If the server gives no count, KodoKuru uses approximately 4 characters for each token. Parts that take less than 250 ms show no speed.

A background loop sends `GET /models` to each engine every 20 s. The UI shows online, offline or busy. If KodoKuru cannot connect to an engine, runs go to *waiting for engine* and try again with an increasing delay (3 s → 60 s). They do not fail.

Robustness for local models:
- KodoKuru reads reasoning from the `reasoning_content`/`reasoning` fields and from inline `<think>` tags (also when the tags are divided across stream chunks);
- if the server did not parse tool calls written as `<tool_call>{…}</tool_call>` text, KodoKuru parses them;
- KodoKuru checks each set of tool calls before it runs the first one. If a call has invalid JSON arguments or a duplicate ID, KodoKuru discards the set and asks the model to try again.
- `tool_call_mode = "text"` describes the tools in the prompt, for servers without native tool calls;
- KodoKuru can use servers that ignore `stream: true`.

### Inference fidelity

**Parameters go to the server as you configure them.** KodoKuru builds the request body in one location (`Client::request_body`). A test with a mock server checks the model, the temperature, the reasoning effort, the `extra` fields and the output budget. They must arrive exactly as configured. If a value is not set, KodoKuru does not send the field. It does not add a default (no forced temperature, no disabled thinking, no different model). `extra` cannot set the fields that KodoKuru controls (`model`, `messages`, `stream`, `tools`, `tool_choice`, `max_tokens`, `max_completion_tokens`, `temperature`, `reasoning_effort`, `response_format`, `stream_options`). If `engines.toml` contains such an override, KodoKuru refuses it and tells you the correct setting, because a hidden `max_tokens` would break the budget calculation below.

**Effective limits** (`EngineConfig::limits`): KodoKuru calculates, shows and uses them in the same way everywhere:
- context window: the configured `context_window`, or the value of the server from `/models` (`max_model_len`, `context_length`, …) if that is smaller. If no value is configured, KodoKuru uses the value of the server, also if it is very large. For example, a model with 1,048,576 tokens gets its full context. It uses 32,768 only if the server gives no value. Settings → Engines tells you which value it uses;
- output budget: `max_output_tokens`. KodoKuru makes it smaller (with a note) only if it does not fit the context;
- headroom: `context_headroom` (default 5%), for errors in the tokenizer estimate;
- prompt budget = context − output − headroom.

Settings → Engines and the Inference panel show these values, their source and all notes.

**Each response has an explicit end.** Each response ends with one of these results:
- `Complete`;
- `Length` (output limit);
- `Filtered` (content filter or refusal from the backend);
- `Incomplete` (the stream broke, or the server stopped without a finish reason).

KodoKuru accepts only `Complete`:
- KodoKuru stores a cut reply with `cut_off` set, and with the names of all unfinished tool calls. KodoKuru **never executes** these calls, and the reply never counts as final.
- KodoKuru asks the agent to continue and to send the tool calls again in full. It does this at most `max_continuations` times in sequence (default 3). After that, the run pauses and shows the reason.
- `Filtered` pauses immediately.
- A retry never repeats a tool call that already ran.

**The timeouts are separate:**
- `connect_timeout_secs` (10);
- `first_token_timeout_secs` (1800), which includes long local prefill;
- `idle_timeout_secs` (300) between tokens after the generation starts.

The UI shows *reading the context* (prefill) separately from *generating*. A first-token timeout shows as a first-token timeout. KodoKuru sends an expensive request again only if it could not connect to the engine. It waits at most `engine_wait_minutes` (0 = until the engine is available again).

**Reasoning history is set for each engine** (`reasoning_history`):
- `none`, the default: KodoKuru does not send earlier reasoning back. Most chat templates expect this;
- `tool_loop`: KodoKuru sends the reasoning again in the current tool-call loop, for models with interleaved thinking that need it;
- `all`.

`reasoning_field` gives the name of the field that the server expects (`reasoning_content`, `reasoning`, …). Tests check the parser for:
- reasoning fields and `<think>` tags that are divided across chunks;
- UTF-8 characters that are divided across SSE chunks (KodoKuru buffers the stream as bytes);
- literal `<` and `>` in usual text, which the parser must keep;
- a mix of native and text tool calls, malformed arguments, and a tool call that the length limit cuts.

## Claude Code engine

An engine with `backend = "claude_code"` runs the official, unmodified **Claude Code** CLI (`claude`) for the agent. KodoKuru does not call a model itself. The purpose is to use your own Claude subscription (Claude Code uses the usage limits of the plan) or an Anthropic API key. KodoKuru still controls the project: workspace, VMs, permissions, ledger, checkpoints and verification. You enable it for each engine. The built-in loop stays the default, and you can use the two together: Claude as the agent, local models as helpers.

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

KodoKuru refuses sampling settings (`temperature`, `extra`) for this backend, because Claude Code does not use them. It does not ignore them without telling the user.

### Division of work

- **Claude Code runs the agent loop.** This includes model calls, its own context compaction and its own subagents. KodoKuru sends it the new messages of the agent and records its stream as usual assistant and tool events. Thus the chat, the history, the checkpoints, the rewind and the Inference panel work with no change. Each agent keeps one Claude Code session (`--resume`). A conversation rewind, or a change of engine, starts a new session. KodoKuru gives the new session the visible conversation up to that point.
- **Claude Code gets the KodoKuru tools through MCP.** Claude Code starts `kodokuru mcp-bridge` (from the KodoKuru binary) as a stdio MCP server in the sandbox. The bridge first sends the one-time token of the run, which identifies the workspace, the agent and the run. Then it relays the requests to the Unix socket of the daemon.

  Claude Code gets these KodoKuru tools:
  - `run_command` (in the VMs of the workspace);
  - `delegate`;
  - the checklist, the ledger, `submit_plan` and VM proposals;
  - the task board, state, media and the tool that saves skills.

  The KodoKuru file tools are not included, because the Read, Write, Edit, Glob and Grep tools of Claude Code do the same in the sandbox. Tool calls go through `execute_tool`, the same path as the KodoKuru loop. Thus approvals, plan-first, read-only and output limits all apply.
- **The KodoKuru checks still decide when a reply is final.** New messages, open checklist items and verification work as in the built-in loop, through one shared function (`gate_final`):
  - a self-check is a turn in the Claude session;
  - a review is a new read-only helper, on `reviewer_engine` or on the engine of the agent.
- **Orchestration.** `helper_engine` (a workspace setting) selects the engine for helpers. If Claude is the agent and a local engine is the helper engine, Claude plans and checks while local models do the helper work. This does not use the Claude quota. The subagents of Claude Code (Task) still work, and they use the quota.

### Sandbox

Claude Code runs in **bubblewrap** (`bwrap`; `kodokuru doctor --fix` installs it). If bubblewrap is missing, KodoKuru refuses the run. There is no alternative without a sandbox.

The root is an empty tmpfs. KodoKuru mounts only these items:
- system folders (`/usr`, `/etc`, `/opt`, `/lib*`, …), read-only;
- the Claude Code program, if it is installed in a different location, read-only;
- the workspace files at `/workspace`, read-only for read-only agents;
- `/inputs`, read-only;
- `/outputs`;
- the Claude Code configuration folder from the home (`claude-code/`, which contains its sign-in), with the transcript folder of this workspace mounted over its `projects/`;
- the skills of the workspace, as a Claude Code plugin;
- the bridge program and the socket.

The vault, other workspaces, VM disks, the remaining home folder and the home folder of the user are not visible. Other isolation:
- the PID, IPC and UTS namespaces are separate;
- the sandbox has no capabilities;
- the sandbox stops when KodoKuru stops.

The network is shared, because Claude Code must connect to Anthropic.

Claude Code itself runs with:
- `--restricted`: no shell or tools that run code, file tools only in the working folders, user and project settings ignored;
- `--strict-mcp-config`: only the MCP server of KodoKuru;
- an explicit `--tools` list, without Bash, the task list of Claude and questions to the user;
- KodoKuru as its `--permission-prompt-tool`.

The permission gate allows reads, search and skills. It allows edits only under `/workspace` and `/outputs`, and only when no restriction applies (plan-first before approval, read-only agents). `WebFetch` follows `command_policy`: with *ask*, the user approves each URL. The gate refuses all other requests.

KodoKuru clears the environment. It sets only PATH, HOME, the configuration folder, proxy settings and an optional API key. Telemetry and other traffic that is not necessary are off. Self-update in the sandbox is also off.

Commits and PRs stay with the user. KodoKuru sets the attribution settings of Claude Code to empty, and its prompt forbids AI attribution lines.

### Sign-in, limits and terms

- **Installation** (Settings → Engines → Claude Code → Install; KodoKuru installs nothing before this). Anthropic publishes the native `claude` program for each platform as an npm package (`@anthropic-ai/claude-code-linux-x64`, …). KodoKuru does these steps:
  1. It downloads that package from the npm registry over TLS. It does not use npm or Node.js.
  2. It checks the SHA-512 that the registry publishes for the package.
  3. It unpacks only the program into `<home>/tools/claude-code/<version>/`.
  4. It checks that the program runs and reports that version.
  5. It sets `current` to the new version and keeps the previous version.

  The installation moves with the home folder. If there is no managed copy, KodoKuru uses the `command` of the engine, or a `claude` on PATH. To update, use the same button.
- **Subscription sign-in** (Settings → Engines → Claude Code → Sign in). KodoKuru runs the official `claude auth login` with its configuration folder (`<home>/claude-code/`, so the sign-in moves with the home folder). It shows the sign-in link that the program gives. It sends the code that the user pastes to the input of the program. The program exchanges the code with Anthropic and stores the credentials. KodoKuru never stores or logs the code, and it does not put the code or the link in error messages. Settings shows only the version, the sign-in status and the plan type. `kodokuru claude login|status|logout` does the same from a terminal.
- **API key:** you enter it in the engine form. KodoKuru stores it in the vault as `engine-<id>`, and `engines.toml` contains a reference to it. KodoKuru gives it from the vault to the sandboxed process only.
- **Usage limits.** When you reach the limit of the plan (the `rate_limit_event` of Claude Code), the run waits until the reset time that Claude Code reports. Then it continues the same session. If `engine_wait_minutes` is shorter, the run pauses. Usage warnings show as notices, and API retries show as *waiting for engine*.
- **Terms.** This is the use that the Anthropic terms describe: the unmodified Claude Code binary, with a sign-in by its owner through the Anthropic procedure, for the individual use of that person. KodoKuru does not extract or use tokens again. It does not give Claude to other persons. It does not show itself as Claude Code. Subscription limits are for usual individual use. If you run many agents without supervision at the same time, that is your decision.
- **Data.** All data that Claude reads (workspace files, command output, helper reports) goes to Anthropic. When you select this engine for a workspace, you make that decision. Local engines keep all data on your hardware.

### Differences from the built-in loop

- There is no control of sampling or of the output limit, and no KodoKuru compaction. Claude Code manages its own context.
- The Inference panel shows the engine, the session, the sandbox, the prompt addition of KodoKuru, the context of each turn and the MCP tools. Its runs table has one row for each Claude Code run, with the reported tokens.
- `max_concurrent` does not limit Claude Code runs. The limits of the plan do. A slot held during a full run could cause a deadlock in a run that gives work to helpers.
- Single model calls (eval judges) need an OpenAI-compatible engine.

### Tests

These tests run the real `claude` 2.1.341, offline, against a fake Anthropic API with a dummy key (`crates/kodokuru/tests/claude_e2e.rs`). They are skipped where `claude` or `bwrap` is missing. They check that:
- native writes go into the workspace, and writes to `/inputs` are refused;
- the ledger, the checklist and `delegate` (to a local OpenAI-compatible helper engine) work through MCP;
- the self-check runs as a session turn;
- a follow-up continues the same session with its history;
- plan-first blocks the edits of Claude until the plan is approved, and then allows them in the same session;
- the engine status reports the sign-in method;
- the request that Claude Code sends has the prompt addition of KodoKuru and no shell tool.

Unit tests check these items:
- the stream parser, which includes subagent messages, block merging and tool calls recorded before they run;
- the classification of usage limits, sign-in and failures;
- the command line and the sandbox mounts.

A run in a headless browser against the same fakes checked the chat, the Inference panel and the engine status.

Tests also check the setup from the web interface:
- the managed installation against the real npm registry (download, SHA-512 check, unpack, version check, a second installation that does nothing). This test is ignored by default, because it downloads approximately 100 MB;
- the sign-in relay with the real `claude auth login` in a temporary home: the link shows, the code goes to the program, and a failure shows without the code;
- engine add, edit and remove keep comments and keys that you wrote manually. They refuse incorrect input and then write nothing;
- a browser run with these steps:
  1. Add a local engine, a Claude subscription engine and a Claude API key engine through the form.
  2. Install Claude Code from the button, and start the sign-in.
  3. Make a workspace with Claude as its engine, and set a local helper engine.

**Not verified:**
- **A complete subscription sign-in, and real usage-limit messages:** these need a real Claude account. The parser follows the documented `rate_limit_event` of the Agent SDK, and also the classic `usage limit reached|<epoch>` text.
- **Behavior with the real model:** for example, how well Claude follows the orchestration instructions.
- **Bubblewrap as a user that is not root** on Ubuntu 24.04+ (the AppArmor limit on user namespaces; the bwrap profile of Ubuntu allows it). The tests ran as root.

## Codex engine (ChatGPT plan)

`backend = "codex"` runs the official Codex program from OpenAI (`codex exec --json`) as an agent, in the same way as Claude Code. KodoKuru keeps the event log, the tools, the approvals, the checkpoints, the verification and the sessions. Codex runs the turns.

- **Installation** (Settings → Engines → ChatGPT): OpenAI publishes the native program in the npm package `@openai/codex`, version `<version>-linux-x64` (or `-arm64`). KodoKuru downloads it from the npm registry and checks the SHA-512 that the registry publishes. It unpacks only `vendor/<target>/bin/codex` into `<home>/tools/codex/<version>/`, checks that the program reports that version, and sets `current` to it. The download is approximately 150 MB.
- **Sign-in:** `codex login --device-auth` gives a link and a one-time code. The UI shows the two. The user opens the link on a device, signs in to ChatGPT and enters the code. The program then completes the sign-in itself (the page checks it at intervals). The credentials stay in the Codex folder, `<home>/codex/`, so they move with the home folder. KodoKuru never reads them. The security settings of the ChatGPT account must allow device codes. If they do not, Codex would try a browser callback on the KodoKuru machine. Thus KodoKuru stops and tells you how to enable device codes. If `api_key` is set, KodoKuru gives the key from the vault as `CODEX_API_KEY`.
- **Sandbox:** bubblewrap, as for Claude Code. But Codex can only read the workspace files, and its shell is off (`-c features.shell_tool=false`, `features.unified_exec=false`). Thus all reads, changes and commands go through the KodoKuru tools over MCP (the full set, which includes the file tools). There, checkpoints, plan-first, read-only agents, approvals and VM-only commands apply. The approvals and the sandbox of Codex itself are off (`--dangerously-bypass-approvals-and-sandbox`), because bubblewrap and the KodoKuru rules replace them. KodoKuru mounts `<home>/codex` with the `codex/sessions/` folder of this workspace over its `sessions/`. Thus workspaces never see the sessions of other workspaces.
- **Turns:** the prompt goes to stdin. Later turns use `codex exec … resume <thread_id> -`. KodoKuru gives its instructions as `developer_instructions`. The JSON events become KodoKuru events: `reasoning` and `agent_message` items become the assistant turn. `mcp_tool_call` items (and `command_execution`, `file_change`, `web_search`, `todo_list` items) become tool calls and results. `turn.completed` gives the token usage.
- **Usage limits:** Codex runs with `TZ=UTC`. Thus KodoKuru can read the exact reset time in the message "You've hit your usage limit … try again at 3:45 PM". The run waits until then (within the engine wait limit of the workspace) and continues. Sign-in errors pause the run and tell you to go to Settings.
- **Tests:** unit tests check the event mapping and the classification of usage limits and sign-in errors. They also check the command line (TOML quotes, options before `resume`), the sandbox mounts and the device-code prompt. We checked the UI steps with a fake Codex API in the browser. Nobody has run it against a real ChatGPT account during development.

## The agent loop

A **run** builds the history of the agent again from the event log and calls the engine. It streams the changes to the UI and executes the tool calls. It does this again until the agent gives a final reply that passes these checks:

1. **New input first.** Before the agent stops, it always does the work for the user messages that arrived during the run.
2. **Checklist reminder.** If the checklist still has open items, the harness asks the agent to complete or update them (one time for each run).
   Before this, the checklist is also a gate: with `require_checklist` (on by default, off for System Monitoring), an agent can change things only when its checklist for the current request has a step `in_progress`. Until then it can only investigate.
3. **Verification**, set for each workspace (`verification`):
   - `off`: no check (System Monitoring uses this). KodoKuru records the result as *not reviewed*, never as verified.
   - `self_check`: after a run that used tools, the model judges its own reply as COMPLETE, CONTINUE or NEEDS_INPUT (at most `max_self_checks` times, default 2). A CONTINUE comes back as a harness message with the requirement that is not met and the next action. A COMPLETE gets the label *self-assessed*.
   - `reviewer`: a **reviewer helper** with a new context, optionally on a different engine (`reviewer_engine`), gets:
     - the requests of the user, the final reply and the checklist (but not the transcript);
     - the active ledger, which includes the regression tests to run.

     It loads the `review` skill (`reviewer_skill`) and ends with `VERDICT: PASS` or `VERDICT: FAIL` and a list of problems. A FAIL goes back to the agent as a harness message, at most `max_reviews` times (default 2). This is the pattern "a separate agent checks the work, so the work does not grade itself".

**A verification failure is always visible, and it never counts as a pass.** Each run ends with a `Verification` event. Its status is one of these:
- `pass`;
- `fail` (problems stay after the last permitted review);
- `inconclusive` (no verdict that KodoKuru can parse);
- `unavailable` (the reviewer skill is missing, or the engine failed);
- `not_reviewed`;
- `needs_input`.

Only a `pass` from a reviewer shows as **Verified**. All other results show as what they are. A self-check pass shows as "Self-assessed: complete (not independently verified)". A failed or impossible review never shows as success.

**KodoKuru limits reviewers and helpers. The instructions do not.**
- A reviewer is a *read-only* helper. Each helper that it starts is also read-only.
- For a read-only agent, KodoKuru refuses tools that change things before they run (`Tool::changes_things`).
- Its `run_command` runs in a private mount namespace where `/workspace` and `/inputs` are mounted again as read-only. It runs as the user without privileges and with `no_new_privs`, so `sudo` cannot remove the limit (`kk_env::confine`, tested against the real kernel). The own disk of the VM (`/tmp`, home, `local_dirs`) stays writable. Thus the reviewer can build and run tests there.
- Read-only helpers run in parallel. Helpers that can change files run one at a time, so their edits cannot mix. The event log keeps the source of each change.

**Budgets** (all for each workspace, in its Workspace settings: right-click the workspace in the sidebar):
- `max_steps_per_run` tool rounds (0: no limit, the default). After that, the run is *paused*;
- a stuck agent: when the same tool calls give the same results 3 rounds in a row, the agent gets a warning. At 6 rounds, the run is *paused*. This applies with or without a step limit;
- `max_parallel_helpers` (3), also limited by the `max_concurrent` of the engine;
- `allowed_engines`: the agent does not choose its own engine, but it can choose one for a helper (`delegate`) and for a voice or image tool. This list limits those choices (all kinds of engines). Empty: all engines;
- `max_continuations` (3), `max_self_checks` (2), `max_reviews` (2), `checklist_reminders` (1);
- `control_max_tokens` and `compaction.summary_max_tokens`: the output budgets for self-checks and for summaries. By default, each is the full output budget of the engine, with the sampling settings of the engine. Thus reasoning models have space to think. These two are not in the UI, because the default is correct and the output limit of the engine already controls them. Set them in `workspace.toml` if necessary.

Each limit that stops a run tells which limit it is.

KodoKuru builds the system prompt again for each turn. But the prompt changes only when the agent loads or saves a skill. Thus backends with prefix caching can use it again.

**Context compaction occurs in steps, and no data is lost.** When the prompt estimate reaches `compaction.trigger` × the prompt budget, KodoKuru does these steps:

1. **Trim.** KodoKuru replaces old tool results in the prompt with a one-line reference (`[#seq] … recall(#seq) for the original`). It records this as a `ContextTrim` event. Usually this is sufficient.
2. **Summarize.** If the trim is not sufficient, KodoKuru summarizes the older history (all but the most recent `keep_recent` part) in chunks. The result is a `Compaction` event with fixed headings:
   - user requests;
   - decisions and constraints;
   - evidence and test results;
   - changed files;
   - open work.

   If the output limit cuts a summary, KodoKuru tries again with smaller chunks. It never accepts a half-written summary. The cut is always at the boundary of a user message or an assistant message. Thus pairs of tool calls and results stay together.
3. If the compaction does not make the prompt smaller, the run pauses and gives this reason. It does not loop.

These items stay after compaction:
- KodoKuru keeps the full user requests in the event log. The prompt contains up to 24,000 bytes of earlier requests and references to the originals.
- The main agent gets a summary of the active **ledger**. Requirements and constraints come first. If some entries do not fit, the summary gives the count and tells the agent how to get the details.
- **The original events stay in the log.** `recall(#seq)` gives each of them in full.

If the server reports an overflow, KodoKuru can try a trim and then a summary before it stops.

**Continue after a stop.** The run state is an event. At start or unlock, KodoKuru starts the main agent again if it was running or waiting, or if it has input with no answer. KodoKuru marks helpers that did not complete their task as stopped. The interrupted `delegate` call of the main agent gets an "interrupted" result, and the main agent decides if it gives the work again. A tool call with no recorded result (KodoKuru stopped during the call) gets a synthetic result. This result tells that the call was interrupted and that its result is not known. Thus the agent checks the state before it tries again.

**Approvals.** Some tools can need approval, as the workspace policy sets (`command_policy`, `paid_engine_policy`, `skill_policy`, `env_policy`; host environments always ask). The run waits, and the UI shows an approval card. You can add an optional note to the agent. You can edit VM proposals and plans on the card before you approve them.

While you press an approval button, the chat pauses automatic scrolling.
New events still arrive. A click, tap or keyboard action sends the decision.
If you release the mouse outside the button, the chat sends no decision.
A successful request keeps both buttons disabled until the chat removes them.
A failed request lets you retry. A resolution event takes effect even if the workspace details still show a pending request.

To test this, use a test workspace with a long chat and a pending request.
Scroll to the latest message. Replace `<workspace-id>` with the ID of the test workspace.
Run this in the browser console. Press and hold **Approve** before the checkpoint arrives.

```js
const button = document.querySelector(".approval-actions button");
const topBefore = button.getBoundingClientRect().top;
setTimeout(async () => {
  const response = await fetch("/api/workspaces/<workspace-id>/checkpoints", {
    method: "POST", headers: { "Content-Type": "application/json", "X-KodoKuru": "1" },
    body: JSON.stringify({ label: "Test approval during an update" }),
  });
  console.assert(response.ok, "The checkpoint failed");
  setTimeout(() => console.assert(button.getBoundingClientRect().top === topBefore, "The button moved"), 500);
}, 3000);
```

Wait for the checkpoint and the position check. Release the button.
Check for one approval request in the network log. Check that the pending card closes.
Repeat with **Deny** and a touch screen. Also test a cancelled press, a failed request and a decision from a second tab.

**Plan first** (`approval_mode = "plan_first"`). For each new request, the agent can only examine:
- read, search, recall and look up information;
- run commands, limited to read-only as for reviewers;
- give work to read-only helpers.

Then it calls `submit_plan`. Until the user approves the plan (with or without edits), the harness refuses each tool that changes things, whatever the prompt says. The Inference panel shows this limit. The approval makes a `PlanApproved` event and removes the limit for that request. `autonomous` (the default) does not use this limit.

**Large files and long output.**
- `read_file` reads in pages, by line or by byte offset, directly from the disk. Thus it can get all parts of a file of all sizes. The result tells the range, the total size and if it reached the end.
- KodoKuru keeps the full command output, up to 256 MiB, in `outputs/`. The model sees a limited start and end of the output, and the path of the full file. It can read the full file in pages (`/outputs/...`).
- If a tool result is larger than `tool_output_limit` (60,000 bytes by default), KodoKuru keeps the full result and gives a preview and a reference. Thus nothing is lost without a warning.

## Skills, helpers and evals

This replaced an earlier design that had a lead agent, agents with roles, a task board and automatic routing of reports. The Anthropic guidance of October 2026 is to put subagents back into one main loop. One agent with the full context makes fewer mistakes at handoffs. The cost of coordination (lost context, messages back and forth, the same work two times) is usually larger than the benefit. Multi-agent setups still help in three cases, and `delegate` is for these cases.

**Skills (progressive disclosure).** A skill is a folder with a `SKILL.md`. The file starts with front matter: `name`, `description` and optional `tools` (the tool groups that it enables). The instructions follow. The system prompt lists only the names and one-line descriptions. The agent calls `use_skill` to load the instructions when the task matches. This makes a `SkillLoaded` event, which also enables the tool groups of the skill for the remaining conversation. Templates select the skills that a workspace starts with, and the skills that are *preloaded* (always in the prompt). If a skill is not in the workspace, KodoKuru copies it from the library at the first use. Thus the folder stays self-contained.

The prompt lists each skill once. The shared list skips workspace skills and instructions already in the prompt.
It applies the 24-name limit after this check. `search_skills` still finds the full shared list and reports differences from workspace copies.

The built-in skills include `implementation`, `debugging`, `software-design`, `review`, `reverse-engineering`, `environments`, `media-production`, `report-writing`, `ste-writing` and `skill-authoring`. Tests check the size limit of about 1,200 tokens and compare the descriptions.

**Shared Git skills.** A fresh installation must provide `auto-push-git-updates` and `github-project-workflow` offline.
Compile the reviewed `assets/skills/<name>/SKILL.md` files into `kk-core`. Use the built-in catalog to identify the shared entries.
This avoids a network dependency at setup. Copying defaults into the home library would hide future updates.
The General and Software development templates list both skills for use on demand.
Other eligible workspaces can find them with `search_skills`. Keep the usual local copies, library overrides and activation settings.
The skills grant no tools or permissions. A standing push instruction applies only to the user who gave it.
For direct pushes to `main`, check the user's instructions and the workspace ledger for the same user and repository.
Ask once if no decision exists. Record the answer in the ledger. Keep it out of the shared skill.
Reuse the answer across conversations. Respect later instructions to pause or revoke access.
Push tested commits with a fast-forward to `refs/heads/main` and verify the remote result.
A working branch can hold local work. It does not count as delivery to `main`.
Use a connection that permits direct pushes. Keep the GitHub tools' existing limits and all branch protection rules.

Build the binary in the Linux development VM with Rust and Node.js 22.
Check the catalog and templates first. Test discovery and loading with a clean data home.
Check both skills for the one-time decision and direct push instructions.
Then check disabled skills, custom instructions and the return to built-in defaults.

**Transfer the skill library.** An administrator can move all skills between installations from Settings → Skills.
The server exports a versioned JSON file. Each name has one entry with its description, tool groups, body and activation.
It includes built-ins, overrides and disabled skills. It excludes earlier versions, evals, global instructions and workspace copies.
The diagnostics archive has a different purpose. It can contain private data and cannot serve as an import file.

Merge updates matching names and adds new names. Replace all also removes absent custom skills and their library history.
The app cannot remove compiled skills. Restore the default and disable it if the file omits that name.
Use the installed built-in when its content matches the file. This keeps future app updates effective.
Show the affected names, instructions and tool groups before the administrator applies the import.
A change to the file, mode, library or rules invalidates that preview.

Use the existing admin checks, skill lock, credential checks and size limits.
Prepare the library in a temporary folder in the same data home. Reject links and invalid records.
Exchange the folders on Linux only after validation. Restore the original folder if the activation settings cannot be saved.
Use the existing SkillsChanged event to refresh connected clients.
Check both modes in a disposable home, including stale previews, access restrictions, recovery and workspace isolation.
Check the downloaded file in desktop and mobile browsers.

**Tool groups.** An ordinary workspace agent has `fs`, `shell`, `checklist`, `tasks` (a simple task list), `core` (`use_skill`, `list_engines`…) and `delegate`. Helpers get `fs`, `shell`, `checklist` and `core`. Skills enable `env`, `state` (structured records), `media` and `skills` (`save_skill`).

**Helpers (`delegate`).** The main agent gives a title, a self-contained task, context, and optionally a skill and an engine. The helper starts with an empty context and works with its own checklist. Its final reply is the tool result. Many `delegate` calls in one reply run in parallel. Helpers cannot give work to more helpers. Use helpers for:
1. **independent verification** (a reviewer that did not see how the work was done);
2. **work that needs a large context**, when only the conclusion is important (for example, to read a large codebase or a binary dump);
3. **independent subtasks in parallel**.

The UI shows the transcript of each helper below its `delegate` call.

**Skill maintenance.** The agent can write or update skills with `save_skill` (approval as `skill_policy` sets). The `skill-authoring` skill tells it when this is worth the effort. Settings → Skills and the Skills panel of the workspace show a report for each skill: size, number of uses and last use (from `SkillLoaded` events in all workspaces), the workspaces that have it, and the eval coverage. The report shows these flags: *never used*, *large*, *overlaps another skill*, *no evals*, *only in this workspace*, *differs from library*. You can **promote** a workspace skill to the library. You can add library skills to a workspace or remove them.

**Shared skills.** The main agent loads `skill-authoring`, saves a local skill and can request `publish_skill` by name. The `skill_publishing` policy is independent of `skill_policy`. It defaults to `ask`. Only a new skill without tool groups can use `auto` on the machine that authorized it. A replacement or a tool group requires admin review. A disabled policy, a member workspace, a helper, monitoring or an eval cannot use the publishing tool. The server checks the local snapshot, the shared version and current permissions again after review. A changed version stops the write. Library edits and promotions use the same credential checks and version history.

A change notification contains no skill contents. Eligible agents can see a short list of shared names and query `search_skills` for descriptions. The body loads through `use_skill`. The local version takes priority until the user chooses to refresh it. Discovery requires no reference to the original workspace.

**KodoKuru measures skill changes before it keeps them.**
- Each save to the library keeps the previous version (`skills/<name>/history/`). The editor lists the earlier versions and can load one again.
- **Evaluate & promote** runs the evals of the skill two times in temporary workspaces: one time with the library version (the baseline) and one time with the workspace version (the candidate). It promotes the candidate only if its pass rate is the same as the baseline or better. In each case, it shows the two report ids.
- You can still promote without an evaluation. The UI shows this with a label.

**Evals.** An eval case is a TOML file with:
- a template, a skill, a prompt and seed files;
- optionally a `vm` recipe;
- checks:
  - files: `file_exists`, `file_absent`, `file_contains`, `file_not_contains`, `file_equals`;
  - replies: `reply_contains`, `reply_not_contains`;
  - `state_matches`;
  - `command`: run a command in the VM of the case and check its exit code or output;
  - `judge`: the engine grades the result against a rubric.

Built-in cases are in the binary. User cases are in `home/evals/` or in the `evals/` folder of a skill. Settings → Evals can add, edit and delete cases as TOML. KodoKuru checks the text before it saves it. When you edit a built-in case, KodoKuru saves your version in `home/evals/`, and your version replaces the built-in case. *Reset to built-in* deletes your version.

A suite runs each case many times (agents are not deterministic) in temporary workspaces under `home/evals/runs/`, with automatic approvals. It can override the engine, the verification mode or a skill. **VM cases** get a disposable VM before the run, and KodoKuru destroys the VM after the run. On a machine that did not pass the VM check, KodoKuru reports these cases as *skipped*, not as failed. The built-in VM cases repair a failing Python test suite and build a C program.

The reports in `home/evals/results/` record for each run:
- the pass rate and the duration;
- the prompt and completion tokens, and the prefill time;
- the LLM calls and tool calls, the helpers used and the skills loaded.

They also record the effective limits of each engine. Thus all comparisons use known budgets. If the server did not report a metric, KodoKuru stores it as **unknown**, not zero. Skipped runs do not count in pass rates.

## Engineering ledger

KodoKuru keeps durable facts separate from the conversation, in a ledger for each workspace (`LedgerEntry` events, shown as a table):
- requirements;
- constraints;
- decisions;
- known failures;
- regression tests, each with the command that runs it and the result that shows a pass.

Each entry has these items:
- an id (R1, C2, D3, F4, T5);
- a status (active, resolved, retired, or superseded through `supersedes`);
- references to the evidence (`#seq`);
- its author.

- The agent writes entries with `ledger_record` and searches them with `ledger_search`.
- The active entries are in its system prompt. Thus they stay after compaction and in new conversations.
- Reviewers get the entries, and KodoKuru tells them to run the regression tests.
- The user can add or edit entries in the Ledger panel.

## Workspace references

A workspace (B) can read other workspaces (A). For example, a developer workspace reads a research workspace. The access is read-only and live, and KodoKuru copies nothing.
- **What B can read.** B can read the conversation of A: all agents, with tool calls and results. B can also read the files, attachments, ledger, tasks, checklists and skills of A, and the names of its VMs. B cannot read the data on the own disks of A's VMs. Thus A must put the results that matter in its workspace files.
- **Files.** The file tools of B know `/refs/<name>/files`, `/refs/<name>/inputs` and `/refs/<name>/outputs`. They are read-only. B's VMs mount the files and the attachments of A at the same paths, read-only. A VM gets a new reference when it starts again (Lima changes the mounts of a stopped VM before each start). The Claude Code sandbox gets the same folders. The file explorer of B shows each reference as a read-only tab.
- **Conversation.** `ref_info` gives an overview. `ref_conversation` reads the events with their numbers, forward or back. `ref_search` searches the conversation. To search the files, use `search_text` on `/refs/<name>/files`.
- **Questions.** `ref_ask` puts a question in the conversation of A, as a message from the workspace B (`Sender::Workspace`). A's agent answers in its final reply. After the run, KodoKuru sends that reply to B as a message, and B's agent starts. A's user sees the question in A's timeline.
- **No confusion.** The prompt of B names each reference and its role. Each result from A starts with a label: "this is its work, not yours". The prompt tells B to take instructions only from its own user. The prompt of A tells it that a question comes from another agent, not from its user.
- **No ping-pong.** An agent that answers a question cannot ask a question in the same request. An agent can ask at most 5 questions between two messages from its user.
- **What is new.** Before each run of B's main agent, B gets a short notice of what is new in A since the last notice. The notice tells the messages, final replies, file changes, attachments and the checklist. KodoKuru makes the notice without an LLM call. B's own questions, and the replies that answered them, are not in the notice. B's agent does not start only because A changed.
- **Who may read.** A workspace of an admin can read every workspace. A workspace of a member can read only the workspaces of the same member. The user who adds a reference must also be able to open the other workspace.
- **Secrets.** Agents never see the vault. KodoKuru also removes vault values from everything that B reads from A, as Export does. A shows "Read by …" in its title bar and in its settings.
- **Only one level.** B does not read the references of A.
- **Known limit.** If A writes a file while B reads it, B can get a part of the file.

## Checkpoints and rewind

Before each agent run, KodoKuru makes a checkpoint of the `files/` folder of the workspace (`auto_checkpoints`).
- Checkpoints are content-addressed. Files that did not change use no additional space. KodoKuru skips files larger than 256 MiB. If a rewind would overwrite or remove such a file, KodoKuru stops before it changes the workspace. Move that file to a safe location and try again. Skipped paths retain their current contents.
- Each checkpoint records the event sequence number at that time.
- KodoKuru keeps the newest `keep_checkpoints` (30) automatic checkpoints.

**Edit or remove a message.** Each of your messages to the agent has a menu (move the pointer over the message to see ⋯, or right-click it): *Edit* or *Remove*. The two actions show a warning first. They put the workspace back to the state just before that message, and you cannot undo this. The API is `POST /workspaces/{id}/messages/{seq}/rewind` with `action` `edit` or `remove`. KodoKuru does these steps:
1. It stops the agent if the agent is running.
2. It uses the automatic checkpoint recorded at the start of the run for that message. This removes files that the agent made later. If the checkpoint expired or the message arrived during a run with no separate checkpoint, only the conversation changes.
3. It makes a `Rewind` event that takes the message and all items after it out of the conversation. The agent does not see them in its context, and the chat does not show them. The events stay in the event log.
4. For *Edit*, it sends the edited text as a new message.

KodoKuru does not keep an undo point. External agent programs (Claude Code, Codex) start a new session, and KodoKuru gives them the visible conversation. Checkpoints do not include VM disks.

The older checkpoint API (`/workspaces/{id}/checkpoints`, rewind to a checkpoint with an undo point) is still available for scripts. The UI no longer has a History panel.

## What occurs, and how long it took

**Activity.** While the agent runs, KodoKuru shows below the conversation what the agent does, and for how long:
- **Queued for <engine>** (highlighted): all slots of the engine are in use (`max_concurrent`, "Requests at a time"). The run state is `waiting_engine` with `queued: true`, and the reason tells how many requests occupy the engine. The request starts automatically when a slot becomes free.
- **Waiting for <engine>**: the engine is offline or at a usage limit. KodoKuru tries again.
- **Reading the prompt**: KodoKuru sent the request, and the first token has not arrived yet (prefill).
- **Running `<tool>`**, with the command or path.
- **Waiting for helpers**, with the state of each helper.

The sidebar shows the same status below the name of each workspace (`status` in `GET /workspaces`): *Working* (with the number of agents if there are more than one), *Queued for <engine>*, *Waiting for <engine>*, *Needs your approval*, *Paused* or *Stopped: error*. If the main agent only waits for its helpers, it shows their state. The list updates immediately when a run state or an approval changes in a workspace. `kodokuru status` also reports queued agents.

**Waits in the conversation.** Each completed wait shows as a line at the location where it occurred, between the tool call and the reply that it delayed. The line tells how long the wait was and why: *Waited 14 s queued for slowy: busy with 1 other request*, *for your approval*, *for local: offline*, *while KodoKuru restarted*, *while stopped, until you continued*. A wait that continues shows in the activity box.

**Time taken.** When a run ends with a final reply, KodoKuru adds a "Time taken" summary below the reply (`TimeTaken` event; `kk_agent::timing`). KodoKuru measures it from the event log. The model does not measure it. The summary shows:
- the start time and the end time, in the time zone of the viewer;
- the **total, which is the wall-clock time**, waits included, divided into:
  - **Working**, by phase. With a checklist, each item starts when the agent started it (or when the previous item was completed) and ends when the agent completed it. "Getting started" and "Final checks and reply" show if they took 30 s or more. Without a checklist, the phases are the model time and the time for tools and helpers. KodoKuru removes the waits from the phases. The remaining time is "Other".
  - **Waiting**, by type: your approval, queued for a busy engine, waiting for an offline engine (or a usage limit), KodoKuru restart, stopped or paused until you continued.

Working time plus waiting time equals the total. The types come from the run states of the agents. If the main agent only waits for its helpers, it gets their state. KodoKuru records a `Shutdown` marker for agents that were running when it stopped. Thus the time when KodoKuru was off, and the wait for the unlock, count as waiting, not as working.

Workspace setting `time_summary`: `long` (default: 2 min or more, a checklist with two or more items, or eight or more tool calls), `always` or `off`.

## Inference inspector and diagnostics

The Inference panel shows exactly what the next request will contain:
- the engine and the model;
- the sampling and reasoning settings, the timeouts and the tool-call mode;
- the effective limits and their source;
- the current context estimate, compared with the compaction threshold;
- all permission limits that apply;
- the full system prompt and all tool schemas.

Below that, a table shows the previous model calls (`LlmCall` events) with:
- the purpose (turn, self-check, compaction, review);
- the result and the finish reason;
- the prompt and output tokens **as the server reports them** (or an estimate, marked as an estimate);
- the prefill time and the total time.

**Capture requests** (you enable it for each workspace) saves the exact request bodies to the `debug/requests/` folder of the workspace. API keys are never in a body (they go in headers that KodoKuru adds), and the folder never leaves the workspace.

**Export** (Settings → Export). The default *Diagnostics only* ZIP contains versions, engine and workspace settings, and model call statistics. It omits prompt text, agent tasks, conversation content, raw server errors and saved requests.

For a review, you can also select conversations, model reasoning, tool results, prompts, skills, ledger entries, tasks, checklists and evals. A conversation includes rewound events. Review data can include private text, file contents and command output. Check the ZIP before you share it. Saved model requests stay on this machine.

Members can export only their workspaces. Only admins can export global profiles, the skill library and evals. KodoKuru sends no usage data to the developers.

**Prompt profiles.** The part of the system prompt that sets the working style is a profile:
- `engineering` (the default for software work);
- `creative` for writing
- `minimal`;
- user profiles in `home/prompts/*.md`, which can also override the built-in profiles.

A workspace selects one profile and can add `prompt_extra`. An engine can add `prompt_append` for the needs of a specific model. The code enforces the rules that are important for safety (tool permissions, plan-first, read-only helpers, VM-only, approvals). Thus a prompt edit can never make them weaker.

## Agents and monitoring

An administrator creates each agent explicitly. Its normal workspace holds the conversation and reports. The `standing` section of `workspace.toml` records its role, instructions, schedule, machine assignments and the ID of the machine where the administrator approved it. Renaming changes its display name. The agent manifest uses version 3 so an older app skips it. Other workspaces and their databases keep their existing format. Agents cannot receive access to other workspaces or give them access. The Agent settings page controls the chat engine. System Monitoring has a restricted set of read-only KodoKuru tools. Existing Game Master workspaces keep their saved skills and dice tool. The template is no longer in the built-in list.

The first enabled monitoring option creates `machines/monitoring.sqlite3` inside the data home. This database stores switches by machine ID, enrolled machines, baseline readings, samples, warnings, service choices and check requests. It is outside individual workspaces so agents can share readings. The UI shows up to 60 samples and 25 actions per machine. When a new reading arrives, KodoKuru removes samples and actions for that machine that are older than seven days. Turning checks off preserves stored history. Use an encrypted disk to protect the data home.

The Linux sampler reads CPU, memory, root disk use, uptime, network totals, listening TCP socket counts, APT cache information, restart requests, service status and failed SSH login counts. It checks up to 500 recent entries in the SSH service journal. Missing tools or access can leave readings unknown. The baseline can detect changes in account and group files, the main SSH server configuration, the TCP listener set and the package database. These checks do not verify the integrity of the operating system.

Service discovery compares installed systemd units with their current state. It checks installed Debian packages and reads available updates from the APT cache. It does not change package lists. A running service can be disabled at boot. In this case, the display shows its current active state. KodoKuru checks systemd status only. For example, an active Tailscale service does not prove that the machine can reach its peers.

The `service_watch` table stores selections and the last expected state for each machine and service. The first scan selects detected common services. Other services require selection. A disabled service clears the expectation that it should run. An incomplete scan cannot confirm removal. A missing service stays visible until it returns or an administrator clears the selection. Past alerts stay in history. On upgrade, the latest reading supplies the initial service states.

The separate receiver uses TLS 1.3 and the KodoKuru provider that prefers hybrid X25519MLKEM768 key exchange. Certificate authentication uses the supplied CA and endpoint certificates. The receiver also checks the enrolled client certificate fingerprint and the monitoring switches. The sender initiates the connection and checks for a fresh reading request about every 15 seconds. The receiver can request only the fixed checks. It cannot send commands or file paths. The sender returns bounded structured data. Raw logs, account lists, file contents and commands stay off this link. The model tool excludes the configuration digests. It returns only selected services on enabled machines assigned to the agent.

When both ends negotiate `kodokuru-monitor/2` over TLS, the sender can report up to 160 service identifiers and states in a reading of up to 16 KiB. The list can include unselected service identifiers so administrators can select them. The sender omits descriptions, instance names and command lines. A custom service name can reveal installed software. Older connections retain the four basic service checks and the 4 KiB limit. A remote reading cannot enable local maintenance. The server checks local service and package state again before it sends a maintenance request to the helper. A sender with a valid identity can still misreport its own state.

### Host service

- The launcher installs `/usr/local/sbin/kodokuru-host`, `/etc/systemd/system/kodokuru-host.service` and `/etc/systemd/system/kodokuru-host.socket`. Enabling the service adds its link in `/etc/systemd/system/multi-user.target.wants/`. The socket is `/run/kodokuru-host.sock`, owned by `root:kodokuru`, mode `0660`. The optional foreground command `kodokuru-host serve` uses a Linux abstract socket and needs no unit files. Use one mode at a time.
- The launcher builds from the administrator’s checkout with the locked dependency versions. A temporary systemd account downloads Rust, compiles in a private `/tmp` and returns the helper to the administrator's `target/release/` directory. Only build trusted source and dependencies. The app’s own updates cannot update the installed helper.
- Both endpoints check Linux peer credentials. Only root and the dedicated local UID can submit requests or query status. The service has a read-only system view and no Linux capabilities. It holds one request and its result in memory. Only the separate root approval process can claim and run the exact pending ID and action. A web administrator can request an action while host monitoring is on. Agents have no approval tool. Treat requests from any process with the app UID as untrusted, even if the UI is off. The launcher can request dependencies before the web app starts.
- Each action has fixed commands. The choices cover missing build or VM packages, upgrading an existing Tailscale APT package, Ubuntu security updates with the supported default security origins, and restarting an active `nginx.service` or `tailscaled.service`. Updates can interrupt access. The security action requires `unattended-upgrades`. It refuses broader origins and explicit automatic restart or removal settings. Check the terminal and package manager logs for held packages, failures and restart requirements. Keep a separate administrator console available.
- The service logs a warning after 90 seconds without a heartbeat once the first heartbeat arrives. It does not restart KodoKuru. It counts matching SSH and sudo journal messages from the last five minutes, up to 500 lines per check, and returns numbers only. These counts can miss events. The system journal holds service events. The job ID and action identify a request. No raw journal lines go into the app.
- Turning off host checks stops the heartbeat and sends a cancellation for a pending request. If the helper is unavailable, check local status directly. Loss of the helper does not stop basic sampling. A user with control of the app account can imitate a heartbeat. A compromised host can give false readings. Use an independent external check to detect outages of the entire host.

## Environments

Commands run in **VMs that belong to the workspace**. By default, a workspace is *VM-only* (`vm_only = true`), so nothing runs on the KodoKuru machine itself. The KodoKuru machine is already a VM on Proxmox. Thus the workspace VMs are one level of nested virtualization (Proxmox → KodoKuru VM → workspace VMs). There is no additional "generic VM" layer. This is a decision, because a third level is not supported and is slow.

**How KodoKuru makes VMs.** Templates do not define VMs. During the design, the agent loads the `environments` skill and calls `propose_environments`. For each VM, it gives a name, a purpose that the user can judge, the CPUs, memory, disk, a provision script and optional `local_dirs`. KodoKuru first checks the proposal against the machine (CPUs for each VM, and total memory with 4 GiB left for the host). The user sees an approval card. There, the user can edit the sizes and the script, and then approve or reject with a note. After the approval, KodoKuru writes the recipes, sets the default VM, enables VM-only mode, and makes and starts the VMs. The tool result tells the agent exactly what KodoKuru made, with the edits of the user. (`env_policy = "auto"` does not show the card.)

The `Environment` trait has three implementations:
- `lima`: a Lima VM (QEMU/KVM) that KodoKuru controls through `limactl`;
- `host`: commands on the KodoKuru machine. KodoKuru refuses them in VM-only workspaces. In other workspaces, they always need approval;
- `none`: file tools only.

**How to start and stop VMs in the UI.** Start, Stop and Rebuild each ask first, in a dialog that tells what occurs. The first start builds the VM. A stop cuts off the commands that run. A rebuild deletes the VM. While a VM starts, its card shows a progress bar with the current step: preparing, downloading the image, creating, booting, connecting (with "check N of M"), running setup, finishing. KodoKuru reads the step from the log lines of Lima. A stop shows a moving bar. The raw log is in a collapsed *Log* section.

**KodoKuru shares files. It does not copy them.**
- `files/` is mounted read-write at `/workspace`, and `inputs/` is mounted read-only at `/inputs` (the default 9p mount of Lima on QEMU). Edits on one side are immediately visible on the other side.
- The file tools of the agent use the same paths: `/workspace/...` or a relative path for files, and `/inputs/...` for read-only reads.
- Shared folders are slow for thousands of small files. Thus a recipe can list `local_dirs` (`node_modules`, `target`, `.venv`). Each of these becomes a symbolic link in `files/` to `/var/lib/kodokuru-local/<dir>` on the own disk of the VM. On the host, the link points to nothing. This only means that the build output stays in the VM.

**Portability: the home folder contains all data.**
- The Lima data of each VM is in `envs/<name>/lima/`: the disk, the Lima configuration and the ssh key that the VM trusts.
- Lima makes Unix sockets in the instance folder. A socket path must be shorter than 108 characters (104 on macOS), and a workspace path is usually too long. Lima resolves symlinks in `LIMA_HOME`, so a link to the data folder does not help.
- Thus `LIMA_HOME` is a real, short folder in the cache, with a name from a hash of the data folder path. In it, `_config` and the instance folder are links to the data folder. Lima uses the short paths for its sockets, and the data stays in the workspace. A moved workspace gets a new folder.
- `limactl list` skips instance folders that are links. Thus KodoKuru reads the VM state from the PID files of Lima (`ha.pid` and the PID file of the VM driver).
- The image downloads of Lima go to the KodoKuru cache (`XDG_CACHE_HOME`), not to `~/.cache`.
- At each start, KodoKuru points the mounts to the current location of the workspace (`limactl edit --set`).
- `kodokuru stop` shuts down all VMs cleanly (in parallel, with a forced stop after 2 minutes) and flushes the databases. Thus you can copy the home folder to a different Ubuntu machine as it is.
- A test with the real Lima 2.2.1 makes a VM definition and moves the workspace. It then checks that Lima finds the VM at the new path, and that the mounts point to the new location.

**How commands run.** `limactl shell --workdir /workspace/... bash -lc …`, with a `timeout` in the guest and an additional safety timeout on the host. At a timeout or a stop, KodoKuru kills the process group. The first command starts a stopped VM automatically, and the UI shows the progress. The commands of read-only agents run with limits (see Verification above). The `host` environment refuses them, because it cannot limit them.

**KodoKuru enforces network isolation.** After provisioning, a recipe with `network = false` gets an nftables egress lock in the VM: table `inet kodokuru`, output policy *drop*, which accepts only loopback and replies on established connections. Thus `limactl shell` (an inbound ssh connection) continues to work. Agent commands then run as the user without privileges and with `no_new_privs`, so they cannot remove the table. KodoKuru checks the lock before each command and applies it again if it is missing. A test builds two network namespaces with a veth pair between them. It checks that the same ruleset blocks outgoing connections and allows incoming connections. The VM check confirms the lock in a real VM.

**VM check.** The setup wizard (and Settings → About) runs a check:
1. prerequisites;
2. Lima;
3. start a temporary Ubuntu VM in the cache;
4. write through `/workspace`, read `/inputs`, and confirm that `/inputs` is read-only;
5. apply the egress lock and confirm that outgoing connections fail;
6. delete the VM.

The base image stays in the cache for the first real VM. KodoKuru stores the result for each machine (`machines/<id>/vm-check.json`). Thus a home folder that you move to a new machine shows "not checked" there.

`kodokuru doctor [--fix]` checks KVM access, QEMU, `qemu-img`, the SFTP server, ssh, that the user is not root, and Lima. After you confirm, it can install missing apt packages. It can also download Lima into the cache and verify it with SHA-256 against the official `SHA256SUMS`.

## Process model and updates

- In a terminal, `./kodokuru.sh` displays the host administration menu for root. Other users can press Enter to continue to the app. The dedicated `kodokuru` account skips sudo and uses loopback by default. With no arguments and no `/dev/kvm`, it also skips VM setup. The host commands run before the app creates its cache or checks for updates.
- On a regular account, the source launcher prepares KodoKuru before it starts.
  1. It looks for an update with `git fetch`, shows the new commits and asks before it gets them. If there is no terminal, or if you answer "no", it starts the current version and tells you how to update. An update is always deliberate: `--update`, or "yes" here. After a pull, if the launcher changed, it starts itself again.
  2. It installs system packages through sudo/apt (build tools, QEMU, ssh, SFTP server, bubblewrap).
  3. It sets the `kvm` group and runs again with `sg kvm`.
  4. If they are missing, it installs Rust through rustup and Node 22 into the cache (verified with SHA-256).
  5. If the source code changed, it builds the web UI and the binary again.
  6. It starts KodoKuru.

  **If KodoKuru already runs, a run without flags asks before it changes anything.** It shows `kodokuru status`: the instance, the work in progress, and if a newer build is available. Then it asks "restart now?". Only if `git fetch` finds new commits, it also asks "update?" (as "update first?" if you answered yes to the restart). The default answer to the two questions is no. The answers become the flags below and use the same code. If the update replaces the launcher and the launcher starts again, the answers go to the new launcher. If you answer no to the two questions, nothing changes. If there is no terminal on stdin and stderr, the launcher asks nothing and changes nothing. The `start` command of the binary then shows the report and the flags. The flags:
  - `--update`: get and build only. The instance that runs keeps the old program.
  - `--force-restart`: `kodokuru restart`, optionally together with `--update`.

  The script handles these two flags and the `host` commands. It passes other options to the binary. `--no-update` and `--no-doctor` are global flags of the binary, and the script also uses them.
- **Activity report.** The server writes `run/activity.json` (0600). It writes the file again at each change and every 30 s. The file contains:
  - the agents that work, or wait for an engine, an approval or a login, or are paused, with the engine of each;
  - if the vault is locked;
  - eval runs, the VM check and Claude Code installations.

  `start`, `status` and `restart` read the file. Thus the command line can tell what a restart would stop, without a login. If the vault is locked, the report shows agents that are marked as running as waiting for login, because nothing runs until the login. KodoKuru finds a **newer build** through `/proc/<pid>/exe`: the replaced program shows as deleted, or the file is newer than the process.
- `kodokuru restart` shows the work that it stops. It stops cleanly (SIGTERM: runs pause and VMs shut down, with SIGKILL after 4 minutes). Then it starts again with the same bind address, port and TLS setting (kept in `run/info.json`).
- `kodokuru start` does the update check and then the prerequisite check (interactive questions need a terminal). Then it starts itself again as a detached process (`setsid`) and waits until the port answers. `--foreground` is for development and systemd.
- **Updates from Settings.** Use the current admin session for **Build update**. The request contains the action and the update ticket.
  Keep the HTTPS, session, role, unlocked vault and request header checks. Reject missing tickets and old password fields.
  Check the selected revision before building. Review active work and confirm the restart separately.
  After a restart, an admin signs in to unlock the vault.
  Test a build with the current ticket. Check that a member, an expired session and a stale ticket cannot start it.
- **Signed updates.** A release has a `release-manifest.json` that gives the version, size and SHA-256 of each archive. It also has a `release-manifest.sig.json` with an **Ed25519 signature and an ML-DSA-65 signature** (FIPS 204, through aws-lc-rs). KodoKuru installs an update only if these conditions are true:
  - **the two** signatures are valid for a key in the running binary (`assets/release-keys.json`), or for a key that an earlier signed manifest added;
  - the version is newer than the running version and newer than the newest version that KodoKuru ever accepted (rollback protection, kept in `home/update-state.json`);
  - the downloaded archive agrees exactly with the manifest.

  GitHub is only the transport. Manifests can add and revoke keys (rotation). An installation is always deliberate. `kodokuru start` only looks for an update, tells you that an update is available and asks "Update now? [y/N]". It never installs without a terminal. `kodokuru update` installs. KodoKuru replaces the binary atomically (it keeps the previous binary as `kodokuru.prev`) and starts itself again.

  Until the first release key is set up, builds trust no keys, and they never update themselves from downloads. Source checkouts update with `git pull` in `kodokuru.sh`, which trusts the git remote (see Intentional limits). [RELEASING.md](RELEASING.md) gives the steps for the maintainer.
- SIGTERM and SIGINT pause the runs without a mark as stopped. Thus the runs continue at the next start. Then KodoKuru stops the workspace VMs cleanly.

### Workspace names and settings

A workspace owner or administrator can rename a workspace from its menu or the settings header.
`PUT /workspaces/{id}/name` checks the previous name before saving the trimmed name in the manifest.
The ID, folder, reference aliases, grants and VM recipes stay the same. Notify other tabs through `WorkspacesChanged`.
Standing agents keep their own editor. Reject blank names, control characters and names over 120 characters.

Use one SettingsPage for Settings and Workspace settings. Separate layouts let the pages drift apart.
Show bold group headings with a divider in the left column. Keep the active section highlighted.
At 870 pixels or less in the main area, use a grouped section picker on both pages.
Keep the header, navigation and workspace save row in place. Let the fields scroll.
Keep workspace drafts and access selections when the user changes sections. Use the existing APIs.
Build the web app in the development VM with Node.js 22. Check both themes and both layouts in a browser.
Test long names, large fonts, permissions, references, saving and the return to chat.

### Browser and Desktop

An administrator opens one live display in a running workspace VM over HTTPS.
The Browser starts Firefox with a temporary profile. The Desktop starts Openbox and a terminal in /workspace.
The user starts in control. A session can stay open beside the chat.
The user can give the display to the main agent, watch, take over, and return control.
Keep the display in the selected VM. The host browser and its saved logins stay separate.

1. Build in the Linux development VM with Rust and Node.js 22. Test the display helper with Xvfb in Ubuntu.
   Use Pillow for JPEG frames, xdotool for input and Tesseract for visible desktop text.
   Use Playwright for the browser and page inspection. Give the workspace a setup script for the guest packages.
   Install them only at the user's request. Keep the VM network policy in force.
2. Start a fixed helper through Lima with a private display. Exchange bounded requests and replies over standard input and output.
   This avoids a public remote desktop port and keeps guest HTML out of the KodoKuru page.
   Hold the VM lease for the session. Check its revision, login, owner, role and workspace status.
   Close on disconnect, loss of access, idle timeout or VM exit. Do not record the viewer's input or frames in chat.
3. Use a private WebSocket with the same origin checks as the terminal.
   Deliver one frame at a time. Accept one controller at a time.
   The main agent uses `workspace_screen` through the normal permission checks.
   Invalidate earlier actions on each transfer. Only the user can give control to the agent.
   The agent can ask the user to take over and wait for control to return.
   Treat page text as untrusted data. Never ask the model to type a login secret.
4. Test input and viewing on real guest applications. Verify stale actions, failed setup, cancellation,
   agent restrictions, login expiry, disconnect and cross-workspace access. Check the release build and run the regression suite.

A workspace VM can run other programs that observe its display. Use a trusted VM and a test account.
After a handoff the agent can use signed-in pages. Tool calls and agent observations enter the normal workspace history.

## Web UI

The UI uses React and TypeScript. Vite builds it, and KodoKuru embeds it in the binary (`rust-embed`). It is a thin client: it uses REST for actions and state, and one WebSocket that sends events, streamed changes, VM logs, engine health and lock changes. After it connects again, it gets the events that it did not receive with `events?after=seq`. The light theme and the dark theme follow the system setting.

UI conventions (all screens follow them):
- **Workflow order.** If one action depends on another action, the later action does not show until the earlier action is done. Example: a new Claude engine shows "Install Claude Code" first. The sign-in shows after the installation. The name, the model and **Add engine** show after the sign-in, or after "sign in later". A numbered list of steps shows where you are. The next action is the primary (filled) button.
- **Spacing and sizes.** Buttons in a column keep their natural width (only `.btn.wide` fills the column). Groups of buttons go in `.row-actions` or `.actions-row`. Text areas fill their container. Checkbox labels are block-level.
- **Narrow screens.** Below 860 px, the workspace list and the side panel open as overlays.
- **The chat box.** In both chats, Enter sends on PCs and starts a line on phones. Use Send or Ctrl+Enter on either device. Stop appears while the agent runs. The row below it has **+** (attach) on the left. On the right, it has quick selectors for this workspace: the **engine** of the agent (shown by the model name), the **thinking** level and the working mode (**Auto** or **Plan first**). Each selector opens a menu with a check mark on the current selection. A change saves the workspace settings and applies from the next model call. If an agent has its own engine, the engine selector shows it, but you cannot change it there.
- **No browser pop-ups.** Questions and confirmations use the dialog of the app (`confirmDialog` in `components/Dialog.tsx`), never `alert`, `confirm` or `prompt`. Destructive actions have a red button and tell what you lose. Escape or a click outside the dialog cancels it.
- **Writing style.** Text in KodoKuru (documents, UI text, commit messages and pull requests) uses ASD-STE100 Simplified Technical English where possible.
- **Settings pages** (admins): Engines, Secrets, Skills, Working styles (the prompt profiles), Evals, Users, Security, Export, About. Members see Security, Export and About.
- **Destructive actions in a list** use a red outlined button (`.btn.ghost.danger`), not a solid red button. The solid red button is for the final confirmation in a dialog.
- **Each setting tells what it does.** An ⓘ next to the name of each setting shows the explanation at once on hover or keyboard focus. A click or a tap keeps the text open under the setting (phones have no hover). A setting that depends on another shows only when it applies (for example, the reviewer engine shows only with the independent reviewer).

**Workspace settings** has six sections. Open it from the workspace menu in the sidebar.
- *Agent*: the way of working, the working style, the writing style, the time-taken summary and extra instructions.
- *Engines*: the agent engine, the thinking level, the helper engine, the number of helpers at the same time, and the time to wait for an offline engine.
- *Checks*: the checklist rule and its reminders, and the check before a reply counts as done (with its settings).
- *Permissions*: the owner, "run commands only in VMs", the approvals, and the engines that the agent can use.
- *Workspace access*: the workspaces that this workspace reads (tick any number, each with a role), and the workspaces that read it, each with *Remove access* (see *Workspace references*).
- *Advanced*: the step limit, continuations, the size of tool results, compaction, checkpoints, the default VM and the capture of requests for debugging.

**Sidebar.** Group headers are at the left edge, and their workspaces are one step in. Each workspace has a drag handle on the left, before its status dot. A group has its drag handle at the right end of its header. The handles show when the pointer is on the row, and always on touch screens. The arrow keys on a handle also move it. For an admin, the own workspaces come first. Below a line, the checkbox *Show users' workspaces* shows or hides the groups of all other users (when it is off, a count shows). Each user group has its own drag handle and its own hide/show. KodoKuru keeps the order and the hidden groups for each user on the server (`home/ui/<user>.json`). Thus they are the same on all devices. A new workspace shows at the top of its group. On a narrow screen, hide/show and the drag handles do not close the sidebar.

**Delete a workspace.** The ⋯ menu of a workspace has *Delete workspace…*. You must type the name of the workspace. The server checks the name too. KodoKuru stops the agent, deletes the VMs with their disks, and then deletes the folder. If it cannot delete a VM, it deletes nothing. Workspaces that read the deleted workspace stop reading it.

**Downloads after the reply.** Give the main agent delivery instructions on each supported chat engine.
Apply these instructions when `attach_file` is available, even if the workspace does not load a skill.
The agent uses the request and the conversation to select the finished files for the user.
A completion check considers missing requested downloads. Respect requests for text only or delivery through Git.

Keep the existing checks on workspace paths. Only a successful `attach_file` call supplies a download card.
Never infer a download from a path in prose, an uploaded file or an intermediate output.
Keep the event log in time order. Group the cards after the reply, verification and timing for that request.
Use the last caption for a repeated path. A new request can offer the same file again.
Keep image previews, captions, Open and Download. A folder downloads as a ZIP.
The card points to the current workspace file. It does not create a copy.

When a page starts in the middle of a request, include the earlier attachment events for that request.
Keep their sequence numbers. Leave the page cursor unchanged. Skip events removed by a conversation rewind.
Test a workspace with no delivery skill, failed attachments, multiple files, streaming, a later request, reload and rewind.

## Status

Built and tested (124 automated tests, and browser runs against a mock engine):
- **File explorer** (the real HTTP API, `kk-server/tests/files.rs`):
  - upload into new folders, and no overwrite without a warning;
  - refusal of a save to a file that changed;
  - binary detection, mkdir, rename and delete;
  - refusal to move a folder into itself, and refusal of the top folder and of paths outside it;
  - the inputs root, folder downloads as .zip and forced download of HTML;
  - no access for members to the files of other users.
- **Users and roles** (the real HTTP API, `kk-server/tests/users.rs`): members cannot get to secrets, users, evals, Claude Code, Codex or engine changes. They see only shared engines, without their configuration. They see only their own workspaces, and each route into the workspace of a different user answers "not found". They cannot select engines that are not shared, at creation or in the settings. They cannot unlock after a restart (tested with a second server on the same home). Admins see all workspaces and can give them to other users. Password changes and resets end the other sessions. When you remove a user, the sessions of that user end. Admins cannot remove themselves or make themselves members. Vault tests check the migration from version 1, promotion and demotion, and the rule that there is always an admin who can unlock.
- **Inference** (mock OpenAI-compatible servers):
  - configured parameters go to the server with no change;
  - KodoKuru refuses reserved `extra` fields;
  - KodoKuru reads the context of the backend from `/models`;
  - KodoKuru separates length, filtered and incomplete endings;
  - KodoKuru reports a cut tool call and never runs it;
  - KodoKuru waits for slow prefill, and gaps between tokens stay limited;
  - UTF-8 characters and `<think>` tags divided across chunks, and literal angle brackets.
- **Agent loop** (scripted mock engine):
  - cut replies never run partial tool calls, and repeated cuts pause the run;
  - engine settings stay the same through the agent loop;
  - a verification failure never counts as a pass (FAIL after the limit, a verdict that KodoKuru cannot parse, a missing reviewer skill);
  - reviewers are read-only by design;
  - plan-first blocks changes until the approval;
  - compaction keeps the requirements and the originals;
  - the ledger stays after compaction and goes to reviewers;
  - KodoKuru can read all parts of files larger than 2 MiB and of long outputs;
  - a rewind restores files and the conversation, and you can undo it;
  - an edit of a message puts the files and the conversation back to the state just before it (only your own messages; no undo point);
  - `attach_file` adds a card for a workspace file, and refuses `/inputs` and missing paths;
  - the export contains the selected parts, and never workspace files or secret values (KodoKuru replaces them). The export of a member contains only the workspaces of that member (`kk-server/tests/export.rs`);
  - the time-taken summary follows its setting and shows below the final reply. Its total includes waits (approval, queue, restart, the waits of helpers). The summary lists the waits by type and removes them from the phases (`timing` unit tests);
  - the thinking level of the workspace goes to the model call, mapped for each backend;
  - earlier features: checklist reminder, skills, parallel helpers, reviewer FAIL then PASS, continue after a crash, locked runtime, evals, VM proposals, the memory budget, read-only `/inputs`.
- **Kernel level:**
  - read-only limits against the real kernel (bind remount, `no_new_privs`, cannot be removed);
  - the nftables egress lock in two network namespaces (outgoing connections blocked, incoming connections allowed).
- **Cryptography:**
  - post-quantum TLS handshake against the real server configuration;
  - real Chrome negotiates `X25519MLKEM768`;
  - hybrid release signatures: sign, verify, refusal of changed files and of rollback, through unit tests and the CLI.
- **Lima:** create, edit, list and delete with the real Lima 2.2.1, which includes a workspace moved to a different path.
- **UI** (headless Chrome against a mock engine):
  - a plan-first run with an edited plan;
  - a cut reply and its continuation;
  - the ledger, and an independent review that shows as *Verified*;
  - the Inference panel, and the edit and removal of a message (light, dark and narrow);
  - two workspaces on an engine with one slot: the second workspace shows *Queued* in the chat and in the sidebar, and then a time summary;
  - attachment cards (file, image preview, folder), and how to open one in the file window;
  - the model list of the engine form, and its error;
  - Settings → Export;
  - the progress bar of a VM that starts, its collapsed log and the Stop confirmation. The test puts the VM state and the log into the page.

Claude Code engine: "Claude Code engine → Tests" above tells what we ran against the real CLI, and what we did not run.

Not verified on real hardware yet:
- The start of Lima VMs on real KVM (the Proxmox guest with nested virtualization), and with it:
  - the network-isolation step of the VM check in a real VM;
  - read-only limits in a VM;
  - the built-in VM evals.
- Real local models through oMLX: the reasoning-history settings for each model, the prefill times, and if the continuation prompt works well for a given model.
- The full signed release workflow. It needs the `KODOKURU_RELEASE_KEY` secret and a first tag. (The static musl build with aws-lc-rs that it uses passes in CI at each push.)

### Intentional limits

- **Helpers that change files run one at a time**, not in separate worktrees or overlays. This prevents all merge conflicts, but writers do not run in parallel. Read-only helpers still run in parallel.
- **Checkpoints do not include VM disks.** A snapshot of a qcow2 disk of many GiB for each run would be slow and large. A rewind includes the workspace files that the VMs share, and you can provision VMs again from their recipes.
- **Source checkouts trust the git remote** (`git pull` over HTTPS, with post-quantum key exchange where GitHub supports it). Signed tags can close this gap later. Binary updates have independent signatures.
- **The signature of the TLS certificate is classical** (ECDSA P-256), because browsers do not accept ML-DSA certificates yet. The key exchange is post-quantum.
- **Plain-HTTP engines** (a typical oMLX on the LAN) are not encrypted. The UI shows a flag for them. To repair this, put the engine behind HTTPS.
- **KodoKuru does not encrypt workspace data at rest.** Use full-disk encryption (see the assessment above).
- **Token values are only as good as the values of the server.** If the server does not report usage, KodoKuru shows estimates as estimates and stores "unknown" in evals.

Also not built yet: macOS hosts.

## Roadmap

1. First real runs against oMLX. Tune the profiles, skills and verification with real models, with the evals.
2. Start Lima VMs on the Proxmox guest, and run the VM evals there.
3. Diff views for edits.
4. An MCP client, so that agents can use current tool servers.
5. Automatic skill suggestions from eval failures and repeated corrections.
6. Optional encryption at rest for each workspace and signed git tags for source updates.
