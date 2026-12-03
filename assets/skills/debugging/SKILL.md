---
name: debugging
description: Use when something fails, crashes, gives wrong results or behaves unexpectedly: reproduce it, find the root cause, fix it, and prove the fix.
---

# Debugging

1. **Reproduce first.** Get a command or test that shows the failure. Record the exact error and output. If you can't reproduce it, say so and gather more information instead of guessing.
2. **Read the evidence.** Read the whole error message and stack trace; open the code at the failing lines. Check recent changes (`git log -p`, `git diff`) when the failure is new.
3. **Form hypotheses and test them one at a time.** Prefer cheap, decisive checks: add a print, run a smaller input, bisect. Write down what each check ruled out.
4. **Fix the root cause**, not the symptom. Don't silence errors, widen catches, or special-case the failing input.
5. **Prove it.** The reproduction now passes; add it as a regression test; run the broader test suite to make sure nothing else broke.
6. **Report** the cause, the fix, and the evidence.
