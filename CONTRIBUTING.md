# Contributing

This repository is public. Everything you submit (code, docs, issues, pull
requests, logs, screenshots) is public from the moment you push it.

- Use **synthetic data** only. No real messages, names, addresses, customer or
  project records, or secret values.
- Never commit secrets or `.env` files. Suspected vulnerabilities go through
  the private route in [SECURITY.md](SECURITY.md), not public issues.
- Work on a branch and open a pull request. Nothing is pushed to `main`.
- The `ci` check must pass, and the `independent-review` status is set by the
  reviewer on the exact head commit, never by the author.
- Claims about privacy, security or compatibility need evidence: the test or
  review on the exact revision.
- Before writing code against a new dependency, run `scripts/dependency-audit.sh`
  on a candidate lockfile and send any refused licence, advisory or unsupported
  manifest to the Product Lead first. Building on a dependency the gate refuses
  blocks the work until a policy decision is made.
- Run `scripts/ci-check.sh` and `scripts/secret-scan.sh` locally before pushing.
  The local secret scan covers what can be pushed: staged content, tracked files
  as they are in the working tree, untracked files that git does not ignore, and
  the full history. It does not read git-ignored directories; CI additionally
  scans its whole working directory.

## Pull requests from outside the team

Outside contributions are welcome, and they reach `main` in one way: the team ports them.

- A pull request opened by someone outside the team, or from a fork, is reviewed like any
  other, but it is not merged. If it is accepted, a team member opens a new pull request
  with the change, credits you with a `Co-authored-by:` trailer, and closes yours with a
  link to the port.
- Two mechanisms back this up:
  - The repository's ruleset for `main` allows squash merges only, with no bypass.
  - The website deploy helper refuses to publish while any commit since the live site
    came in some other way: a pull request not opened by the team, a fork, a merge
    commit, or a direct push.

  Merging an outside pull request into `main` would block every later website release
  until the owner rebaselines it ([website-deploy-helper.md](docs/website-deploy-helper.md)).

By contributing you agree your work is licensed under the Apache License 2.0
(see [LICENSE](LICENSE)).
