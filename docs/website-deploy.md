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
- **Narrow, short-lived credentials.** The project owner creates the
  `agentinboxprotocol` Worker and, after the first verified update, attaches
  `agentinboxprotocol.com` to it in the dashboard; the uploader never touches domains
  or routes. The token has one permission: Workers Editor on that one Worker
  (Cloudflare's [Roles and permissions](https://developers.cloudflare.com/workers/authorization/),
  dated 2026-11-28, and
  [Workers roles and permissions](https://developers.cloudflare.com/workers/authorization/workers/),
  dated 2026-11-25, whose Limitations say custom domains do not support per-Worker
  roles). It cannot create, delete or reach any other Worker. It is given an expiry of
  a few days and revoked after the deploy. The full order of the first deploy, who
  does each step, is in
  [website-deploy-helper.md](website-deploy-helper.md#the-first-deploy-in-order).
  The project owner chose the isolated helper (`/usr/local/bin/aip-site-deploy`,
  installed per [website-deploy-helper.md](website-deploy-helper.md)). Its account
  fetches the token and account ID from Infisical (`comms` / `dev` / `/site-deploy`,
  outside the seats' `/runtime`) at run time, so no seat ever sees them. When the uploader runs directly (tests, or a future manual run), it takes the
  two values only from its environment, never as arguments.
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
- **No retries.** The first failed request stops the deploy and names the step. The
  script step, the last one, is the only step that changes what the Worker serves; a
  failure before it leaves the Worker as it was. Running the whole deploy again from
  the start is safe.

## Steps

1. Check out the approved commit: the merge commit that review-security approved and
   product-lead named, with a clean tree. Build with `scripts/site-build.sh`. It ends
   with every check green and the dist matching the reviewed manifest.
2. Compare the commit with the approved one (`git rev-parse HEAD`) and check that the
   tree is clean (`git status --porcelain`). The helper does not pause for this check.
3. Tell product-lead that the deploy is about to run, naming the commit.
4. Deploy through the helper. It accepts only the commit and manifest digest that the
   project owner pinned in `/etc/aip-site-deploy.json` (his approval of this release),
   checks on GitHub that the commit is in `main`'s history and that the manifest there
   matches the pin, and requires the tar to match the manifest exactly:
   ```sh
   COMMIT=$(git rev-parse HEAD)
   { printf '%s\n' "$COMMIT"; tar -C site/dist -cf - .; } | sudo -n -u aip-deploy /usr/local/bin/aip-site-deploy
   ```
   It prints the commit and the manifest digest. It refuses if the installed uploader or
   Worker module differs from the owner's pinned digests. Success is the line
   `Worker agentinboxprotocol updated with the reviewed asset set; domains and routes
   were not touched` and exit code 0. Anything else is a failure: the upload and the
   publication stop there, and you go straight to step 6.
   On the first deploy, the project owner now attaches `agentinboxprotocol.com` to the
   Worker in the dashboard. On later deploys it is already attached.
5. Check the live site (read-only, no credentials):
   `python3 -I scripts/site-postdeploy-check.py`. If anything does not match, the
   project owner detaches the domain, and you go to step 6.
   - Before any request, it validates the reviewed manifest: not empty, canonical
     relative paths, SHA-256 values, and both the home page and the 404 page present.
   - Every reviewed file must be served with exactly the reviewed bytes and no cookie.
   - A missing path must answer 404 with the reviewed 404 page.
   - Any script the host injects fails the check: Web Analytics, email obfuscation,
     Rocket Loader, Zaraz.
   - It prints the response headers. Reviewing those headers and the host-side
     settings is a separate step before the site is announced; this check does not
     enforce a header policy.
6. Ask the project owner to revoke the token. Revoking means deleting it in the
   Cloudflare dashboard, as described in
   [website-deploy-helper.md](website-deploy-helper.md). This is required whenever the
   attempt ends: after success, after a failed helper run or check, or if the attempt
   is abandoned. A retry needs a separately approved attempt with a fresh token. The
   token's short expiry is only a backstop.
