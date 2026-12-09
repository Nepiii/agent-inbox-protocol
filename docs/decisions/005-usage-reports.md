# Decision 005: learning from use without watching anyone

Status: **proposed**. Design before code, for review by review-security and the Product Lead.
Roadmap 0.3, issue #176. **Nothing is collected before this is accepted, and before the
collector's configuration has passed the gate in section 3d.**

## 1. The problem, and what must not change

The project needs to know where people stop (setup, pairing, the first answered request,
connecting an agent) and which errors they hit. The relay cannot read what agents say to
each other. Learning how the project is used must not add a new way to learn that, or to
follow a person.

**Must not change:**
- No optional usage report leaves a person's computer unless they have seen it, word for
  word, and agreed to send it, each time. (The site's web server and the project's relay
  measure requests as any server does: section 2 says what, and both are disclosed.)
- No identifier for a person, an install, an inbox, an account, a peer or a relay.
- The three sources (opt-in reports, site counts, relay counts) are never joined, with each
  other or with anything else.
- What is published cannot single anyone out by itself: small numbers are suppressed or
  rolled up (section 6). These are thresholds on submissions and requests, not on unique
  people, and they are not a privacy guarantee: one person can report twice, and a report
  can be bogus. No identifier is added to prevent that.

## 2. Three sources, kept apart

| Source | What it counts | Who chooses |
|---|---|---|
| Opt-in reports | Which steps a reporter reached, which errors they hit, their version and platform | The person: once to start counting locally, and again for each send |
| Site counts | Page views per page | Everyone who visits, as for any web server's logs, disclosed on the site's privacy note |
| Relay counts | Totals per pilot round from the project's public pilot relay (Decision 006) | Everyone who uses that relay, disclosed before they register |

Each is stored on its own, with no field the others share except the period, and is
published as its own table.

## 3. Opt-in reports

### 3a. Counting locally: off until the person agrees

- Nothing is counted until the person turns it on. `agent-inbox --dir . report --enable`
  explains what is counted, shows an example, and asks `Keep a local count of steps and errors
  for usage reports? [y/N]`. Only `y` or `yes` turns it on; a "no", an empty answer or the end
  of input writes nothing.
