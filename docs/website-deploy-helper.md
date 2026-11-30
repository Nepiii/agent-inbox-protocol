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
  target commit the helper takes only data: the reviewed manifest, and the Worker module
  (which runs on Cloudflare, not here). Each is checked against the commit's Git tree.
  The built site arrives as a tar that must match that manifest exactly.

All the GitHub checks use the public API without a credential: verified TLS, no proxy,
no redirects, and a bounded number and size of requests. If GitHub is unreachable or
rate-limited, the helper refuses and nothing changes. A rate-limit refusal says when to
retry. Releases follow each merge, so the number of commits to check stays small. The
helper checks at most 25 commits in one run, and looks at most 60 commits back from
`main`'s head.

Only after every check passes does the helper read its Infisical token and fetch
`CLOUDFLARE_API_TOKEN` and `CLOUDFLARE_ACCOUNT_ID`.

## Records, and held attempts

The helper keeps its state in `/var/lib/aip-deploy/state.json`. This holds the
**confirmed** commit, which is the one live, and any **pending** attempt. The file is
written atomically. Only one run happens at a time, enforced by a lock.

Before it contacts Cloudflare, the helper records the attempt as pending. After
Cloudflare accepts the new version, it records the commit as confirmed. If it cannot
tell whether Cloudflare published the version, the attempt stays pending, the run ends
with `HELD` (exit 3), and every later run refuses until the attempt is resolved. That
happens on a timeout or a dropped connection on the publishing request, or when the
confirmation cannot be written.

To resolve a held attempt, product-lead decides from the read-only live check
(`scripts/site-postdeploy-check.py`). The seat then runs
`printf 'RESOLVE %s\n' <commit> | sudo -n -u aip-deploy /usr/local/bin/aip-site-deploy`.
That only raises the confirmed commit to the held one; nothing lowers it. Each version
is uploaded with the message `aip-site-deploy <commit>`, visible in the Cloudflare
dashboard under the Worker's deployments.

Exit codes:

| Code | Meaning |
|---|---|
| 0 | Published, or already live |
| 1 | Refused; Cloudflare was not contacted |
| 2 | Cloudflare refused before publishing; nothing changed |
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
   sudo sh /root/aip-src/deploy/install.sh <helper_sha256> <uploader_sha256> <comms project ID>
   ```

   The script checks that the clone is clean and that the helper and uploader in that
   commit match the two pins, and stops on any mismatch. It then:
   - creates the `aip-deploy` account;
   - installs the helper and uploader and checks the installed copies;
   - writes `/etc/aip-site-deploy.json`, whose baseline is this commit;
   - writes the initial state;
   - installs the one sudo rule after checking it with `visudo`.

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

## Stopping deploys

Any one of these stops all publishing at once. Each also works from a phone, except
removing the sudo rule.

- Delete the Cloudflare token in the Cloudflare dashboard.
- Disable the helper's machine identity in Infisical.
- On the machine: `sudo rm /etc/sudoers.d/aip-site-deploy`.

## Updating the helper or uploader

After a reviewed change to `deploy/aip-site-deploy` or `scripts/site-deploy.py`, run step 5
again at the newly approved commit with the new pins. An update keeps the existing baseline
and the deployment state. It never lowers what is live.

## Owner recovery: rebaselining

If a commit that the helper refuses ever reaches `main`, every later release stays refused.
Examples are an outsider's pull request that was merged, or a direct push. To recover, you
review `main` up to a newer commit `N`. Then you set it as the confirmed commit, so that
the helper checks only what comes after it:

```sh
cd /root/aip-src && sudo git fetch origin
OLD=$(sudo cat /var/lib/aip-deploy/state.json)   # note the current confirmed commit C
sudo git -C /root/aip-src rev-list --first-parent origin/main | grep -n -x -e <N> -e <C>   # N must be listed before C
printf '{"version": 1, "confirmed": "%s", "pending": null}' <N> | sudo -u aip-deploy sh -c \
  'umask 077; cat > /var/lib/aip-deploy/.state.new && mv -f /var/lib/aip-deploy/.state.new /var/lib/aip-deploy/state.json'
```

A rebaseline only moves forward. It treats `N` as live, so the next release must be newer
than `N`.

## Uninstall

1. `sudo rm /etc/sudoers.d/aip-site-deploy /usr/local/bin/aip-site-deploy /etc/aip-site-deploy.json`
2. `sudo rm -r /usr/local/lib/aip-site-deploy`
3. `sudo userdel --remove aip-deploy`
