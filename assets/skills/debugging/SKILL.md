---
name: debugging
description: Use when something fails, crashes, gives wrong results or behaves unexpectedly: reproduce it, find the root cause, fix it, and prove the fix.
---

# Debugging

1. **Reproduce first.** If commands are available, run a test that shows the failure. For a file-only task, trace the example through the code and identify the first wrong result.
2. **Read the evidence.** Read the whole error message and stack trace; open the code at the failing lines. Check recent changes (`git log -p`, `git diff`) when the failure is new.
3. **Form hypotheses and test them one at a time.** Prefer cheap, decisive checks: add a print, run a smaller input, bisect. Write down what each check ruled out.
4. **Fix the root cause**, not the symptom. Don't silence errors, widen catches, or special-case the failing input.
5. **Verify the fix.** Run the reproduction and the broader test suite when available. Add a regression test if the task permits it. For a file-only task, read back the change and trace the example again. State only what you verified.
6. **Report** the cause, the fix, and the evidence.
