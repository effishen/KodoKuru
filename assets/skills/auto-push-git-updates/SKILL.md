---
name: auto-push-git-updates
description: Use when you complete a Git update to commit the verified changes and push directly to main, including follow-up fixes.
---

# Push completed Git updates directly to main

1. Include the push and verification in the checklist. Identify the user, repository and remote. Check `git status -sb` and `git branch -vv`. Check which workflows a push to `main` starts.
2. Check the user's instructions and `ledger_search` for the direct push decision for this user and repository. Use existing approval. If there is no decision, ask once whether to push every verified update directly to `main`. Save the answer with `ledger_record`, including the repository and scope. Never store credentials. Do not ask again. Respect a refusal, revocation, pause or explicit exception. A one-time instruction covers only that update.
3. With standing approval, push every completed update to `main` automatically, even from a working branch. Fetch the latest `main`. Review all outgoing commits and changes. Preserve unrelated work. Exclude secrets, private test data, local packages and unrelated commits. Run the relevant tests and build. Fix failures before publishing.
4. Stage only intended files with `git add -- <paths>`. Check `git diff --cached --check` and `git diff --cached --name-only`. Commit as the user. Reuse an existing verified commit when possible.
5. Push directly with `git push --no-follow-tags <remote> HEAD:refs/heads/main`. Use a fast-forward only. Never force a push. If `main` advances, fetch it, preserve its changes and repeat affected tests before retrying. Skip updates already on `main`.
6. If Git credentials are unavailable, use an authorized connection that supports direct pushes. Verify the tested tree, parent history and expected remote tip before updating `main`. Respect branch protections and required checks. Report any blocker. A working branch or pull request alone does not complete the push.
7. Verify the commit on `main` with `git ls-remote <remote> refs/heads/main` or the repository API. Report the commit link and tests. If commit IDs differ, compare the trees and report both IDs.

This skill grants no access. Keep each decision private to its user and repository. Obtain separate authorization for manual tags, releases and deployments.
