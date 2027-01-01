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
| The latest 0.3.x release | Yes, in a new 0.3.x release |
| Older 0.3.x releases, all 0.2.x and 0.1.x releases, and release candidates | No fixes for new reports (see below): upgrade to the latest 0.3.x release |
| `main` | Yes; reports against it are welcome |

The latest release is [v0.3.2](https://github.com/Nepiii/agent-inbox-protocol/releases/tag/v0.3.2).
If you have an earlier version, upgrade before you open your inbox again: the steps are under "How to upgrade" in its notes, and you keep your
inbox's folder. If you have v0.1.0 or v0.1.1, read the
[upgrade notice](https://github.com/Nepiii/agent-inbox-protocol/issues/279) too.

**What changed after the release of v0.3.0.** Until this change, this page promised fixes for the latest 0.2.x
release, in a new 0.2.x release. Both earlier promises hold:

- For reports received before this change took effect, also those received since v0.3.0 was released, we will still
  deliver any promised 0.2.x fix in a new 0.2.x release.
- For reports received before the policy changed on 2026-12-25, we will still deliver any promised 0.1.x fix in a new
  0.1.x release.

These releases are a draft for a pilot. Use them with made-up names and
content only. Sharing by link is a preview. Nobody has walked it on a real Mac yet
([limits](docs/guide/limits.md#what-you-may-share-and-ask)).

A fix is made on `main` and released as the next 0.3.x, and as a new
0.2.x or 0.1.x too where the promises above say so.
How to check that a release was built by this repository's release workflow from its tag
is in [Install from a release](docs/install.md).
