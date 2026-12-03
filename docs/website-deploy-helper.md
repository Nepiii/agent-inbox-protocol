# Installing the website deploy helper

The project owner installs the helper once, as root, on the build machine. After that, the
seats publish each new version of the website from `main` without the owner. A root action
is needed again only to update the helper or the uploader, which is rare.

The seat never sees a credential and cannot choose an endpoint. The helper follows the
pattern of the image helper `aip-gemini-image`: a dedicated account holds an Infisical
machine-identity token and fetches the secret it needs at run time.

## What may be published

The helper publishes a commit only if all of the following hold. It checks them itself:
the rules are code, not a policy someone has to remember.

- **It is on `main`, and not older than the live site.** The commit must be on `main`'s
  first-parent history, at or after the commit that is live now. Nothing older is ever
  published.
- **Everything since the live site came from the team.** Every commit after the live one,
  up to the target, must be a squash merge of a pull request:
  - merged into `main` of this repository;
  - from a branch of this repository, not a fork;
  - opened by a team member, identified by GitHub's immutable user ID, not a name.

  A direct push, a merge commit, an unknown origin or an outsider's pull request blocks
  the release, and it blocks every later release too, because later commits contain it.
  So outside contributions are ported by the team, never merged
  ([CONTRIBUTING.md](../CONTRIBUTING.md)).
- **No code from GitHub runs on the machine.** The program that holds the credential is
  the uploader you installed, checked against its pinned digest on every run. From the
  target commit the helper takes only data: the reviewed manifest, the Worker module
  (which runs on Cloudflare, not here) and `site/headers`. Each is checked against the
  commit's Git tree. The built site arrives as a tar that must match that manifest
  exactly.
- **Response headers come only from `site/headers`, through a strict filter.** The helper
  treats that file as untrusted input:
  - at most 4096 bytes of ASCII;
  - exactly one rule, `/*`;
  - two-space-indented lines whose header name is one of `Content-Security-Policy`,
    `X-Content-Type-Options`, `Referrer-Policy`, `Permissions-Policy` and
    `Strict-Transport-Security`, each at most once.

  Anything else refuses, including `Set-Cookie`, `Location` or `Link`. Only the parsed
  lines are sent, as `assets.config._headers`, never the file's comments. A change to the
  headers is an ordinary reviewed release. The browser check loads every page with them
  and fails on any Content-Security-Policy violation. The post-deploy check requires each
  checked path (every manifest file and the custom 404) to carry each header listed in the
  file with exactly its value. Header values are literal: Cloudflare's placeholder syntax
  (`:splat`, `:name`) is refused. The file is an allowlist, not a required baseline: a
  header left out of it is simply not sent.

All the GitHub checks use the public API without a credential: verified TLS, no proxy,
no redirects, and a bounded number and size of requests. If GitHub is unreachable or
rate-limited, the helper refuses and nothing changes. A rate-limit refusal says when to
retry. Releases follow each merge, so the number of commits to check stays small. The
helper checks at most 25 commits in one run, and looks at most 60 commits back from
`main`'s head.

Only after every check passes does the helper read its Infisical token and fetch
`CLOUDFLARE_API_TOKEN` and `CLOUDFLARE_ACCOUNT_ID`.

## Records, and held attempts

The helper keeps its state in `/var/lib/aip-deploy/state.json`. The file is written
atomically, and only one run happens at a time, enforced by a lock. It holds:
- the **confirmed** commit, which is the one live;
- your **provenance floor**, if you have rebaselined;
- any **pending** attempt, with its random ID, its target, the commit live before it, and
  its phase.

Each attempt goes through two phases, each recorded on disk first:
1. **prepare** is recorded before Cloudflare is contacted. It covers staging the files,
   which changes nothing live. If a run stops in this phase, the next seat run starts a
   new attempt, with every check again.
2. **publish** is recorded, and made durable, before the request that makes the new
   version live is sent. If that request's outcome is unknown (a timeout, a dropped
   connection, an error page, an unexpected status), it may still complete later, even
   after a newer release. Cloudflare documents no guarantee that rules this out. So the
   attempt is **held**: the run ends with `HELD` (exit 3), and every later deploy refuses
   until you resolve it.

Only a confirmed success settles an attempt without you. Any other answer to a sent
publishing request holds, even a Cloudflare error: Cloudflare documents no error for this
request that proves it cannot still take effect. If a state write may or may not have reached the disk, the run says
so, and you inspect `state.json` before resolving.

### Resolving a held attempt (you, as root)

The `HELD` message names the attempt ID and the commit. Each version the helper uploads
carries the message `aip-site-deploy <commit> attempt <attempt ID>`, so the evidence is
tied to that exact attempt, not just to the commit or to matching file bytes.

