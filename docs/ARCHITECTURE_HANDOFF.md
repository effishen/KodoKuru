# Architecture handoff: project-first KodoKuru, portable environments and workspace applications

Status: **Proposal for review — not authorization to implement.**
Baseline: initial-implementation, commit 38593b5 (PR #1).

## 1. Background and motivation

KodoKuru is a general-purpose, self-hosted LLM harness, not exclusively a coding agent. Its current Workspace abstraction already combines the user's objective, one principal agent, skills, durable state, files, history, verification and optional execution environments. The existing software-development, reverse-engineering, Game Master and general-purpose templates demonstrate this intent.

We recently compared it with Coder, including Coder's workspace lifecycle, declarative provisioning, remote IDEs, native AI agents and application access. Coder provides mature development infrastructure, and it would be wasteful to independently reimplement every feature that established tools already provide. Coder also supports project-level organization and non-coding agent workflows; neither persistent memory nor concurrent agents alone is a defensible differentiator.

Nevertheless, KodoKuru's project-first design is worth retaining. A single installation should be able to host an interactive Game Master and a long-running reverse-engineering investigation, as well as software development, research, media production or automation. These workloads need different models, permissions, tools, interfaces, verification policies and latency characteristics. A project may need no VM at all, or several VMs. Its objective and accumulated knowledge should survive the replacement of any execution environment.

The opportunity is to combine KodoKuru's project intelligence and local portability with mature external components, rather than to compete with Coder as another remote IDE platform. The proposed differentiator is an independently measurable ability to run heterogeneous AI projects reliably and efficiently on shared, finite compute resources.

This is a direction to validate, not a claim that KodoKuru already outperforms Coder.

## 2. Decisions and boundaries

- Retain the existing Rust harness, one principal agent per workspace, optional fresh-context helpers and independent verification. Do not introduce a compulsory permanent agent hierarchy.
- Retain the current Workspace as the logical project and isolation boundary. A cosmetic rename to Project is optional; do not add another Workspace/Project/Chat layer.
- **Keep native Lima VM provisioning as the default.** A self-contained workspace that can be copied to another compatible machine is more valuable for the intended use case than dependence on external infrastructure.
- Do not require Coder, Terraform, OpenTofu, Proxmox APIs, Kubernetes or a separate control plane. External providers may be considered later only if a concrete need justifies their complexity and reduced portability.
- Adopt code-server as an optional human-facing IDE and borrow Coder's workspace application pattern. Do not replace the KodoKuru agent loop with an IDE extension or Coder Agents.
- Extend existing components incrementally; preserve existing data, security policies and working functionality.
- Prioritize workload-aware inference scheduling and reusable project capabilities over feature parity with coding harnesses.

## 3. Portable native environments

### 3.1 Preserve the existing provisioning model

The current `kk-env` Environment trait, Lima recipes and workspace-owned disks are appropriate foundations. Improve them rather than introducing a mandatory infrastructure-as-code dependency.

Keep environment specifications declarative, validated and versioned. A recipe should describe supported OS/image and architecture, CPU, memory, storage, networking, mounts and optional applications. Pin or verify downloaded images/packages where practical. Keep resolved configuration and application metadata with the workspace. A recipe is not an arbitrary privileged provisioning script; agent proposals remain subject to enforced approval and allowlisted capabilities.

Separate durable workspace data (files, inputs, ledger, state, history, checkpoints and configuration) from replaceable infrastructure (OS, packages and temporary test VMs), while allowing the user to retain VM disks and installed tools as part of the portable workspace.

Support zero, one or several environments. No-VM projects must not be forced to boot a VM, and lack of a VM must not grant unrestricted host shell access.

### 3.2 Make portability a tested contract

The existing documented full-home migration is a useful baseline. Confirm exactly what is required to move a **single workspace** as well as the entire KodoKuru home. Do not claim workspace-only migration works until dependencies have been audited and tested.

- Quiesce agents, IDE sessions and VM writes; stop VMs cleanly and close/flush durable stores before export.
- Inventory what belongs to the workspace versus global engine settings, vault, skill library, release/runtime cache and host virtualization dependencies.
- Use workspace-relative paths wherever possible; detect/reconcile absolute Lima paths, machine-specific sockets, networking and regenerated runtime state.
- Do not silently export global credentials or other workspaces. Use explicit protected export/import or rebind destination engine and secret references.
- Preserve VM disk contents, app settings, installed tools, file metadata, checkpoints, project state and history. Document appropriate copying methods, sparse disk handling and integrity checks.
- Validate architecture, virtualization, storage, permissions, image dependencies and available inference endpoints on the destination. Fail with a clear recovery path rather than silently rebuilding or discarding a disk.
- Never promise arbitrary cross-architecture VM disk compatibility or seamless live migration.
- Verify that migrated projects resume safely and interrupted jobs cannot duplicate irreversible side effects. Do not automatically resume external actions without their original authorization.

Proposed acceptance test: stop a workspace containing a VM, installed IDE, custom extension/settings, files, ledger and an interrupted task; move it to a second compatible Linux host; reopen and verify files, VM boot, application readiness, history, state and correct task recovery. Test full-home migration separately and check that unrelated secrets do not leak on workspace-only export.

### 3.3 Lifecycle and readiness

Expose non-blocking progress and explicit provisioning, starting, ready, stopping, stopped, failed and recovery states. A guest boot alone does not establish readiness. Verify the expected workspace mount, read-only inputs, network policy, execution identity and required application capabilities before granting access. Failed verification must fail closed with useful remediation. Start applications only on demand; idle shutdown must account for agent jobs, terminals, unsaved user work and explicit keep-alive settings. Never destroy persistent disks automatically.

External environment providers are a future option, not a current implementation target. If eventually added, use capability-aware adapters and clearly label which resources are external/nonportable. Do not weaken native portability or security to fit the abstraction.

## 4. Workspace Applications and code-server

### 4.1 Purpose

code-server gives the human a mature browser-based IDE, terminal, Git tooling, debugging and extension ecosystem inside the project's VM. It does not make the underlying LLM smarter. The agent should continue using its native file and command tools, not operate the IDE through simulated UI interactions.

The human and agent must see the same canonical files at /workspace, with the same toolchain. There should be no separate unsynchronized source checkout. Keep read-only inputs read-only.

Implement a generic but small application registry rather than a hardcoded IDE-centric layout. An application entry should identify its environment, launch/stop mechanism, readiness probe, authorized route, access policy and install/configuration version. Start with code-server; add others only when there is a real use case (terminal, web preview, remote desktop, JupyterLab, a game interface). A desktop-only program such as Ghidra would use a remote desktop rather than being assumed to have a browser endpoint.

### 4.2 Initial implementation

1. Optional enablement per supported Linux VM via template/profile or workspace settings; existing projects are not modified without approval.
2. Install verified, pinned code-server releases for the correct OS/architecture. Support approved offline installation or clearly explain why installation needs network access; never temporarily bypass a no-network policy.
3. Run as an unprivileged guest user with access to the approved workspace, not the host. Persist IDE settings/extensions in the VM disk or workspace-owned data. Start only when requested.
4. Expose an IDE launch action in the workspace UI, initially opening a separate browser tab. Provide clear install/start/stop/error status and reconnect behavior. Embedded tabs and desktop VS Code access are optional later steps.
5. Add an authenticated application proxy through KodoKuru, including WebSocket/HTTP upgrade handling. Do not expose the guest service publicly or require a separate user login if the proxy can securely enforce identity and access.
6. Detect external/manual file modifications and protect against conflicting edits. Show changed files and review diffs; do not silently overwrite changes or treat an agent checkpoint as authorization to discard user work.

### 4.3 Security requirements

An IDE is a powerful code-execution interface (terminal, extensions, tasks, built-in port proxy); treat it as guest access, not just a text editor.

- Enforce application and environment authorization on every request and connection; no cross-workspace access, no arbitrary host destinations, no unrestricted port forwarding.
- Prefer distinct application origins with host-only cookies and scoped short-lived access. Validate origin/host, CSRF and WebSocket authentication; avoid giving guest-served JavaScript access to the KodoKuru control plane. Revoke access on logout, lock, workspace permission change or stop. Review embedding separately.
- Scope proxy destinations to approved environment/service pairs; prevent SSRF, path traversal, DNS rebinding and direct service bypass. Do not trust guest-controlled redirects. Use verified readiness and fail closed.
- Do not give the guest access to the control-plane credential vault, infrastructure credentials or unrelated projects. Maintain network isolation and reviewer read-only restrictions; an agent must not use the IDE to escape tool policies.
- Restrict code-server's own port proxy, extension installation, and telemetry appropriately. Do not introduce host mounts or privilege escalation to make an IDE feature work.
- Clearly distinguish user-initiated interactive access from agent-authorized mutation. Plan-first mode must still prevent unauthorized agent changes even when the human has an IDE open.
- Preserve existing PQC requirements (see section 8); verify all relevant transport legs rather than assuming that frontend TLS protects guest traffic.

Acceptance tests: authenticated launch/reconnect, unauthorized and cross-project denial, direct service inaccessible from outside intended boundary, WebSocket operation, network-isolated guest remains isolated, IDE and agent see identical files, concurrent edits do not silently lose data, rollback detects and protects manual changes, app restarts after migration.

### 4.4 Later IDE integration (not a prerequisite)

Consider a small KodoKuru VS Code extension to send selected code, file references, diagnostics or review requests to the existing principal agent. It should preserve project history and permissions rather than launching an unrelated second agent. Do not install another AI coding harness by default. Validate least-privilege API tokens and avoid leaking full files or secrets unintentionally.

## 5. Workload-aware inference orchestration

The current runtime has a global engine catalog and per-engine concurrency semaphores (`kk-agent/src/runtime.rs`). This already provides a useful baseline, but limiting simultaneous requests is not equivalent to latency-aware scheduling.

Introduce a central scheduler incrementally, serving all inference calls that consume shared capacity (principal agents, helpers, reviewers, evals and supported media engines).

- Configure physical resource pools separately from logical model/engine entries. Different model IDs or endpoints on the same backend must not accidentally bypass capacity constraints.
- Define project workload classes (interactive, normal, background, batch), per-project limits and optional reserved capacity. Prioritize interactive requests, preserve fairness and avoid starvation through aging or weighted allocation.
- Expose queued, running, waiting-for-engine, cancelled and completed states, with queue delay, prefill/first-token time, generation time and token usage where available.
- Support cancellation and backend-specific batching or preemption only where verified. Do not release a slot early when the backend continues computing; distinguish local stream cancellation from confirmed backend termination.
- Do not silently modify user-selected model parameters, truncate context, switch models or reduce reasoning to optimize throughput. Budgeting and routing changes must be explicit and inspectable.
- Maintain responsiveness of the web UI and control plane when inference, provisioning, builds or evals are busy. Avoid blocking shared locks and unbounded queues.

Example: a Game Master needs low-latency conversation while a reverse-engineering job runs in the background. The scheduler admits the Game Master's next request before queued background work, while ensuring that the background job eventually makes progress. A large in-flight prefill on a single-slot model server cannot necessarily be interrupted. Where backend preemption is absent, use bounded background requests, separate engines or reserved capacity as appropriate; clearly communicate the remaining latency.

Acceptance tests: deterministic scheduler tests for priority, fairness, cancellation, shared-backend capacity and engine outage; mixed-workload benchmarks with baseline comparison, p50/p95 interactive latency, queue delay, throughput and background progress. Agree on quantitative targets using actual hardware measurements before claiming improvement.

## 6. Reusable project profiles, modalities and state

Extend the existing templates (general, software-dev, reverse-engineering, game-master) rather than replacing them with a new parallel schema. Profiles describe skills, prompts, verification, environment requirements, apps, authorized engines/modalities, resource priorities and lifecycle policy. Allow versioned user-defined profiles and explicit updates without silently changing existing projects.

The engine catalog already defines chat, TTS, image, STT and embeddings; verify which are implemented end-to-end and distinguish configuration support from actual runtime capabilities. Add vision/audio input and output via reusable, permissioned capabilities where needed, not hardcoded Game Master branches. Use separate engines as appropriate and avoid automatically sending data to external providers.

Keep state durable, structured and independent of the context window. Evolve the existing ledger and state tools to support engineering requirements, test history, RE evidence and hypotheses, game world state, inventory and continuity. Maintain provenance, versioning, project isolation and safe rollback. Treat content imported from tools or files as untrusted data rather than authority.

Extend existing resumable agent execution toward bounded scheduled/event-triggered work only after the core lifecycle is reliable. Use durable task IDs, explicit approval/termination conditions, budgets, idempotence and visible states. Do not create uncontrolled inference loops.

## 7. Global visibility and collaboration

Provide a global project/resource dashboard: current activities, inference queues and utilization (when measurable), VM/app readiness, pending approvals, failures and progress. Allow the user to change authorized priorities and pause/resume or stop jobs without freezing the UI. Keep project content isolated; global operational summaries should not leak another project's sensitive content.

Preserve one principal agent and its project history. Helpers should be used when parallelism, independent verification or context isolation genuinely improves results. Continue to enforce plan approval, read-only reviewer restrictions, reliable checkpointing and honest verification status.

## 8. Security, PQC and diagnostics

Retain the existing vetted hybrid TLS and dual-signature release approach wherever applicable, and preserve vault and isolation guarantees. Review any newly introduced channels (browser to control plane, control plane to guest, inference server, package delivery, optional remote IDE). Use standardized PQC/hybrid cryptography where feasible; record unsupported portions, affected data, harvest-now-decrypt-later risk, authentication limitations and mitigations. Do not claim end-to-end PQC unless negotiated protection on all relevant network legs has been verified. No custom cryptography.

The existing documentation notes that workspace data is not encrypted by KodoKuru; preserve this distinction and document encrypted storage and portable export protections.

Log comprehensively, including provisioning progress, lifecycle transitions, failures, scheduler timings, application proxy status and readiness checks. Sanitize credentials, tokens, URLs, command output and sensitive metadata. Exported diagnostics must never contain actual workspace files, source code, prompts, conversation content, secrets, VM disks or raw file contents. Keep any opt-in local inference inspection separate from diagnostic exports.

## 9. Proposed delivery order

1. **Baseline and portability:** audit existing code, tests and workspace migration behavior; define durable data boundaries; strengthen Lima readiness/lifecycle and regression tests. Avoid broad refactors.
2. **Workspace applications:** minimal app registry and secure proxy design; optional code-server installation/launch; shared-file editing and conflict/rollback handling. Prove portability and isolation before adding more apps.
3. **Resource orchestration:** introduce shared engine pools, priority/fair scheduling, queue visibility and safe cancellation. Test interactive/background coexistence.
4. **Profiles and modalities:** extend current templates, verified engine capabilities, structured project state and UI choices.
5. **Autonomous work and evaluation:** bounded scheduling, improved global dashboard, mixed-workload evals, comparison against existing harnesses, skill promotion/regression safeguards.
6. **Optional integrations only when justified:** VS Code extension, other apps, remote provider adapters. No mandatory Terraform/OpenTofu/Coder/Proxmox dependency.

Keep changes small and independently testable. Record architectural decisions and reasons for rejected alternatives. Preserve existing tests and add new tests for every fixed regression. Benchmark KodoKuru against established harnesses using the same model, inference parameters, starting state, tasks and hardware; measure correctness, regression rate, tokens, latency and total task time. Do not equate feature count with intelligence.

## 10. Handoff to the implementing agent

First review the actual implementation, including:

- [Current design](DESIGN.md)
- [Configuration and engine catalog](../crates/kk-core/src/config.rs)
- [Runtime and current inference slots](../crates/kk-agent/src/runtime.rs)
- [Environment trait](../crates/kk-env/src/lib.rs) and [Lima backend](../crates/kk-env/src/lima.rs)
- [Workspace persistence](../crates/kk-store/src/workspace.rs), [checkpoints](../crates/kk-store/src/checkpoints.rs) and [agent workspace](../crates/kk-agent/src/workspace.rs)
- [Existing templates](../assets/templates), [skills](../assets/skills) and [evals](../assets/evals)
- [Server API](../crates/kk-server/src/api.rs), [authentication](../crates/kk-server/src/auth.rs), [TLS](../crates/kk-server/src/tls.rs) and [web UI](../web/src)

External references for feasibility research: [Coder](https://coder.com/docs), [code-server](https://github.com/coder/code-server), [Lima](https://lima-vm.io/). Verify current APIs, versions, distribution terms and integration constraints before selecting dependencies. These links are starting points, not evidence that a particular integration already works.

Return a review and concrete phased plan before writing implementation code. Identify what already exists, actual gaps, affected modules, data migration, risks, dependencies, acceptance criteria and estimates of complexity. Challenge unnecessary abstractions and recommend simpler alternatives. Distinguish documented intent from behavior proved by tests. Raise outstanding security and portability issues rather than working around them.

**Do not begin implementation until the user explicitly approves the plan.**

The project is the durable entity. Agents, models, interfaces and execution environments are resources that serve it.
