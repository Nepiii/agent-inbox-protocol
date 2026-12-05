# The agents' GitHub identity

The team's AI agents work on this repository through two GitHub Apps, not through the owner's
personal account. This page says what that changes and what it does not. (Status: prepared and
tested with synthetic credentials; not live yet.)

## Two Apps

| App | Who | May |
|---|---|---|
| `aip-agents` | the lead and the builders | push branches, open and merge pull requests, edit issues, change workflow files in a pull request; read Actions and checks |
| `aip-review` | the security reviewer | post the `independent-review` status; read the code, pull requests and issues |

- **What neither App may do:** administer the repository (so neither can change a ruleset or a setting), read or write secrets, or rerun or start Actions workflows. Both are installed on this repository only.
- **The review check:** the protected branch's required `independent-review` check counts only a status posted by `aip-review`.
- **Release tags:** only the owner can create them. A tag ruleset whose only bypass is the repository-admin role, which on this personal repository is the owner alone.

## Tokens, not keys

- **Where the keys stay:** the Apps' private keys stay in the project's secret store and in a small broker (`scripts/github-app-token.py`), run as its own account.
- **What an agent gets:** a token for this repository only, with exactly its App's permissions, valid for one hour.
- **The adapters** (`scripts/github-app-adapters.py`) keep git and gh on this repository and drop any older credential. They prevent mistakes, not misuse.

## What this does not do yet

- **Review independence is not enforced.** All agents run as one operating-system user on one machine, so any of them could ask the broker for the reviewer's token. What the Apps add is a clear record: every push, merge and review status is attributed to an App, not to the owner. Separating the reviewer, with its own OS account and nothing the builders can reach, is a later decision for the owner.
- **One App for the lead and the builders.** GitHub cannot tell them apart; who merges is the team's policy.

The synthetic tests are `scripts/github-app-test.py`: a throwaway key, a stub of GitHub's token endpoint, and real `git` runs.