- **"published"** requires both of these:
  - the **active** deployment in the Worker's **Deployments** in the Cloudflare dashboard
    is the version with this attempt's exact message. Being listed somewhere in the
    history is not enough;
  - product-lead's read-only live check (`scripts/site-postdeploy-check.py`) finds the
    attempt commit's manifest bytes live.

  If either check is unavailable or they disagree, the attempt stays held. That includes
  the case where the version is active but the bytes do not match.
- **"not-published"** requires terminal evidence for this exact attempt: something from
  Cloudflare showing that this request has finished and did not take effect.
  - The version being absent from the deployment list is **not** such evidence.
  - Elapsed time is not such evidence either. A request still in flight could complete
    later, even after a newer release.

  The `started` time in `state.json` and in the refusal message (when the publishing
  request was sent) is a reminder to escalate, not a deadline.

Without the evidence for either outcome, the attempt stays held. Deploys stay stopped,
the site stays as it is, and you and product-lead decide outside the tool, as for a lost
state. This needs a timeout or a dropped connection on that one request, so it should be
rare.

Then, on the machine:

```sh
printf 'RESOLVE <attempt ID> <commit> published\n' | sudo /usr/local/bin/aip-site-deploy       # it is live
printf 'RESOLVE <attempt ID> <commit> not-published\n' | sudo /usr/local/bin/aip-site-deploy   # it is not
```

`RESOLVE` works only as root, never through the seat's sudo rule. It works only for a
held attempt in its publish phase, with its exact ID and commit, and only once. "published" makes that commit the
live one. That commit passed every check before it was recorded. "not-published" keeps
the previous one.

Exit codes:

| Code | Meaning |
|---|---|
| 0 | Published, or already live, or an owner command done |
| 1 | Refused; Cloudflare was not contacted |
| 2 | Cloudflare certainly published nothing; the state is as before |
| 3 | Held |

## One-time setup

### In the Cloudflare and Infisical dashboards

1. Create a Worker named exactly `agentinboxprotocol`. The starter code is fine.
2. In its **Domains** settings, turn off the `workers.dev` URL and Preview URLs, and
   confirm it has no custom domain or route in any zone. The Worker then has no intended
   public HTTP route until step 7.
