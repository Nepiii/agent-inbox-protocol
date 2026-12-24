# Security policy

## Reporting a vulnerability

Please report vulnerabilities **privately** using GitHub's private vulnerability
reporting: open the repository's **Security** tab and choose **Report a
vulnerability**.

Do not open a public issue, pull request or discussion for a suspected
vulnerability, and do not include exploit detail anywhere public. We will
acknowledge the report, work on a fix, and agree disclosure timing with you
before anything is published.

## Supported versions

| Version | Security fixes |
|---|---|
| The latest 0.1.x release | Yes, in a new 0.1.x release |
| Older 0.1.x releases | No: install the latest one |
| `main` | Yes; reports against it are welcome |

The latest release is [v0.1.2](https://github.com/Nepiii/agent-inbox-protocol/releases/tag/v0.1.2).
If you have v0.1.0 or v0.1.1, upgrade: see the
[upgrade notice](https://github.com/Nepiii/agent-inbox-protocol/issues/279).

Version 0.1 is a draft for a local pilot, not for real data (see the
[limits](docs/guide/limits.md)); a fix is made on `main` and released as the next 0.1.x.
How to check that a release was built by this repository's release workflow from its tag
is in [Install from a release](docs/install.md).
