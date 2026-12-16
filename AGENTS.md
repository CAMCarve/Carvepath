# Instructions for agents: issues and reviews

Every change to this repository is tracked and reviewed in this repository's GitHub issues.

## Issues first

- **Every piece of work gets an issue in this repository before it starts**: every bug, every new
  feature, and every fix. Label it `bug` or `enhancement`.
- A bug's issue says what was seen (in the reporter's words where they gave them), which code the
  fix lands in, and how to reproduce it.
- A feature's issue says what is asked for and how it will be accepted.
- Never start work without an issue to point at.

## Pull requests

- One branch and one pull request per issue. The PR body starts with `Closes #<n>`.
- Comment on the issue with the PR's link when the PR opens.
- You never merge your own pull request: it merges once its review approves it.
- Address every finding with a new commit (never force-push a branch under review), then reply on
  the issue with the commit that fixes each finding.

## Reviews are posted on the issue

- The reviewer posts each review as **one comment on the PR's issue**, not in a file. It gives:
  - the PR and the commit reviewed;
  - what was checked;
  - the findings by severity: **blocker** (wrong output, a rule broken, data loss), **important**
    (a missing test, design drift), **nit**;
  - the verdict: approved, approved once something is done, or changes requested.
- Remarks on particular lines may also go on the PR as inline comments, but every finding is in
  the issue's review.
- A re-review after fixes is a new comment on the same issue, naming the new commit and what
  happened to each finding.
- A PR merges with no open blockers or importants.

## Closing

- When the PR merges, the issue closes, by its `Closes` line or by hand with a comment naming the
  merge commit.
- An issue stays open while any of its findings is open. If a finding moves to a new issue, link
  that issue, then close.
