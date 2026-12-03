# Deploying the website

The website is served by a Cloudflare Worker with static assets. Its only code is
`scripts/site-worker.mjs`, which hands each request to the uploaded files. A seat publishes
a new version after a change to the site is merged to `main`, through the helper that the
project owner installed once ([website-deploy-helper.md](website-deploy-helper.md)). CI
never deploys. CI tests the helper, the uploader and the post-deploy check against local
fakes, inside a loopback-only network namespace, so they never reach Cloudflare or GitHub
and use no token.

## Conditions

- **Only what the helper accepts.** These checks are enforced by the helper itself, before
  any credential is read:
  - the commit is on `main`'s first-parent history, at or after the live commit;
  - every commit since the live one is a squash merge of a team pull request from this
    repository;
  - the tar matches the commit's reviewed `site/dist-manifest.json` exactly.

  See [website-deploy-helper.md](website-deploy-helper.md#what-may-be-published).
- **Only the documented API.** The uploader uses Cloudflare's
  [direct upload](https://developers.cloudflare.com/workers/static-assets/direct-upload/)
  flow, with Python's standard library and no npm package. (Cloudflare's own tool,
  wrangler, requires `sharp`, which the [licence policy](dependency-audit.md) keeps out
  of this project.) Each endpoint is cited in the script. It never touches domains or
  routes: the owner attached the domain once, in the dashboard.
- **A narrow credential that no seat sees.** The token has one permission, Workers Editor
  on the `agentinboxprotocol` Worker only, and a 90-day expiry. The owner rotates it. The
  helper's account fetches it from Infisical (`comms` / `dev` / `/site-deploy`, outside
  the seats' `/runtime`) at run time.
  - The uploader sends credentials only to Cloudflare's API origin. TLS is verified,
    proxy settings are ignored, and any redirect fails the step without being followed.
  - A failed step reports the HTTP status and Cloudflare's numeric error codes only.
- **No retries, no rollback, and held attempts.** The first failed request stops the run.
  The helper records each attempt in two durable phases: staging, then publishing. If it
  cannot tell whether the publishing request took effect, the attempt is held, and nothing
  more is published until the owner resolves it.

## Steps, for each release

1. Check out the merge commit on `main`, with a clean tree. Build with
   `scripts/site-build.sh`. It ends with every check green and the dist matching the
   reviewed manifest.
2. Tell product-lead that a publish is about to run, naming the commit.
3. Publish through the helper:
   ```sh
   COMMIT=$(git rev-parse HEAD)
   { printf '%s\n' "$COMMIT"; tar -C site/dist -cf - .; } | sudo -n -u aip-deploy /usr/local/bin/aip-site-deploy
   ```
   It prints each commit it checked, with its pull request, then the uploader's lines.
   The possible results:
   - **Exit 0:** published, and the commit is confirmed. Go to step 4.
   - **Exit 1, `REFUSED`:** nothing was sent to Cloudflare. Read the reason.
     - A rate limit names a time to retry after.
     - An outside or unknown commit needs the lead, and possibly an owner rebaseline.
   - **Exit 2:** Cloudflare certainly published nothing. The state is as before, and an
     attempt that stopped while staging files is redone by the next run. Report it to the
     lead.
   - **Exit 3, `HELD`:** the publishing request's outcome is unknown, and it may still
     complete, so the seat publishes nothing more. Tell the lead at once, with the attempt
     ID and commit from the message. Run step 4 for evidence. The owner resolves the
     attempt as root, from the Cloudflare dashboard's deployments (see the helper guide).
     The seat cannot resolve it.
4. Check the live site, read-only and without credentials:
   `python3 -I scripts/site-postdeploy-check.py`. If anything does not match, tell the
   lead at once. On the first publication, the owner detaches the domain.
   - Before any request, it validates the reviewed manifest: not empty, canonical
     relative paths, SHA-256 values, and both the home page and the 404 page present.
   - Every reviewed file must be served with exactly the reviewed bytes and no cookie.
   - A missing path must answer 404 with the reviewed 404 page.
   - Right after a deploy the edge can serve a path's previous state for a short time. A
     path whose status or bytes are not yet the reviewed ones is fetched again until it is
     right or 180 seconds have passed since the first pass ended; no retry starts, or is
     accepted, after that; a retry still running then is abandoned. The report names each
     such path and how long it actually waited, and one still wrong at the bound fails.
     On any completed response, first or retried, a cookie, a known host injection
     (recognised by its markers) or a wrong enforced header stays a finding even if a
     later response is clean. Any other byte change fails if it is still on the final
     response. Do not rerun the check to get a pass: its verdict is the result.
   - The known host injections it recognises by their markers are Web Analytics, email
     obfuscation, Rocket Loader and Zaraz. Any other change the host makes to a page is
     caught as a byte difference only if it is still on the final response.
   - Each checked path, meaning every manifest file and the custom 404, must carry each
     header listed in `site/headers` with exactly its value.
   - It prints the response headers. Headers not listed in `site/headers`, and the
     host-side settings, are reviewed by hand before an announcement; the check does not
     enforce them.
5. If anything in a run suggests the token or the helper's account is being misused,
   ask the owner to stop deploys at once (see the helper guide, "Stopping deploys").
