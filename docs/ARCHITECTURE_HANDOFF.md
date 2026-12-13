# Architecture handoff: project-first KodoKuru, portable environments and workspace applications

Status: **This is a proposal for review. It does not give approval to implement.**
Baseline: initial-implementation, commit 38593b5 (PR #1).

## 1. Background and reasons

KodoKuru is a general-purpose, self-hosted LLM harness. It is not only a coding agent. The current Workspace abstraction already combines these items: the objective of the user, one principal agent, skills, durable state, files, history, verification and optional execution environments. The current templates (software development, reverse engineering, Game Master and general purpose) show this intent.

We compared KodoKuru with Coder. The comparison included the Coder workspace lifecycle, declarative provisioning, remote IDEs, native AI agents and application access. Coder gives mature development infrastructure. It is not efficient to implement again all the features that established tools already give. Coder also supports project-level organization and agent workflows that are not about code. Persistent memory or concurrent agents alone do not make KodoKuru different.

But the project-first design of KodoKuru is worth keeping. One installation must be able to run an interactive Game Master and a long reverse-engineering investigation. It must also be able to run software development, research, media production or automation. These workloads need different models, permissions, tools, interfaces, verification policies and latency. A project can need no VM, or many VMs. Its objective and its knowledge must stay when an execution environment is replaced.

The opportunity is to combine the project intelligence and local portability of KodoKuru with mature external components. KodoKuru must not try to be one more remote IDE platform that competes with Coder. The proposed difference is an ability that you can measure independently: KodoKuru runs different AI projects reliably and efficiently on shared, limited compute resources.

This is a direction to validate. It does not claim that KodoKuru is already better than Coder.

## 2. Decisions and limits

- Keep the current Rust harness, one principal agent in each workspace, optional helpers with a new context, and independent verification. Do not add a permanent agent hierarchy that the user must use.
- Keep the current Workspace as the logical project and the isolation boundary. You can rename it to Project, but this is optional. Do not add one more Workspace/Project/Chat layer.
- **Keep native Lima VM provisioning as the default.** For this use, a self-contained workspace that you can copy to a different compatible machine is more valuable than a dependency on external infrastructure.
- Do not make Coder, Terraform, OpenTofu, Proxmox APIs, Kubernetes or a separate control plane necessary. Consider external providers later only if a real need is larger than their complexity and their loss of portability.
- Use code-server as an optional IDE for the human. Use the Coder pattern for workspace applications. Do not replace the KodoKuru agent loop with an IDE extension or with Coder Agents.
- Extend the current components in small steps. Keep the current data, security policies and functions.
- Give priority to inference scheduling that knows the workload, and to project capabilities that you can use again. These are more important than the same features as coding harnesses.

## 3. Portable native environments

### 3.1 Keep the current provisioning model

The current `kk-env` Environment trait, the Lima recipes and the disks that the workspace owns are a good base. Improve them. Do not add a necessary dependency on infrastructure as code.

Keep environment specifications declarative, validated and versioned. A recipe must describe these items: the supported OS, image and architecture, the CPU, memory, storage, network, mounts and optional applications. Pin or verify downloaded images and packages where possible. Keep the resolved configuration and the application metadata with the workspace. A recipe is not a privileged provisioning script that can do anything. Agent proposals still need enforced approval and capabilities from an allowlist.

Keep durable workspace data separate from infrastructure that you can replace. Durable data is the files, inputs, ledger, state, history, checkpoints and configuration. Infrastructure is the OS, the packages and temporary test VMs. The user can also keep VM disks and installed tools as part of the portable workspace.

Support zero, one or many environments. A project without a VM must not have to start a VM. A project without a VM must not get unrestricted access to the shell of the host.

### 3.2 Make portability a contract that tests prove

The current documented migration of the full home folder is a good baseline. Find exactly what is necessary to move **one workspace**, and also the full KodoKuru home. Do not say that workspace-only migration works until you have examined and tested the dependencies.

- Before an export, stop agents, IDE sessions and VM writes. Stop the VMs cleanly, and close and flush the durable stores.
- Make a list of what belongs to the workspace and what is global: engine settings, the vault, the skill library, the release and runtime cache, and the virtualization dependencies of the host.
- Use paths relative to the workspace where possible. Find and correct absolute Lima paths, machine-specific sockets, network settings and runtime state that KodoKuru makes again.
- Do not export global credentials or other workspaces without telling the user. Use an explicit, protected export and import, or connect the engine and secret references again on the destination.
- Keep the VM disk contents, application settings, installed tools, file metadata, checkpoints, project state and history. Document the correct copy methods, the procedure for sparse disks and the integrity checks.
- On the destination, validate the architecture, virtualization, storage, permissions, image dependencies and available inference endpoints. If a check fails, stop with a clear recovery procedure. Do not build a disk again or discard a disk without telling the user.
- Do not promise that VM disks work across all architectures. Do not promise seamless live migration.
- Verify that a migrated project continues safely. An interrupted job must not do an irreversible action two times. Do not automatically continue external actions without their original approval.

Proposed acceptance test:
1. Stop a workspace that contains a VM, an installed IDE, a custom extension and settings, files, a ledger and an interrupted task.
2. Move it to a second compatible Linux host.
3. Open it again. Verify the files, the VM start, the application readiness, the history, the state and the correct recovery of the task.

Test the migration of the full home folder separately. Make sure that a workspace-only export does not leak unrelated secrets.

### 3.3 Lifecycle and readiness

Show progress without blocking the UI. Show explicit states: provisioning, starting, ready, stopping, stopped, failed and recovery. A guest that starts is not yet ready. Before you give access, verify the workspace mount, the read-only inputs, the network policy, the execution identity and the necessary application capabilities. If a verification fails, block access and give a useful repair procedure. Start applications only when a user or agent asks for them. An idle shutdown must consider agent jobs, terminals, user work that is not saved, and keep-alive settings. Never destroy persistent disks automatically.

External environment providers are a possible future option. They are not a current target. If you add them later, use adapters that know their capabilities, and clearly show which resources are external and not portable. Do not make native portability or security weaker to fit the abstraction.

## 4. Workspace applications and code-server

### 4.1 Purpose

code-server gives the human a mature browser-based IDE in the VM of the project, with a terminal, Git tools, a debugger and extensions. It does not make the LLM more intelligent. The agent must continue to use its native file and command tools. It must not operate the IDE through simulated UI actions.

The human and the agent must see the same files at /workspace, with the same toolchain. There must be no separate source checkout that is not synchronized. Read-only inputs must stay read-only.

Implement a small, generic application registry. Do not make a fixed layout for one IDE. Each application entry must give these items: its environment, its start and stop method, its readiness probe, its authorized route, its access policy, and its installation and configuration version. Start with code-server. Add other applications only when there is a real use for them (terminal, web preview, remote desktop, JupyterLab, a game interface). A desktop-only program such as Ghidra needs a remote desktop. Do not assume that it has a browser endpoint.

### 4.2 First implementation

1. Make the application optional for each supported Linux VM, through a template, a profile or the workspace settings. Do not change current projects without approval.
2. Install verified, pinned code-server releases for the correct OS and architecture. Support an approved offline installation, or clearly tell why the installation needs network access. Never bypass a no-network policy, also not for a short time.
3. Run code-server as a guest user without privileges. Give it access to the approved workspace only, not to the host. Keep the IDE settings and extensions on the VM disk or in data that the workspace owns. Start it only when the user asks.
4. Add an action in the workspace UI that opens the IDE. At first, open it in a separate browser tab. Show clear status for installation, start, stop and errors, and connect again after an interruption. Embedded tabs and access from desktop VS Code are optional later steps.
5. Add an authenticated application proxy through KodoKuru. It must also do WebSocket and HTTP upgrades. Do not make the guest service public. Do not make the user log in again if the proxy can enforce identity and access securely.
6. Find file changes that come from outside the agent, and prevent conflicting edits. Show the changed files and their diffs. Do not overwrite changes without telling the user. An agent checkpoint does not give approval to discard user work.

### 4.3 Security requirements

An IDE can execute code (through its terminal, extensions, tasks and built-in port proxy). Treat it as guest access, not as a text editor.

- Enforce application and environment authorization for each request and each connection. Do not allow access across workspaces, to random host destinations, or unrestricted port forwarding.
- Prefer a different origin for each application, with host-only cookies and short-lived, limited access. Validate the origin and host, CSRF and WebSocket authentication. Do not give JavaScript that the guest serves access to the KodoKuru control plane. Remove access at logout, at lock, when workspace permissions change and at stop. Examine embedding separately.
- Limit proxy destinations to approved pairs of environment and service. Prevent SSRF, path traversal, DNS rebinding and direct access that bypasses the proxy. Do not trust redirects that the guest controls. Use verified readiness, and block access if verification fails.
- Do not give the guest access to the credential vault of the control plane, to infrastructure credentials or to unrelated projects. Keep network isolation and the read-only limits of the reviewer. An agent must not use the IDE to go around the tool policies.
- Limit the code-server port proxy, the installation of extensions and telemetry as necessary. Do not add host mounts or privilege escalation to make an IDE feature work.
- Clearly separate interactive access that the user starts from changes that the agent makes with approval. Plan-first mode must prevent unauthorized agent changes, also when the human has an IDE open.
- Keep the current PQC requirements (see section 8). Verify all relevant transport segments. Do not assume that the TLS of the frontend protects guest traffic.

Acceptance tests:
- authenticated start and reconnection;
- unauthorized and cross-project access is refused;
- the guest service cannot be reached directly from outside its boundary;
- WebSocket operation;
- a guest with network isolation stays isolated;
- the IDE and the agent see the same files;
- concurrent edits do not lose data without a warning;
- rollback finds and protects manual changes;
- applications start again after a migration.

### 4.4 Later IDE integration (not a prerequisite)

Consider a small KodoKuru VS Code extension. It can send selected code, file references, diagnostics or review requests to the current principal agent. It must keep the project history and the permissions. It must not start an unrelated second agent. Do not install a different AI coding harness by default. Validate API tokens with the minimum privileges, and do not send full files or secrets by accident.

## 5. Inference scheduling that knows the workload

The current runtime has a global engine catalog and a concurrency semaphore for each engine (`kk-agent/src/runtime.rs`). This is a good baseline. But a limit on simultaneous requests is not the same as scheduling that considers latency.

Add a central scheduler in small steps. It must serve all inference calls that use shared capacity: principal agents, helpers, reviewers, evals and the supported media engines.

- Configure physical resource pools separately from logical model and engine entries. Different model IDs or endpoints on the same backend must not go around the capacity limits by accident.
- Define project workload classes (interactive, normal, background, batch), limits for each project and optional reserved capacity. Give priority to interactive requests. Keep the allocation fair, and prevent starvation with aging or weighted allocation.
- Show these states: queued, running, waiting for engine, cancelled and completed. Where available, show the queue delay, the time to prefill and to the first token, the generation time and the token usage.
- Support cancellation, and backend-specific batching or preemption only where you have verified it. Do not release a slot early if the backend continues to compute. Separate a local stream cancellation from a confirmed stop of the backend.
- Do not change model parameters that the user selected, cut the context, change models or reduce reasoning to get more throughput without telling the user. Changes to budgets and routing must be explicit, and the user must be able to examine them.
- Keep the web UI and the control plane responsive when inference, provisioning, builds or evals are busy. Do not use blocking shared locks or queues without a limit.

Example: a Game Master needs a conversation with low latency while a reverse-engineering job runs in the background. The scheduler sends the next request of the Game Master before the queued background work. It also makes sure that the background job continues to make progress. On a model server with one slot, it is possible that you cannot interrupt a large prefill that is in progress. If the backend cannot preempt, use background requests with a limit, separate engines or reserved capacity. Clearly tell the user about the latency that remains.

Acceptance tests:
- deterministic scheduler tests for priority, fairness, cancellation, shared backend capacity and engine outage;
- mixed-workload benchmarks against a baseline, with p50 and p95 interactive latency, queue delay, throughput and background progress.

Agree on quantitative targets from measurements on the real hardware before you say that a change is an improvement.

## 6. Project profiles, modalities and state that you can use again

Extend the current templates (general, software-dev, reverse-engineering, game-master). Do not replace them with a new, parallel schema. A profile describes skills, prompts, verification, environment requirements, applications, authorized engines and modalities, resource priorities and the lifecycle policy. Allow user-defined profiles with versions, and explicit updates that do not change current projects without telling the user.

The engine catalog already defines chat, TTS, image, STT and embeddings. Verify which of these work fully from end to end. Separate the configuration support from the runtime capabilities that really work. Where necessary, add vision and audio input and output as capabilities with permissions that projects can use again. Do not add fixed branches for the Game Master only. Use separate engines where applicable, and do not send data to external providers automatically.

Keep the state durable, structured and independent of the context window. Extend the current ledger and state tools to support engineering requirements, test history, reverse-engineering evidence and hypotheses, game world state, inventory and continuity. Keep the provenance, versions, project isolation and safe rollback. Treat content from tools or files as data that you do not trust, not as instructions.

The current agent execution can already continue after a stop. Extend it to scheduled or event-triggered work with limits only after the core lifecycle is reliable. Use durable task IDs, explicit approval and stop conditions, budgets, idempotence and visible states. Do not make inference loops that nothing controls.

## 7. Global visibility and collaboration

Give a global dashboard for projects and resources. It must show current activities, inference queues and usage (when you can measure it), VM and application readiness, pending approvals, failures and progress. The user must be able to change authorized priorities, and to pause, continue or stop jobs, without a frozen UI. Keep project content isolated. Global operational summaries must not leak sensitive content from a different project.

Keep one principal agent and its project history. Use helpers only when parallel work, independent verification or context isolation really gives better results. Continue to enforce plan approval, the read-only limits of reviewers, reliable checkpoints and an honest verification status.

## 8. Security, PQC and diagnostics

Keep the current vetted hybrid TLS and the release approach with two signatures where applicable. Keep the vault and isolation guarantees. Examine all new channels: browser to control plane, control plane to guest, inference server, package delivery and the optional remote IDE. Use standardized PQC or hybrid cryptography where possible. Some parts do not support it. For each of these parts, record the affected data and the risk that an attacker records data now and decrypts it later. Also record the authentication limits and the mitigations. Do not say that the protection is PQC from end to end until you have verified the negotiated protection on all relevant network segments. Do not use custom cryptography.

The current documentation says that KodoKuru does not encrypt workspace data. Keep this distinction. Document how to use encrypted storage and how to protect portable exports.

Log all important events: provisioning progress, lifecycle changes, failures, scheduler times, application proxy status and readiness checks. Remove credentials, tokens, URLs, command output and sensitive metadata from logs. Exported diagnostics must never contain workspace files, source code, prompts, conversation content, secrets, VM disks or raw file contents. Keep an opt-in local inspection of inference separate from diagnostic exports.

## 9. Proposed delivery order

1. **Baseline and portability:** examine the current code, tests and workspace migration. Define the limits of durable data. Make Lima readiness and lifecycle stronger, and add regression tests. Do not do large refactors.
2. **Workspace applications:** make a minimal application registry and a secure proxy design. Add an optional code-server installation and start. Add shared-file editing and the procedure for conflicts and rollback. Prove portability and isolation before you add more applications.
3. **Resource scheduling:** add shared engine pools, priority and fair scheduling, queue visibility and safe cancellation. Test interactive and background work at the same time.
4. **Profiles and modalities:** extend the current templates, verified engine capabilities, structured project state and UI selections.
5. **Autonomous work and evaluation:** scheduling with limits, a better global dashboard, mixed-workload evals, comparison with current harnesses, and protection for skill promotion and against regressions.
6. **Optional integrations only when necessary:** a VS Code extension, other applications, adapters for remote providers. No necessary dependency on Terraform, OpenTofu, Coder or Proxmox.

Keep changes small, and make sure that you can test each change independently. Record architecture decisions and the reasons why you did not select the alternatives. Keep the current tests, and add a new test for each regression that you repair. Compare KodoKuru with established harnesses. Use the same model, inference parameters, start state, tasks and hardware. Measure correctness, the regression rate, tokens, latency and the total task time. A larger number of features does not mean more intelligence.

## 10. Handoff to the agent that implements this

First, examine the real implementation, which includes:

- [Current design](DESIGN.md)
- [Configuration and engine catalog](../crates/kk-core/src/config.rs)
- [Runtime and current inference slots](../crates/kk-agent/src/runtime.rs)
- [Environment trait](../crates/kk-env/src/lib.rs) and [Lima backend](../crates/kk-env/src/lima.rs)
- [Workspace persistence](../crates/kk-store/src/workspace.rs), [checkpoints](../crates/kk-store/src/checkpoints.rs) and [agent workspace](../crates/kk-agent/src/workspace.rs)
- [Current templates](../assets/templates), [skills](../assets/skills) and [evals](../assets/evals)
- [Server API](../crates/kk-server/src/api.rs), [authentication](../crates/kk-server/src/auth.rs), [TLS](../crates/kk-server/src/tls.rs) and [web UI](../web/src)

External references for feasibility research: [Coder](https://coder.com/docs), [code-server](https://github.com/coder/code-server), [Lima](https://lima-vm.io/). Before you select dependencies, verify the current APIs, versions, distribution terms and integration limits. These links are only start points. They do not prove that an integration already works.

Before you write implementation code, give a review and a concrete plan in phases. Identify what already exists, the real gaps, the affected modules, the data migration, the risks, the dependencies, the acceptance criteria and estimates of complexity. Question abstractions that are not necessary, and recommend simpler alternatives. Separate documented intent from behavior that tests prove. Report open security and portability problems. Do not go around them.

**Do not start the implementation until the user explicitly approves the plan.**

The project is the durable entity. Agents, models, interfaces and execution environments are resources that serve it.
