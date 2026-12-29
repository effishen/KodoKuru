---
name: github-project-workflow
description: Use when preparing application changes or releases on GitHub, including direct pushes to main, private QA, version tags and deployment checks.
---

# Publish verified GitHub changes

1. Identify the application files and the private quality assurance (QA) files. Check which workflows run on a push to `main` or a version tag.
2. Keep private QA scripts, data and results separate from application code. Check `git diff --cached --name-only`. Check the release package too. Exclude private material from commits, packages and public documents.
3. Update documentation for changes to installation, use or deployment. For a release, write notes for that version. Describe the changes and any actions users must take.
4. Use `auto-push-git-updates` to push verified changes directly to `main`. Check the same user and repository decision with `ledger_search`. If the user has not decided, ask once and save the answer with `ledger_record`. Do not ask again. Respect refusals and later instructions. With standing approval, push each update automatically and verify the commit on `main`. Never force a push or bypass branch protection.
5. For a separately authorized release, check the intended commit and the project's tag format. Create the approved version tag on that commit. Verify it with `git rev-parse "refs/tags/${tag}^{commit}"`, where `tag` holds the version tag. Stop and report any mismatch.
6. After an authorized deployment, compare the running version with the release. Test an affected function on the target. Report the version, tag, deployment result and any checks you could not complete.
