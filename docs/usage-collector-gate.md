# The usage collector's gate

[Decision 005](decisions/005-usage-reports.md) allows no collection until this gate has
passed. The code is in `workers/usage/`; its tests run in `scripts/site-build.sh`. **Nothing
here is deployed, and nothing collects, until every item below is recorded and
review-security has reviewed the records.**

## 1. Before anything is deployed

- [ ] The allowlist is generated from `docs/spec/v0.1/usage-codes.json` (build-protocol's
      error codes, steps, platforms and buckets), not the provisional `allowlist.json`, and a
      test checks that the two match.
- [ ] The release-version list holds only published releases.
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
- [ ] Each refused case of the tests gives 400 and no row change. That includes a body over
      2 KiB, and a request to `workers.dev` or a preview URL, which must get 404 or fail.
- [ ] An unknown value creates no new key.
- [ ] A forced write failure leaves no partial count. This is real D1's rollback, recorded
      here; the unit tests show only the collector's batching.
- [ ] The scheduled prune deletes only periods over 24 months old.
- [ ] After the last synthetic request, the only change anywhere is the expected counters,
      with no log entry in any of the places listed in section 2.

The same checks, sections 2 and 3, are repeated on the live configuration before it is
routed, with ingress still restricted.

## 4. Site counts (not wired yet)

`countPage()` is ready and tested. Counting real page views needs three changes to the site's
Worker and its root-pinned uploader (`scripts/site-deploy.py`):
- the Worker must run before the static assets;
- the D1 binding;
- the table of canonical page paths, taken from the reviewed manifest.

Site counts use a D1 database and binding of their own, never the reports database, so
that the two sources stay apart (Decision 005, section 2). That is its own reviewed change,
and needs the owner to reinstall the uploader. It passes sections 2 and 3 before it counts.

## 5. Before real collection

- [ ] The privacy note and the reports' explainer are published on the site. They separate
      what the project keeps (monthly counters) from what Cloudflare processes.
- [ ] Review-security has reviewed the records of sections 1 to 3, on the test and the live
      configuration.
- [ ] The lead and the owner agree to turn on the real hostname.

Only then is `reports.agentinboxprotocol.com` set as the live `REPORTS_HOST`, routed to the
Worker, and its ingress opened.
