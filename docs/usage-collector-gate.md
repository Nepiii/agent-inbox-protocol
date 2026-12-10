# The usage collector's gate

[Decision 005](decisions/005-usage-reports.md) allows no collection until this gate has
passed. The code is in `workers/usage/`; its tests run in `scripts/site-build.sh`.

Two things are kept apart. **Synthetic deployment** is permitted once sections 1 and 2 are
recorded: a deployment with public ingress denied, receiving only synthetic requests from the
reviewer and the operator. **Real collection**, meaning public ingress with real reports
counted, starts only after every item below is recorded and review-security has reviewed the
records.

## 1. Before anything is deployed

- [ ] The allowlist is `docs/spec/v0.1/usage-codes.json` itself (build-protocol's error
      codes, steps, platforms and buckets). The Worker imports it and builds the list when it
      loads (`workers/usage/allowlist.mjs`); a malformed source, or another format, stops it
      loading. There is no copy, and a test checks the built list against the file.
- [ ] The release-version list, `workers/usage/versions.json`, holds only published
      releases (it is empty until v0.1.0 is published).
- [ ] Review-security has reviewed the code at an exact commit.

## 2. The configuration, set before the first request of any kind

From its first deployment, the Worker can be reached only on purpose, and nothing is logged.
These are set and recorded before any request is sent, then rechecked:

- [ ] The test configuration: a separate Worker, D1 database and hostname, used for nothing
      else. Its hostname is set as `REPORTS_HOST`; the Worker answers 404 and writes nothing
      on any other host, and on every host when `REPORTS_HOST` is unset.
- [ ] Ingress to that hostname is restricted to the reviewer's and the operator's addresses
      (a firewall rule on the zone), so only synthetic requests can arrive.
- [ ] The `workers.dev` route and preview URLs are disabled, and requests to them are
      checked to fail. Any other route to the Worker is checked to be absent.
- [ ] Worker logs (Workers Logs, observability) and traces are off.
- [ ] There is no `wrangler tail` session and no tail Worker.
- [ ] There is no Logpush job and no log drain for the zone or the account.
- [ ] No WAF, firewall or request-logging rule on the zone keeps request bodies.
- [ ] No other binding (KV, R2, Queues, Analytics Engine) is attached.

What stays outside the project's control is Cloudflare's own processing of each request,
under its terms: it ends TLS, so it receives the report's body, the IP address, the time and
the TLS details. The explainer says so.

## 3. In that test configuration, with synthetic requests only

- [ ] `schema.sql` applied; the table is the only one.
- [ ] A valid synthetic report gives 204 and exactly its counters (read back from D1).
- [ ] Each refused body of the tests (malformed, an unknown value, over 2 KiB) gives 400 and
      no row change.
- [ ] Off the configured host, nothing is counted: a request to `workers.dev` or a preview URL
      gets 404 or cannot connect, and changes no row.
- [ ] An unknown value creates no new key.
- [ ] A forced write failure leaves no partial count. This is real D1's rollback, recorded
      here; the unit tests show only the collector's batching.
- [ ] The scheduled prune deletes only periods over 24 months old.
- [ ] After the last synthetic request, the only change anywhere is the expected counters,
      with no log entry in any of the places listed in section 2.

These checks use the test configuration's own D1 database, which is never the live one.

## 4. Site counts (not wired yet)

`countPage()` is ready and tested. Counting real page views needs three changes to the site's
Worker and its root-pinned uploader (`scripts/site-deploy.py`):
- the Worker must run before the static assets;
- the D1 binding;
- the table of canonical page paths, taken from the reviewed manifest.

Site counts use a D1 database and binding of their own, never the reports database, so
that the two sources stay apart (Decision 005, section 2). That is its own reviewed change,
and needs the owner to reinstall the uploader. It passes sections 2 and 3 before it counts.

## 5. The live configuration, still private

In this order:

1. Section 2 applied to the live Worker and its own, empty live D1 database: logging and
   observability off, `workers.dev` and previews disabled, and **public ingress to
   `reports.agentinboxprotocol.com` denied** by a zone firewall rule that lets in only the
   reviewer's and the operator's addresses.
2. `REPORTS_HOST` set to `reports.agentinboxprotocol.com`, and the route bound, with ingress
   still denied to everyone else.
3. The synthetic checks of section 3 run against it from the allowed addresses, and the D1
   readback recorded.
4. A clean baseline: the synthetic rows are deleted from the live database, and an empty
   `counters` table is read back and recorded. Nothing synthetic remains to be published.
5. A request from any other address is checked to be refused at the firewall.

## 6. Before real collection

- [ ] The privacy note and the reports' explainer are published on the site. They separate
      what the project keeps (monthly counters) from what Cloudflare processes.
- [ ] Review-security has reviewed the records of sections 1 to 3 (test) and 5 (live), with
      the empty baseline.
- [ ] The lead and the owner agree to open it.

Only then is the firewall rule that denies public ingress removed. That is the start of real
collection.