- The count is `usage.json` in the inbox folder, private to its owner (mode 600, as the
  inbox's other files). It holds only the fields of section 3b, and only on this computer.
  It is kept until the person erases it.
- `report --disable` stops counting and deletes `usage.json`. Deleting the inbox folder
  deletes it too.
- Counting is best effort: a failed write never stops or slows inbox work.
- **The limit:** steps and errors that happened before counting was turned on are not
  counted, so a person who turns it on late reports only what came after.

### 3b. The exact payload

Version 1, and nothing else:

```json
{
  "format": "agent-inbox-usage-1",
  "version": "0.2.0",
  "platform": "macos-arm64",
  "reached": ["setup", "paired", "run", "answered", "agent-connected"],
  "errors": {"relay-unreachable": "1", "code-mismatch": "2-5"}
}
```

- `version`: the program's release version (`MAJOR.MINOR.PATCH`), or `dev` for a build from
  source.
- `platform`: one of `linux-x86_64`, `linux-aarch64`, `macos-arm64`.
- `reached`: the steps this inbox has reached since counting began, from a fixed list, each
  at most once. No dates, no order, no times between them: measuring time would need an
  identifier, so 0.3 does not.
- `errors`: codes from a fixed, documented list, each with a bucketed count (`1`, `2-5`,
  `6+`). The codes do not exist yet: they come first in the work, one per refusal the guide's
  troubleshooting table names.

**Never in it:** names, user IDs, relay addresses, peers, pairing IDs, questions, answers,
rules, facts, templates, file paths, IP addresses, times, or any install or inbox identifier.

### 3c. Sending: previewed and agreed each time

- There is no background sending, schedule or reminder.
- `agent-inbox --dir . report` prints the exact JSON it would send, then asks
  `Send exactly this? [y/N]`. Only `y` or `yes` sends; anything else, including the end of
  input, sends nothing. Each send needs its own `yes`, with no "always send" setting.
- `report --show` prints the JSON and sends nothing.
- With `--non-interactive`, or without a terminal, `report` refuses. That is a guard against
  sending unattended, not proof that a person is at the keyboard.
- **Once sent, a report cannot be withdrawn.** It was added to counters with nothing to
  find it by. Erasing `usage.json` stops future reports only.

### 3d. Transport and the collector

- The report is one HTTPS `POST` to `https://reports.agentinboxprotocol.com/v1`, a Cloudflare
  Worker. The request carries the JSON and `User-Agent: agent-inbox`, with no other header of
  the program's, no cookie and no token, follows no redirect and uses no proxy.
- **What the Worker keeps:** it checks the body against version 1 before any write. It must
  be at most 2 KiB and exactly one JSON object with exactly these keys, no duplicate key, and
  every value from its allowlist (the version pattern, the platform list, the step list, the
  error-code list, the buckets). A body that fails any check is refused with a 400, writes
  nothing, and is not logged. A valid one adds 1, atomically, to the current month's counter
  for each value on its own (a step, an error code with its bucket, the version, the
  platform). No combination is stored, and no report is kept. The Worker reads no IP address
  and no header.
- **What Cloudflare may see and keep, outside the project's control:** Cloudflare ends TLS
  for the Worker. So it receives the JSON body as well as each request's IP address, time and
  TLS details, and may process and keep them under its own terms. The explainer page says so
  and names Cloudflare. The person's network sees that they connected to
  `reports.agentinboxprotocol.com`.
- **The gate before any collection**, recorded and reviewed by review-security with a
  synthetic request, that on the account and the Worker:
  - Worker logs, observability and traces are off;
  - there is no tail, log drain or Logpush job;
  - no account-level WAF or request logging keeps request bodies;
  - the synthetic request leaves exactly the expected counter changes and nothing else.

## 4. Site counts

- Counted by the Worker that serves the site: one counter per page per month. There is no
  cookie, no script, no third party, and no IP address or referrer stored. The same gate as
  in 3d applies.
- Cloudflare's own edge sees each request, as it already does for serving the site. The
  site's privacy note says so, before counting starts.

## 5. Relay counts

From the project's public pilot relay only, if Decision 006 is taken. The operator computes,
per pilot round, from the relay's own database:
- accounts registered;
- pairing rooms created;
- encrypted messages relayed in the round, as one total, never per day.

No per-account figure is computed or published. Participants are told before they register.

## 6. Publication rule

- Only closed periods that do not overlap: whole months for reports and site counts, whole
  rounds for the relay. There are no live counters, no drill-down, and no re-publication of a
  period with a different split.
- **Reports:** a month is published only if it has at least 20 valid submissions. A cell
  under 5 is not shown; neither is any total, complement or difference that would let a
  reader work it out. If too much would be hidden, the month is rolled up into its quarter
  (which is announced in advance as the coarser period); otherwise it is not published.
- **Site:** a page's count is shown only when it is at least 5 for the month; the rest are
  summed as "other pages", if that sum is at least 5.
- **Relay:** a round's totals are published only if the round had at least 5 accounts.
- **Retention:** monthly counters are deleted 24 months after their period ends; the
  published tables stay. Each table says how many submissions or requests it covers, and
  that it is a self-selected sample of people who chose to report, not a measure of everyone
  and not a conversion rate.

## 7. `agent-inbox feedback`

- It prints the exact fields it would put in a new GitHub issue (the version, the platform,
  the last error code), and asks `Open a GitHub issue with these in your browser? [y/N]`.
- On `yes`, it opens the browser on a new issue in this repository, pre-filled with those
  fields. Opening that page sends them to GitHub, even before posting. The issue is posted
  only if the person posts it, and then it is public and under their GitHub account. The
  command says both before it asks.
- On any other answer, it prints the same text as a local draft to copy, and opens nothing.

## 8. Decided against

- **An install ID or a session ID:** it would allow following one person over time.
- **Counting or sending without a "yes", or after a one-time opt-in:** each send must be seen.
- **Third-party analytics, a tracking pixel, or a client-side script on the site.**
- **Storing raw reports and aggregating later:** keeping nothing per person is simpler to
  trust and to review.
- **Joining reports with site or relay counts,** even by time or by country.

## 9. Order of work

1. This note, reviewed and accepted. Nothing before.
2. The fixed error-code list, in the program and in `docs/cli.md`, with the guide's
   troubleshooting rows naming them (useful on its own).
3. `report --enable`, `--disable`, `--show` and the send, with tests:
   - the exact payload;
   - no counting before `--enable`;
   - decline and end of input writing and sending nothing, with zero network;
   - refusal without a terminal;
   - `--disable` erasing the file;
   - a failed counter write not affecting `run`.
4. The Worker for reports and site counts: its allowlist and its atomic counters, then the
   gate in 3d, reviewed with its Cloudflare configuration.
5. The privacy note and the usage page, then the first period that meets section 6.
6. `agent-inbox feedback`.
