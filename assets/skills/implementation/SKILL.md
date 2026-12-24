---
name: implementation
description: Use when writing or changing code. Make small changes and verify each one.
---

# Implementation

- **Read before you write.** Open the files you will change and the code that calls them. Match naming, structure, error handling and formatting already in use.
- **Small steps.** Make one change at a time. If commands are available, build and test the change. In a file-only task, read the saved result and compare it with the requirements.
- **Edit precisely.** Prefer `edit_file` with enough surrounding context to be unique; rewrite whole files only when most of the file changes.
- **Tests.** Add tests for new behavior and bug fixes when the task permits it. Keep protected tests intact. Run the relevant tests when execution is available.
- **Dependencies.** Don't add a dependency for something a few lines of code can do. If you add one, say why.
- **Leave it clean.** No debug prints, commented-out code or stray files. Update docs/README when behaviour or usage changes.
- **Report** what changed and how you checked it. Follow the requested reply format.
