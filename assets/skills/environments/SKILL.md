---
name: environments
description: Use when the work needs commands run (build, test, analyse, install), when choosing or proposing VMs for a workspace, or when creating, changing, rebuilding, starting or stopping one.
tools: [env]
---

# Environments

Work that runs commands happens inside VMs that belong to the workspace. Each is an isolated Ubuntu LTS machine; the workspace files are shared at `/workspace` (read-write) and the user's inputs at `/inputs` (read-only). Nothing is copied: edits on either side show up on the other at once.

## Proposing VMs (usually while designing)
1. Decide what the work needs: languages, tools, services, how much CPU/RAM/disk, whether untrusted code runs.
2. Prefer **one** VM. Propose a second only for a real reason: untrusted samples kept apart from your tooling, a service that must look like a separate machine, very different OS needs.
3. Call `propose_environments` with, per VM: a short `name`, a `purpose` the user can judge, size, and a `provision` script that installs everything the work needs (so the VM can be rebuilt anywhere). Add `local_dirs` for dependency/build folders (`node_modules`, `target`, `.venv`, `build`) — the shared folder is slow for many small files.
4. The user approves, edits or rejects. If they edit, the tool result shows what was actually created; work with that. If they reject, read their note and propose again or ask.
5. Approved VMs are created and started (minutes the first time). From then on `run_command` runs only inside them.

## Day to day
- `env_list` shows status; `run_command` starts a stopped VM automatically.
- If you install something by hand to try it, add it to the recipe (`env_define`) afterwards; a recipe change applies when the VM is rebuilt — tell the user.
- Put results in `/workspace`. Anything else in the VM is lost on rebuild, and `local_dirs` content stays in the VM (copy build outputs you need into the workspace).
- Never write to `/inputs`; it is the user's original material.
