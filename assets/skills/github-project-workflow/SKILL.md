---
name: github-project-workflow
description: Use when preparing application changes or releases on GitHub, including private QA, version tags, release notes, documentation and deployment checks.
---

1. Identify the application files and the private quality assurance (QA) files. Check how the project handles releases and deployments.
2. Keep private QA scripts, data and results separate from the application code. Check the staged paths with `git diff --cached --name-only`. Check the release package too. Exclude private QA material from application commits, packages and public documents.
3. Update the documentation for changes to installation, use or deployment. For a release, write notes for that version. Describe the changes and any actions that users must take.
4. For an authorised release, check the intended commit and the project's tag format. Check whether a tag starts a deployment. Keep tagging, publication and deployment within the authorised scope.
5. For an authorised release, create the version tag on the intended commit if the tag is missing. Verify the commit with `git rev-parse "refs/tags/${tag}^{commit}"`, where `tag` holds the version tag. Stop and report any mismatch.
6. After deployment, compare the running version with the release. Test an affected function on the target. Report the version, tag, deployment result and any checks that you could not complete.
