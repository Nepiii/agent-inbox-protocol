# Deploying the website

The website is served by a Cloudflare Worker with static assets. Its only code is
`scripts/site-worker.mjs`, which hands each request to the uploaded files. Deploying is
a manual step, done only after the project owner's recorded yes. CI never deploys.
CI tests the deploy and post-deploy scripts against local fakes inside a loopback-only
network namespace, so they never reach Cloudflare and use no token.

## Conditions

- **Only the reviewed build.** `scripts/site-deploy.py` refuses to make any request
  unless `site/dist` matches `site/dist-manifest.json` byte for byte. That manifest is
  reviewed with each change to the site.
- **Only the documented API.** The script uses Cloudflare's
  [direct upload](https://developers.cloudflare.com/workers/static-assets/direct-upload/)
  flow, with Python's standard library and no npm package. (Cloudflare's own tool,
  wrangler, requires `sharp`, which the [licence policy](dependency-audit.md) keeps out
  of this project.) Each endpoint is cited in the script.
- **Narrow, short-lived credentials.** The token has one permission: Account,
  Workers Scripts: Edit. That permission covers every Worker on the account, so the
  token is given an expiry of a few days and revoked after the deploy.
  `CLOUDFLARE_API_TOKEN` and `CLOUDFLARE_ACCOUNT_ID` live in Infisical at
  `comms` / `dev` / `/runtime`. They are injected into the deploy command only, one
  each, with the approved injector, and never passed as arguments.
  - The script refuses if its environment holds any other variable apart from a few
    ordinary, non-secret ones, such as another project secret or a proxy setting.
  - It sends credentials only to Cloudflare's API origin: TLS is verified, proxy
    settings are ignored, and any redirect fails the step without being followed.
  - A failed step reports the HTTP status and Cloudflare's numeric error codes only.
- **Only the reviewed revision.** In live mode the script uses only the tracked
  `site/dist-manifest.json` and `site/dist`. Its test inputs (`--dist`, `--manifest`,
  a loopback API) work only in test mode with a synthetic token. It refuses if the
  script, the Worker module or the manifest differs from the checked-out commit, and
  prints that commit and their SHA-256 before sending anything.
- **No retries, and partial updates.** The first failed request stops the deploy and
  names the step. The script step replaces the live Worker's code and assets. If a
  later step, such as attaching the domain, fails, the Worker is already updated.
  Running the whole deploy again from the start is safe.

## Steps

1. Check out the approved commit: the merge commit that review-security approved and
   product-lead named, with a clean tree. Build with `scripts/site-build.sh`. It ends
   with every check green and the dist matching the reviewed manifest.
2. Compare what the deploy will use with the approved revision: the commit, and the
   SHA-256 of `scripts/site-deploy.py`, `scripts/site-worker.mjs` and
   `site/dist-manifest.json`. The script prints all four first and refuses on a
   modified file.
3. Tell product-lead that the deploy is about to run, with those values.
4. Deploy, injecting only the two values with the approved injector,
   `/home/comms/bin/comms-inject`. It reads one named secret from Infisical
   (`comms` / `dev` / `/runtime`) and exports only that one. Nest it once per value,
   starting from a clean environment:
   ```sh
   env -i PATH=/usr/bin:/bin HOME="$HOME" \
     /home/comms/bin/comms-inject CLOUDFLARE_API_TOKEN CLOUDFLARE_API_TOKEN -- \
     /home/comms/bin/comms-inject CLOUDFLARE_ACCOUNT_ID CLOUDFLARE_ACCOUNT_ID -- \
     python3 -I scripts/site-deploy.py
   ```
   The two mappings must be configured in `comms-inject` by the project owner.
   Alternatively, the owner's isolated-helper pattern can run the deploy without the
   values ever entering this session. Do not use `infisical run`: it injects every
   secret at the path. The deploy refuses any environment that holds more than the
   two values and ordinary variables, and names what else is present.
5. Check the live site (read-only, no credentials):
   `python3 -I scripts/site-postdeploy-check.py`.
   - Before any request, it validates the reviewed manifest: not empty, canonical
     relative paths, SHA-256 values, and both the home page and the 404 page present.
   - Every reviewed file must be served with exactly the reviewed bytes and no cookie.
   - A missing path must answer 404 with the reviewed 404 page.
   - Any script the host injects fails the check: Web Analytics, email obfuscation,
     Rocket Loader, Zaraz.
   - It prints the response headers. Reviewing those headers and the host-side
     settings is a separate step before the site is announced; this check does not
     enforce a header policy.
6. Revoke the token.
