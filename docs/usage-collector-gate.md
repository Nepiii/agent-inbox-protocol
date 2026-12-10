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

## 2. In a test configuration, with synthetic requests only

A separate Worker, D1 database and hostname, used for nothing else:

- [ ] `schema.sql` applied; the table is the only one.
- [ ] A valid synthetic report gives 204 and exactly its counters (read back from D1).
- [ ] Each refused case of the tests gives 400 and no row change.
- [ ] An unknown value creates no new key.
- [ ] A forced write failure leaves no partial count.
- [ ] A body over 2 KiB is refused.
- [ ] The scheduled prune deletes only periods over 24 months old.

## 3. The Cloudflare configuration, checked on the account and on each Worker

Recorded with screenshots or API output, then rechecked with one synthetic request after
everything below is set:

- [ ] Worker logs (Workers Logs, observability) are off.
- [ ] Traces are off.
- [ ] There is no `wrangler tail` session and no tail Worker.
- [ ] There is no Logpush job and no log drain for the zone or the account.
- [ ] No WAF, firewall or request-logging rule on the zone keeps request bodies.
- [ ] No other binding (KV, R2, Queues, Analytics Engine) is attached.
- [ ] After the synthetic request, the only change anywhere is the expected counters.

What stays outside the project's control is Cloudflare's own processing of each request,
under its terms: it ends TLS, so it receives the report's body, the IP address, the time and
the TLS details. The explainer says so.

## 4. Site counts (not wired yet)

`countPage()` is ready and tested. Counting real page views needs three changes to the site's
Worker and its root-pinned uploader (`scripts/site-deploy.py`):
- the Worker must run before the static assets;
- the D1 binding;
- the table of canonical page paths, taken from the reviewed manifest.

That is its own reviewed change, and needs the owner to reinstall the uploader. It passes
sections 2 and 3 before it counts.

## 5. Before real collection

- [ ] The privacy note and the reports' explainer are published on the site. They separate
      what the project keeps (monthly counters) from what Cloudflare processes.
- [ ] Review-security has reviewed the records of sections 1 to 3.
- [ ] The lead and the owner agree to turn on the real hostname.

Only then is `reports.agentinboxprotocol.com` routed to the Worker.
