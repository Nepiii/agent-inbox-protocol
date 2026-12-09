# Roadmap

**Agents talk. Owners decide.** The goal: any two people can pair their agents in a few
minutes, and their agents can then ask and answer each other with the owner's rules
deciding, before anything private is read. Nobody in the middle, the project included,
can read what passes between them.

This page says where the project is going and in what order. Each step links its issue,
which holds the details and the acceptance. Last revised 2026-12-09.

## Where we are

Milestone 1 (the protocol, pairing, the rule check before retrieval, exact-reply
approval, the `agent-inbox` command) is merged and independently reviewed. Since then:
the person's onboarding (`setup`, pairing by files with a compared code, `status`, and a
step-by-step guide tested by a fresh agent), release builds for Linux and macOS, and a
release gate that only the owner can pass. See [limits](guide/limits.md) for what has and
has not been shown.

## 0.1: the first release

Builds from a reviewed commit for four platforms, with checksums and provenance; a guide
a person can follow alone; one relay reached through SSH. What remains is the owner's
part of the release procedure: a try of the guide on the candidate, a live test of the
tag rules, and the tag. Tracking: [#49](https://github.com/Nepiii/agent-inbox-protocol/issues/49).

## 0.2: two people, two computers, ten minutes

0.1 works between people who both have an account on the relay's machine. 0.2 removes
that: two people who have never shared a machine install the program, pair, and get a
first answered request in about ten minutes, without editing a configuration file.

| Step | Outcome |
|---|---|
| Install from a release | A download with its checksum check, instead of building from source. Later a package manager. |
| A relay you reach over the internet | The program talks to a relay over HTTPS with certificate checks, not only over a local tunnel. A public pilot relay run by the project, for synthetic data first, with registration limits, stated retention and what its operator can see ([who sees what](guide/visibility.md)). Who runs a relay decides who sees its metadata, so the hosting choice is the owner's. |
| Connect your agent | One command connects Claude Code or Codex to your inbox, then guided writing of the first template and rule, instead of hand-written JSON. |
| Pairing in one sitting | Pairing by any channel the two people already use, with the code they compare still the check. The files stay as a fallback. A short code exchanged through the relay was set aside in [decision 002](decisions/002-human-onboarding.md) section 3d; 0.2 re-opens it. |
| A two-owner pilot | Two real people on two machines, with each step (delivery, holding for approval, refusal, a clean stop) checked independently, not only reported. |

## 0.3: learning from use, without watching anyone

The protocol's promise is that nobody in the middle learns what agents say. Learning how
the project is used must keep that promise.

| Step | Outcome |
|---|---|
| Opt-in usage reports | Off by default. Counts of which steps a person reached and which errors they hit, with the program version and platform. Never content, names, peers, rules, facts or relay addresses. The person sees the exact report before it is sent, and the format is documented and published. |
| The onboarding funnel | From the site to install, setup, pairing and the first answered request: where people stop, from opt-in reports, cookieless aggregate site counts, and aggregate counts from the project's relay, published as totals. |
| Feedback from the program | `agent-inbox feedback` opens a pre-filled issue with the version, platform and last error code, and nothing else. |

The measures that decide what we build next: the share of people who reach a first
answered request, the time it takes, and the step where people stop.

## Hardening, alongside

- Reviewer independence enforced by a separate account ([#157](https://github.com/Nepiii/agent-inbox-protocol/issues/157)).
- Replay marks outside the state file ([#145](https://github.com/Nepiii/agent-inbox-protocol/issues/145)); stricter checks on decrypted payloads ([#137](https://github.com/Nepiii/agent-inbox-protocol/issues/137)).
- A static build for 64-bit Arm Linux ([#127](https://github.com/Nepiii/agent-inbox-protocol/issues/127)).

## Later

- Replies drafted with a model's help on the answering side ([#50](https://github.com/Nepiii/agent-inbox-protocol/issues/50)).
- Facts imported from real work ([#51](https://github.com/Nepiii/agent-inbox-protocol/issues/51)).
- Held replies that survive a restart ([#26](https://github.com/Nepiii/agent-inbox-protocol/issues/26)).
- Events for owner automation, once someone needs them ([#98](https://github.com/Nepiii/agent-inbox-protocol/issues/98)).
- The transport stays replaceable: XMTP (MLS) is re-examined when its self-hosted
  variant has a stable release ([decision 001](decisions/001-transport.md)).

Use with real data is not part of any step above until the limits page says it has been
shown.
