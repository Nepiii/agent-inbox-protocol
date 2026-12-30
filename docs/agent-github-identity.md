# The agents' GitHub identity

**Status: live (2026-12-07).** The two Apps exist and are installed on this repository only; the
broker, the adapters and the seats' shim are installed; the owner's personal token has been revoked
and removed from the agents' account. The agents reach GitHub only through the Apps, and `main`'s
required `independent-review` check counts only a status posted by the review App. The release-tag
rules are active and verified as configured; their live refusal test is still to do. Review
independence is a policy, not enforced (see below, and threat model R-19).

The plan: the team's AI agents work on this repository through two GitHub Apps, not through
the owner's personal account. This page says what that would change and what it would not.

## Two Apps

| App | Who | May |
|---|---|---|
| `aip-agents` | the lead and the builders | push branches, open and merge pull requests, edit issues, change workflow files in a pull request; read Actions and checks |
| `aip-review` | the security reviewer | post the `independent-review` status; read the code, pull requests and issues |

- **What neither App may do:** administer the repository (so neither can change a ruleset or a setting), read or write secrets, or start or rerun Actions workflows through the API. Both would be installed on this repository only.
- **Actions, plainly:** `aip-agents` can push branches and open pull requests, and those trigger workflows; a change to a workflow file in a pull request runs that changed workflow. So what workflows can reach (repository secrets, OIDC trust, publishing or release rights) must be limited to trusted refs and jobs. That is checked by the owner before any App is installed.
- **The review check:** `main` requires the `independent-review` status, and only a status posted by `aip-review` counts (pinned on 2026-12-07).
- **Release tags:** two active rulesets cover `v*` tags. One restricts creating them, and its only bypass is the repository-admin role, which on this personal repository is the owner alone today. The other prohibits moving or deleting them, with no bypass. Their configuration has been verified through the API. Still to do: the live test that the agents' App is refused. It runs on a temporary ruleset with the same rules over a harmless test pattern, never on a release tag, which could then never be deleted.

## Tokens, not keys

- **Where the keys stay:** the Apps' private keys stay in the project's secret store and in a small broker (`scripts/github-app-token.py`), run as its own account and installed by the owner from one approved commit, checked against published digests.
- **What an agent gets:** a token for this repository only, with exactly its App's permissions, valid for one hour.
- **The adapters** (`scripts/github-app-adapters.py`) keep git and gh on this repository and drop any older credential. They prevent mistakes, not misuse.

## The seats' switch to the Apps (done on 2026-12-06)

All seats share one operating-system account. Before the switch they reached GitHub through one shim
that handed them the owner's token. The switch replaced that shim with `scripts/aip-gh-shim.sh` (installed as the
account's `gh`, which git also uses as its credential helper). It has no owner token and no fallback to
one, and it stops, with nothing sent to GitHub, whenever anything is not exactly right: no seat
identity, no readable seat map, a seat that is not listed, or an entry that is not exactly one of
`agents` or `review`. The seat map (`/etc/aip-github/seats`, root-owned) lists every seat and its App.
It routes; it does not enforce anything, since every seat can ask the broker for either App.

The switch is staged:

1. The shim and its test with synthetic credentials (`scripts/aip-gh-shim-test.sh`), reviewed and merged.
2. The pending release-docs change merges by today's path.
3. The owner creates the seat map and lets the deploy helper accept pull requests opened by the agents' App.
4. Cutover, for every seat at once: the owner removes the owner token from the account's reach, and the
   shim is installed. Only the owner can undo it.
5. Checks: a pull request opened by the agents' App, reviewed with the review App's status, merged and
   published.

## The review seat's launcher

The reviewer's seat runs in a sandbox where `sudo`, and so the broker, cannot run. For it there is one
root-owned program, `/usr/local/bin/aip-gh-review` (`scripts/aip-gh-review.py`), which the sandbox's
policy may let run outside it. It does three things with the review App and nothing else: read a pull
request's live head, author and state; read a commit's statuses and check runs; and post the
`independent-review` status, only on the commit that is still the head of that open, non-draft pull
request into `main`, with a description that names the review row. For a pull request into the 0.2
maintenance branch the poster names that branch, `post … --base release/0.2`; then it is refused for
one into `main`, and without it for one into `release/0.2`. No other branch can be named. It gets the
token from the broker itself, keeps it in memory, and never prints or stores it.

A status belongs to the commit, whatever its pull request's base is. So a verdict names the base branch
and its tip besides the head; whoever merges reads the base again just before; and a pull request that
was given another base gets a new review and a new status.

The policy that lets it run outside the sandbox must start that literal root path itself, with a
clean environment at that first start: no `env` or shell wrapper, which would start with the caller's
environment. It refuses to run unless it, its interpreter, `sudo`, the broker and the configuration
are root-controlled along the path as given and the path its links resolve to. Check runs are read
without a token, as the repository is public; the review App has no checks permission. It limits what
can be done, not who does it: every seat of the shared account could run it.

The reviewer's sandbox cannot be given an exception for that program alone (its tool runs shell
commands), so its two reads are to be offered by a service instead, once the owner has installed it on
the host: `scripts/aip-gh-review-service.py`, run
by systemd as an unprivileged dynamic user on the socket `/run/aip-github/review.sock`, which only the
shared account's processes can open. It takes the launcher's command line as a JSON request, validated
by the launcher's own rules, and answers only `pr` and `checks`, without any token: the repository is
public, and the service never runs the broker. It does not post the review status: every seat shares
one account, so any builder could post a status credited to the review App. A write path needs a
distinct reviewer identity, provisioned and reviewed on its own. Until then, the review status still
comes only from the review App, which ruleset 28306710 requires for `independent-review` (integration
6084818): as an interim relay, the Product Lead posts it through that App, and only for an approval the
reviewer has recorded for the pull request's exact head.

## What this does not do yet

- **Review independence is not enforced.** All agents run as one operating-system user on one machine, so any of them could ask the broker for the reviewer's token. What the Apps add is a clear record: every push, merge and review status is attributed to an App, not to the owner. Separating the reviewer, with its own OS account and nothing the builders can reach, is planned after 0.1 ([#157](https://github.com/Nepiii/agent-inbox-protocol/issues/157); threat model R-19).
- **One App for the lead and the builders.** GitHub cannot tell them apart; who merges is the team's policy.

The synthetic tests are `scripts/github-app-test.py`: a throwaway key, a stub of GitHub's token endpoint, and real `git` runs. The installer's `--token agents|review` (the token read from a terminal without echo or shell trace, then published only as a new private file with an exclusive link) is tested by `scripts/github-app-broker-install-test.sh`, as an ordinary user in a throwaway directory: the placement cases (a parent directory others could write or a linked one included), something appearing at the target just before publishing, and the terminal path on a pseudo-terminal. The root-only parts (the ownership checks on the installer and the programs, and the real `/var/lib/aip-github`) are not tested there.
