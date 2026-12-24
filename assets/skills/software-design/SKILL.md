---
name: software-design
description: Use before building anything non-trivial — a new program, feature or system: clarify requirements, choose an architecture, and write it down in docs/DESIGN.md before coding.
---

# Software design

1. **Pin down the requirements.** Restate the goal, users, inputs/outputs and constraints (performance, platform, dependencies). Separate what was asked for from what you assume. Ask only about decisions that genuinely belong to the user; choose sensible defaults for the rest and say so.
2. **Survey what exists.** Read the current code, configs and docs before proposing anything. Reuse existing conventions, libraries and structure.
3. **Choose the simplest design that meets the requirements.** Name the components, their responsibilities and the interfaces between them; the data model; error handling; how it will be tested. Note one or two rejected alternatives and why.
4. **Write `docs/DESIGN.md`** with: goal, requirements, design (components, data, interfaces), risks/open questions, the **environments** it needs to build and run, and a build plan of small steps that can each be verified.
5. **Check the scope.** Stop after the document for a design-only request. For an approved build that needs a new VM, use the environments skill if available. Wait for approval before you start the build.
6. For a build request, turn the build plan into your checklist.

Keep designs proportional: a 50-line script needs a paragraph, not a document.
