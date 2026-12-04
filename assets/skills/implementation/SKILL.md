---
name: implementation
description: Use when writing or changing code: work in small verified steps, follow the codebase's conventions, and add tests.
---

# Implementation

- **Read before you write.** Open the files you will change and the code that calls them. Match naming, structure, error handling and formatting already in use.
- **Small steps.** Make one coherent change, then verify it (build, run, test) before the next. Never stack several unverified changes.
- **Edit precisely.** Prefer `edit_file` with enough surrounding context to be unique; rewrite whole files only when most of the file changes.
- **Tests.** Add or update tests for new behaviour and for every bug you fix. Run the relevant tests after each change and the full suite at the end.
- **Dependencies.** Don't add a dependency for something a few lines of code can do. If you add one, say why.
- **Leave it clean.** No debug prints, commented-out code or stray files. Update docs/README when behaviour or usage changes.
- **Report** the files changed, the commands you ran to verify, and their results.
