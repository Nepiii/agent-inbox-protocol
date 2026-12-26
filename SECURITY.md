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
| The latest 0.2.x release | Yes, in a new 0.2.x release |
| Older 0.2.x releases | No: install the latest one |
| 0.1.x, all releases | No fixes for new reports after this policy change (see below): upgrade to the latest 0.2.x release |
| `main` | Yes; reports against it are welcome |

The latest release is [v0.2.1](https://github.com/Nepiii/agent-inbox-protocol/releases/tag/v0.2.1).
If you have v0.2.0 or any 0.1.x, upgrade: the steps are under "How to upgrade" in its notes, and you keep your
inbox's folder. If you have v0.1.0 or v0.1.1, read the
[upgrade notice](https://github.com/Nepiii/agent-inbox-protocol/issues/279) too.

**What changed on 2026-12-25.** Until this change, this page promised fixes for the latest 0.1.x release, in
a new 0.1.x release. For reports received before this change took effect, we will still provide any
promised fix for the latest 0.1.x in a new 0.1.x release.

These releases are a draft for a pilot. Pairing by codes, and everything in 0.2.x, is for made-up
names and content only. Sharing a project by link, from 0.3 on, is for what you could publish, and nothing
confidential
([limits](docs/guide/limits.md#what-you-may-share-and-ask)).

A fix is made on `main` and released as the next 0.2.x, and as a new
0.1.x too where the paragraph above says so.
How to check that a release was built by this repository's release workflow from its tag
is in [Install from a release](docs/install.md).
