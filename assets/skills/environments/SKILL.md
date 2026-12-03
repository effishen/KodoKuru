---
name: environments
description: Use when you need to create, change, rebuild, start or stop a VM environment, or install software for commands to run in.
tools: [env]
---

# Environments

- A workspace's environments are listed in your instructions; `env_list` shows their status. `run_command` starts a stopped VM automatically.
- **Recipes make VMs reproducible.** Define environments with `env_define` (kind `lima` for an isolated Linux VM). Put every package and setup step the work needs into `provision` — a bash script run as root on first boot — instead of only installing by hand. If you install something by hand to try it, add it to the recipe afterwards.
- Size VMs for the job (CPUs, memory, disk); the defaults are fine for most work.
- Inside VMs the workspace files are at `/workspace`; anything outside it is lost when the VM is rebuilt.
- After changing a recipe, the VM must be rebuilt for it to take effect; tell the user.
- `host` environments run directly on the KodoKuru machine with no isolation and always need approval; prefer VMs.
