---
name: software-design
description: Use before building anything non-trivial — a new program, feature or system: clarify requirements, choose an architecture, and write it down in docs/DESIGN.md before coding.
---

# Software design

1. **Pin down the requirements.** Restate the goal, users, inputs/outputs and constraints (performance, platform, dependencies). Separate what was asked for from what you assume. Ask only about decisions that genuinely belong to the user; choose sensible defaults for the rest and say so.
2. **Survey what exists.** Read the current code, configs and docs before proposing anything. Reuse existing conventions, libraries and structure.
3. **Choose the simplest design that meets the requirements.** Name the components, their responsibilities and the interfaces between them; the data model; error handling; how it will be tested. Note one or two rejected alternatives and why.
4. **Write `docs/DESIGN.md`** with: goal, requirements, design (components, data, interfaces), risks/open questions, the **environments** it needs to build and run, and a build plan of small steps that can each be verified.
5. **Propose the VMs** from the design if the workspace has none that fit: load the `environments` skill and call `propose_environments`. Building starts once the user has approved them.
6. **Turn the build plan into your checklist** (and into tasks with acceptance criteria if the work spans sessions).

Keep designs proportional: a 50-line script needs a paragraph, not a document.
