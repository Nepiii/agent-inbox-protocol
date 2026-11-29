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
  `comms` / `dev` / `/runtime`. They are injected into the deploy command only.
  The script accepts them only from its environment, never prints them, and
  redacts them from any error.
- **No retries.** The first failed request stops the deploy and names the step. It
  is safe to run again from the start.

## Steps

1. Build: `scripts/site-build.sh`. It ends with every check green and the dist
   matching the reviewed manifest.
2. Tell product-lead that the deploy is about to run.
3. Deploy, with the two values injected for this one command, for example:
   `infisical run --env=dev --path=/runtime -- python3 -I scripts/site-deploy.py`
4. Check the live site (read-only, no credentials):
   `python3 -I scripts/site-postdeploy-check.py`. Every reviewed file must be served
   with exactly the reviewed bytes, with no cookie. A missing path must answer 404
   with the reviewed 404 page. Any script the host injects fails the check: Web
   Analytics, email obfuscation, Rocket Loader, Zaraz. The script also prints the
   response headers for review.
5. Revoke the token.
