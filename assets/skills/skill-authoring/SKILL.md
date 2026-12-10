---
name: skill-authoring
description: Use when you notice you keep repeating the same procedure or the user asks for a reusable way of doing something: capture it as a new skill.
tools: [skills]
---

# Writing skills

A skill is reusable know-how loaded only when relevant. Good skills are **few, distinct and short**.

- **Name:** lowercase with dashes, naming the activity (`release-checklist`, `pcap-analysis`).
- **Description (most important):** one sentence that starts with "Use when…" and names the situations that should trigger it. It is all the agent sees until the skill is loaded, so make it specific enough not to overlap other skills.
- **Body:** the procedure, as numbered steps or tight bullets: what to do, what to check, what to report. Include concrete commands, file locations and pitfalls learned the hard way. Aim for under ~400 words.
- **Don't duplicate** an existing skill — improve it instead (same name replaces it).
- Save with `save_skill`. The user may need to approve it, and can promote it to their library for all workspaces.