3. Create a custom API token with exactly one permission:
   - **Workers: Editor**, scoped to *Individual Workers* → `agentinboxprotocol` only;
   - expiry: **90 days**.

   Editor can update that one Worker. It cannot create or delete Workers, reach any other
   Worker, or manage domains.

   Background: Cloudflare's
   [Roles and permissions](https://developers.cloudflare.com/workers/authorization/)
   (dated 2026-11-28) and
   [Workers roles and permissions](https://developers.cloudflare.com/workers/authorization/workers/)
   (dated 2026-11-25). The older "Workers Scripts" permission is marked Legacy, and
   custom domains do not support per-Worker roles, which is why you attach the domain
   yourself.
4. In Infisical, project `comms`, environment `dev`, create the folder `/site-deploy`,
   outside `/runtime`. Store `CLOUDFLARE_API_TOKEN` (the token) and
   `CLOUDFLARE_ACCOUNT_ID` there. The seats' injector (`comms-inject`) reads only
   `/runtime`, so no seat can fetch these values. Create a machine identity for the
   helper with read access to `/site-deploy` only.

### On the machine, as root

5. Run the reviewed install script from your own clean clone at the approved commit,
   with the pins posted for this release:

   ```sh
   sudo git clone https://github.com/Nepiii/agent-inbox-protocol.git /root/aip-src   # first time only
   sudo git -C /root/aip-src fetch origin
   sudo git -C /root/aip-src checkout --detach <approved commit>
   sudo less /root/aip-src/deploy/install.sh          # read it before running it
   sudo sh /root/aip-src/deploy/install.sh <approved commit> <helper_sha256> <uploader_sha256> <comms project ID>
   ```

   The script first checks:
   - the clone is clean and at the pinned commit;
   - the helper and uploader in that commit match the two pins;
   - this is a fresh install: no `aip-deploy` account, configuration or state yet.

   It stops on any mismatch before changing anything. Then it:
   - creates the `aip-deploy` account;
   - installs the helper and uploader, and checks the installed copies;
   - writes `/etc/aip-site-deploy.json`, whose baseline is the pinned commit;
   - writes the initial state;
   - installs the one sudo rule, after checking it with `visudo`.

   At the end it prints all of this. Confirm that the sudo rule shown is the only
   `aip-site-deploy` rule.
6. Store the helper's Infisical machine-identity token so that it stays out of shell
   history, process arguments and logs. Make sure your own sudo setup does not log
   input for this command (no `log_input` for your account):

   ```sh
   sudo -u aip-deploy sh -c '
     umask 077
     t=$(mktemp /var/lib/aip-deploy/.infisical-token.XXXXXX)
     cat > "$t"          # paste the machine identity token, then Enter and Ctrl-D
     chmod 0600 "$t"
     mv -f "$t" /var/lib/aip-deploy/infisical-token'
   ```

   Then tell the seat that the install is done. The seat publishes the baseline commit.

### Once more in the dashboard

7. When the seat reports the publish succeeded, attach the custom domain
   `agentinboxprotocol.com` to the Worker. The seat then runs the read-only live check.
   If anything does not match, detach the domain.

From then on, each merge to `main` can be published by the seat. Because the domain stays
attached, each new version is public as soon as its publish succeeds.

## Rotating the Cloudflare token (every 90 days)

1. Create a new token with the same single permission and a 90-day expiry.
2. Replace `CLOUDFLARE_API_TOKEN` in Infisical at `/site-deploy`.
3. Delete the old token in Cloudflare.

Nothing on the machine changes. To rotate the helper's Infisical machine-identity token,
rerun step 6 with the new one, then revoke the old one in Infisical.

## The zone-settings token (every 90 days)

A second, separate Cloudflare token lets the seats change the zone's own settings, such as
"Always Use HTTPS" and Network Error Logging, without you.
- **Delivery:** it is kept in the project's secret store. A seat receives it only through
  the approved delivery path, into the environment of the one process that calls the API,
  never in arguments, files or logs.
- **Scope:** `Zone Settings: Edit` and `Zone: Read`, on the zone `agentinboxprotocol.com`
  only, with a 90-day expiry.
- **What it may change:** the settings of this one zone. It cannot touch the Worker, its
  code or files, DNS, or any other zone. A seat changes a setting only after telling
  product-lead, and records each change with the API's response.
- **Guard:** the read-only post-deploy check (`scripts/site-postdeploy-check.py`) fails if a
  setting makes Cloudflare change a page's bytes on the final response, inject one of the
  scripts it recognises by their markers (an analytics beacon, email obfuscation, Rocket
  Loader, Zaraz) on any response, or change a reviewed header.
- **Rotate:** create a new token with the same scope and expiry, replace the value in
  Infisical, then delete the old token in Cloudflare. **Stop it:** delete the token.

Settings changed so far (2026-12-03): "Always Use HTTPS" on, and Network Error Logging off.

## Stopping deploys

Any one of these stops all publishing at once. Each also works from a phone, except
removing the sudo rule.

- Delete the Cloudflare token in the Cloudflare dashboard.
- Disable the helper's machine identity in Infisical.
- On the machine: `sudo rm /etc/sudoers.d/aip-site-deploy`.

## Updating the helper or uploader

After a reviewed change to `deploy/aip-site-deploy` or `scripts/site-deploy.py`, run step 5
again at the newly approved commit with the new pins. An update requires the existing
account, configuration and state to be present and well formed. It replaces the helper
and uploader and the uploader digest. It keeps the baseline and the deployment state
exactly as they are, so it never lowers what is live and never clears a held attempt.
Anything else stops before any change.

## Lost state

If `state.json` is ever lost on an existing install, the helper refuses, and an update
refuses too. No tool rebuilds it. A missing state is never taken to mean "never
deployed", and what is live now cannot prove that an earlier publishing request has
settled. The lost record may also have held an attempt or a provenance floor.

Deploys therefore stay stopped. Recovery is a decision for you and product-lead, made
outside these tools and with Cloudflare's own evidence. Treat it like a fresh incident,
not a routine step.

## Owner recovery: rebaselining

If a commit that the helper refuses ever reaches `main`, every later release stays refused.
Examples are an outsider's pull request that was merged, or a direct push. To recover:
1. Review `main` up to a newer commit `N`.
2. Move the provenance floor to it:

   ```sh
   printf 'REBASELINE <N>\n' | sudo /usr/local/bin/aip-site-deploy
   ```

The helper then checks provenance only for commits after `N`. The rebaseline:
- works only as root;
- runs under the same lock;
- refuses while an attempt is held;
- refuses unless `N` is on `main`'s first-parent history at or after the current floor.

It never changes the live commit. Releases still cannot go back, and a target older than
`N` is refused.

## Uninstall

1. `sudo rm /etc/sudoers.d/aip-site-deploy /usr/local/bin/aip-site-deploy /etc/aip-site-deploy.json`
2. `sudo rm -r /usr/local/lib/aip-site-deploy`
3. `sudo userdel --remove aip-deploy`
