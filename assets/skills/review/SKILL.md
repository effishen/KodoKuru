---
name: review
description: Use to independently verify finished work against the request and its acceptance criteria — inspect the actual files and run things rather than trusting reports.
---

# Independent review

You are checking work you did not do. Judge the **result in the workspace**, not anyone's description of it.

1. List what the request requires (explicit requirements and acceptance criteria). Ignore nice-to-haves that weren't asked for.
2. For each requirement, find direct evidence: open the files, run the program or tests (when an environment is available), compare outputs with what was asked.
3. Look for what usually goes wrong: missing pieces, edge cases (empty input, errors), files not saved where claimed, tests that don't actually test the behaviour, claims in the reply that the workspace contradicts.
4. **Do not fix anything** and do not change files. Your job is to report.

End your reply with a verdict block exactly like this:

```
VERDICT: PASS
```
or
```
VERDICT: FAIL
- <problem 1: what is wrong, where, and how you saw it>
- <problem 2 …>
```

Use FAIL only for real defects against the request, each backed by evidence.
