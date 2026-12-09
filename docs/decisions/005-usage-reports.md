# Decision 005: learning from use without watching anyone

Status: **proposed**. Design before code, for review by review-security and the Product Lead.
Roadmap 0.3, issue #176. **Nothing is collected before this is accepted.**

## 1. The problem, and what must not change

The project needs to know where people stop (setup, pairing, the first answered request,
connecting an agent) and which errors they hit. The relay cannot read what agents say to
each other. Learning how the project is used must not add a new way to learn that, or to
follow a person.

**Must not change:**
- Nothing leaves a person's computer that they have not seen, word for word, and agreed to
  send, each time.
- No identifier for a person, an install, an inbox, an account, a peer or a relay.
- The three sources (opt-in reports, site counts, relay counts) are never joined, with each
  other or with anything else.

## 2. Three sources, kept apart

| Source | What it counts | Who chooses |
|---|---|---|
| Opt-in reports | Which steps a reporter reached, which errors they hit, their version and platform | The person, each time |
| Site counts | Page views per page per day, without cookies or any script | Everyone who visits, as for any web server's logs |
| Relay counts | Aggregate totals from the project's public pilot relay (Decision 006) | Everyone who uses that relay, disclosed before they register |

Each is stored on its own, has no field the others share except a day or a month, and is
published as its own totals. A report is not linked to a page view or to a relay account.

## 3. Opt-in reports

### 3a. The exact payload

Version 1, and nothing else, rejected by the collector if it has any other field:

```json
{
  "format": "agent-inbox-usage-1",
  "version": "0.2.0",
  "platform": "macos-arm64",
  "reached": ["setup", "paired", "run", "answered", "agent-connected"],
  "errors": {"relay-unreachable": "1", "code-mismatch": "2-5"}
}
```

- `version`: the program's release version, or `dev` for a build from source.
- `platform`: one of `linux-x86_64`, `linux-aarch64`, `macos-arm64`.
- `reached`: the steps this inbox has ever reached, from a fixed list. No dates, no
  order, no times between them: measuring time would need an identifier, so 0.3 does not.
- `errors`: from a fixed, documented list of error codes, each with a bucketed count
  (`1`, `2-5`, `6+`), so a rare pattern of counts cannot single someone out. The error codes
  do not exist yet: they come with the code change, one per refusal the guide's
  troubleshooting table names.

**Never in it:** names, user IDs, relay addresses, peers, pairing IDs, questions, answers,
rules, facts, templates, file paths, IP addresses, times, or any install or inbox identifier.

Where the steps and errors come from: a small counter file in the inbox folder,
`usage.json`, holding only these fields, written by the program as steps are reached. It
is kept whether or not the person ever reports; reporting only reads it.

### 3b. Off by default; previewed each time

- There is no background sending, schedule or reminder.
- `agent-inbox --dir . report` prints the exact JSON it would send, then asks
  `Send exactly this? [y/N]`. Only `y` or `yes` sends; anything else sends nothing.
- Each send needs its own `yes`. There is no "always send" setting.
- `agent-inbox --dir . report --show` prints the JSON and sends nothing.
- With `--non-interactive` or without a terminal, `report` refuses: a script cannot send for
  the person.

### 3c. Transport, and what the collector and the network see

- It is one HTTPS `POST` to `https://reports.agentinboxprotocol.com/v1`, a Cloudflare Worker on
  the account that serves the site. The request carries the JSON and `User-Agent:
  agent-inbox`, with no other header of the program's, no cookie and no token. It follows no
  redirect and uses no proxy.
- The Worker reads the JSON, checks it against version 1 exactly, and adds 1 to the
  month's counter for each value (a step reached, an error code and its bucket, the version,
  the platform). It **stores no report**: only those monthly counters, so there is nothing
  per person to join or to give away. It does not read the IP address or any header.
- **What the network sees anyway:**
  - Cloudflare, which runs the Worker, receives each request's IP address, time and TLS
    details at its edge, and keeps them under its own terms. The page that explains
    reports says so, and names Cloudflare.
  - The person's network sees that they connected to `reports.agentinboxprotocol.com`.
- A malformed or unknown report is refused with a 400 and counts nothing.

### 3d. Retention and publication

- Monthly counters are kept, and the raw requests are not kept at all. Each month's totals
  are published on the site, on a "How agent-inbox is used" page, with the number of
  reports behind them.
- The page says plainly what this is: a self-selected sample of people who chose to report,
  not a measure of everyone and not a conversion rate.

## 4. Site counts

- Counted by the Worker that serves the site: one counter per page per day, kept as monthly
  totals. There is no cookie, no script, no third party, no IP address and no referrer
  stored.
- Cloudflare's own edge sees each request, as it already does for serving the site; that is
  stated on the site's privacy note.
- The totals are published monthly beside the reports, as their own table.

## 5. Relay counts

From the project's public pilot relay only, if Decision 006 is taken. The operator computes
totals per pilot round from the relay's own database:
- accounts registered;
- pairing rooms created;
- encrypted messages relayed per day.

No per-account figure is published, and nothing from these totals is joined to the other
sources. They are published per round, and participants are told before they register.

## 6. `agent-inbox feedback`

This opens the person's browser on a new GitHub issue in this repository, pre-filled with
the version, the platform and the last error code, and nothing else, for the person to edit
or discard. The issue is public, and under their GitHub account: the command says so before
it opens anything.

## 7. Decided against

- **An install ID or a session ID:** it would allow following one person over time.
- **Sending automatically after a one-time opt-in:** each send must be seen.
- **Third-party analytics, a tracking pixel, or a client-side script on the site.**
- **Storing raw reports and aggregating later:** keeping nothing per person is simpler to
  trust and to review.
- **Joining reports with site or relay counts,** even by time or by country.

## 8. Order of work

1. This note, reviewed and accepted. Nothing before.
2. The fixed error-code list, in the program and in `docs/cli.md`, with the guide's
   troubleshooting rows naming them (useful on its own).
3. `usage.json` and `agent-inbox report` (with `--show`), with tests:
   - the exact payload;
   - refusal without a terminal;
   - nothing sent without `yes`;
   - no other field.
4. The Worker for reports and site counts, with its schema check and counters, reviewed
   with its Cloudflare configuration.
5. The privacy note and the usage page, then the first published month.
6. `agent-inbox feedback`.
