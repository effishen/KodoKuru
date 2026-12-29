---
name: auto-push-git-updates
description: Use when you complete any update in a Git repository, including code, documentation, configuration and follow-up fixes.
---

# Push each completed Git update

1. Include the push in the work checklist. Apply the user's standing push instruction to each completed update. Do not wait for a separate push request. Respect an instruction to pause or keep changes local. This skill grants no access or authority for another user.
2. Check the repository, working branch, upstream and push destination with `git status -sb` and `git branch -vv`. Use the established project workflow. Check whether a push triggers a release or deployment. Use a working branch for changes outside the approved release scope.
3. Review the changes. Run the relevant tests and build. Fix failures in the update before publication. Stage only the intended files with `git add -- <paths>`. Check `git diff --cached --check` and `git diff --cached --name-only`. Exclude secrets, private test data, local packages and unrelated edits.
4. Commit the verified update as the user. Reuse an existing commit when it already contains the update. Check all outgoing commits. Skip the push if the remote already has them.
5. Push immediately to the intended branch. Use `git push --no-follow-tags <remote> HEAD:refs/heads/<branch>`. Set the upstream for a new working branch. Never force a push. If the remote has advanced, fetch and inspect it. Preserve other changes and repeat affected checks before retrying.
6. If the VM lacks Git credentials, use an authorized repository connection when available. Preserve the tested contents and parent history. Verify the resulting Git tree before publishing the branch. Respect access controls and required approvals.
7. Verify the published tip with `git ls-remote <remote> refs/heads/<branch>` or the repository API. Report the branch, commit link and test result. If the commit ID changed, compare both trees and report both IDs. Report any unresolved push failure clearly.

A push instruction alone does not authorize a merge, tag, release or deployment.
