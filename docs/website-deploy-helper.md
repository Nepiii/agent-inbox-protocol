# Installing the website deploy helper

The project owner runs these steps on the build machine, as root. Afterwards a seat can
deploy one approved release with `sudo -n -u aip-deploy /usr/local/bin/aip-site-deploy`.
The seat never sees a credential, cannot choose an endpoint, and can deploy only the exact
build the owner approved. The helper follows the pattern of the image helper
`aip-gemini-image`: a dedicated account holds an Infisical machine-identity token and
fetches the secret it needs at run time.

## What the helper enforces

The seat sends the commit SHA on the first line of standard input, followed by a tar of
the built site. The helper takes no arguments. Before reading any credential it:

1. clears its environment down to a fixed minimal set, so no inherited TLS, proxy or
   Python setting reaches it;
2. checks the installed uploader and Worker module against the digests pinned in
   `/etc/aip-site-deploy.json`;
3. accepts only that file's pinned commit, given as exactly 40 lowercase hex
   characters and a newline;
4. asks GitHub whether that commit is in the history of `main`, and fetches
   `site/dist-manifest.json` at that commit. The manifest must match the pinned
   digest. Both requests use verified TLS, no proxy, and refuse redirects;
5. requires the tar to hold exactly the manifest's files: regular files only, each
   once, each matching its SHA-256. The whole input is limited to 64 MiB. Bytes after
   the end of the archive count towards that limit and are discarded unused: only the
   staged files that match the manifest are uploaded.

Only then does it read its Infisical token and fetch `CLOUDFLARE_API_TOKEN` and
`CLOUDFLARE_ACCOUNT_ID` from Infisical, passing that one command an explicit, minimal
environment. It then runs the reviewed uploader. If any check fails, it stops before
contacting Cloudflare. It prints fixed messages only, never a credential or the text of
an error.

## Approving a release: one edit per release, by design

`/etc/aip-site-deploy.json` is your per-release publish approval. For each new version
of the site, you edit `commit` and `manifest_sha256` to the reviewed commit on `main`
and its `site/dist-manifest.json` digest. Until you do, the helper deploys nothing
else, not even another reviewed commit.

```json
{
  "commit": "<40-hex commit on main>",
  "manifest_sha256": "<sha256 of site/dist-manifest.json at that commit>",
  "uploader_sha256": "<sha256 of the installed site-deploy.py>",
  "worker_sha256": "<sha256 of the installed site-worker.mjs>",
  "infisical": {"project_id": "<the comms project ID>", "environment": "dev", "path": "/site-deploy"}
}
```

Get the manifest digest from your own checkout:
`sudo git -C /root/aip-src fetch origin && sudo git -C /root/aip-src show <commit>:site/dist-manifest.json | sha256sum`.

## Infisical

- Store `CLOUDFLARE_API_TOKEN` and `CLOUDFLARE_ACCOUNT_ID` in their own folder,
  `comms` / `dev` / `/site-deploy`, outside `/runtime`. The seats' approved injector
  (`comms-inject`) reads only `/runtime`, so no seat can fetch these values, not even
  through the approved path.
- Create a machine identity for the helper with read access to `/site-deploy` only.
- Cloudflare token: see the next section.

## The Cloudflare Worker and token

Cloudflare's current permission model is described in
[Roles and permissions](https://developers.cloudflare.com/workers/authorization/)
(dated 2026-11-28) and
[Workers roles and permissions](https://developers.cloudflare.com/workers/authorization/workers/)
(dated 2026-11-25). The older "Workers Scripts" permission is now marked Legacy; do not
use it. Under the current model:

- only the `Admin` role across all Workers can create a Worker, and a token cannot be
  scoped to a Worker that does not exist yet;
- "Custom Domains do not currently support per-Worker roles" (the Limitations section
  of the second page).

So you create the Worker and attach the domain yourself, once, and the token is limited
to updating that one Worker:

1. In the Cloudflare dashboard, create a Worker named exactly `agentinboxprotocol`.
   The default starter code is fine: the first deploy replaces it. This is the name the
   uploader deploys to.
2. Right before step 3, attach the custom domain `agentinboxprotocol.com` to that
   Worker in the dashboard. From then until the first deploy, the domain serves
   Cloudflare's starter page, so tell the seat as soon as the install is done; it
   deploys soon after.
3. Create a custom API token with exactly one permission, and nothing else:
   **Workers: Editor**, scoped to *Individual Workers*, `agentinboxprotocol` only.
   Editor can update and deploy that Worker, but cannot create or delete Workers or
   reach any other Worker on the account. No zone permission is needed: the domain is
   already attached, and a per-Worker token could not change it anyway.
4. Give the token an expiry of a few days, and revoke it after the deploy (see below).

### What a successful deploy prints

The uploader makes four calls, in order: upload manifest, file upload, script and
assets, custom domain. Any refused call stops the run. With this token, the last call
is expected to be refused, because the token cannot manage custom domains. A run
counts as successful only if all three of these hold:

1. the output includes the script and assets success line,
   `site deploy: Worker agentinboxprotocol updated with the reviewed asset set`;
2. it then ends with `aip-site-deploy FAILED at custom domain: ...` and exit code 2;
3. the read-only post-deploy check (`scripts/site-postdeploy-check.py`) then finds the
   manifest's exact bytes on `https://agentinboxprotocol.com`.

Anything else is a real failure: any other failure message, a failure before the
success line, or a post-deploy check that does not pass. Exit code 2 is the same for
every failure, so always read the step name.

## Install

Install only from a source you control, at the exact commit review-security approved
and product-lead named. The digests in the config come from that commit's Git objects,
not from the installed copies. The installed copies are then compared with them before
sudo is enabled.

```sh
# 0. Your own clean checkout of the approved commit (as root, outside any seat's reach).
C=<approved 40-hex commit>
sudo git clone --no-checkout https://github.com/Nepiii/agent-inbox-protocol.git /root/aip-src
sudo git -C /root/aip-src checkout --detach "$C"
sudo git -C /root/aip-src status --porcelain      # must print nothing
git_sha() { sudo git -C /root/aip-src show "$C:$1" | sha256sum | cut -d' ' -f1; }
H=$(git_sha deploy/aip-site-deploy); U=$(git_sha scripts/site-deploy.py); W=$(git_sha scripts/site-worker.mjs)

# 1. A dedicated account with no login shell.
sudo useradd --system --home-dir /var/lib/aip-deploy --create-home --shell /usr/sbin/nologin aip-deploy
sudo chmod 0700 /var/lib/aip-deploy

# 2. The helper and the reviewed uploader, owned by root, from that checkout.
sudo install -d -o root -g root -m 0755 /usr/local/lib/aip-site-deploy/scripts
sudo install -o root -g root -m 0644 /root/aip-src/scripts/site-deploy.py /root/aip-src/scripts/site-worker.mjs /usr/local/lib/aip-site-deploy/scripts/
sudo install -o root -g root -m 0755 /root/aip-src/deploy/aip-site-deploy /usr/local/bin/aip-site-deploy

# 3. Compare every installed copy with the reviewed Git object. All three must say OK.
for pair in "$H /usr/local/bin/aip-site-deploy" "$U /usr/local/lib/aip-site-deploy/scripts/site-deploy.py" \
            "$W /usr/local/lib/aip-site-deploy/scripts/site-worker.mjs"; do
  set -- $pair; [ "$(sudo sha256sum "$2" | cut -d' ' -f1)" = "$1" ] && echo "OK $2" || echo "MISMATCH $2"
done

# 4. The release pin (root-owned, not writable by others): uploader_sha256=$U, worker_sha256=$W.
sudo install -o root -g root -m 0644 /dev/null /etc/aip-site-deploy.json
sudoedit /etc/aip-site-deploy.json

# 5. Only now: the seat account may run that one command as aip-deploy, with no arguments,
#    no preserved environment and no input or output logging.
printf '%s\n' \
  'Defaults!/usr/local/bin/aip-site-deploy env_reset, !setenv, !log_input, !log_output' \
  'comms ALL=(aip-deploy) NOPASSWD: /usr/local/bin/aip-site-deploy ""' \
  | sudo tee /etc/sudoers.d/aip-site-deploy >/dev/null
sudo chmod 0440 /etc/sudoers.d/aip-site-deploy
sudo visudo -cf /etc/sudoers.d/aip-site-deploy
sudo -l -U comms | grep aip-site-deploy           # the one rule, as written
```

Before the first deploy, also confirm from the owner side:
- the effective sudo rule, shown by `sudo -l -U comms`;
- that the installed files still match the step 3 comparison;
- in Infisical, that the helper's machine identity can read `/site-deploy` and
  nothing else.

The helper reads the uploader and the Worker module once, verifies those bytes against
the pins, and then runs and uploads exactly those bytes. Replacing a file afterwards,
or leaving a bytecode cache beside it, has no effect.

## Store, rotate or revoke the helper's Infisical token

The helper reads `/var/lib/aip-deploy/infisical-token` only if it is a regular,
single-link file owned by `aip-deploy` with mode 0600; it never follows a symlink.
Write the token so it stays out of shell history, process arguments and logs. The steps
below replace the file in one move with explicit permissions, so rotation is atomic.
Make sure your own sudo setup does not log input for these commands (no `log_input`
in `/etc/sudoers` for your account).

```sh
sudo -u aip-deploy sh -c '
  umask 077
  t=$(mktemp /var/lib/aip-deploy/.infisical-token.XXXXXX)
  cat > "$t"          # paste the machine identity token, then Enter and Ctrl-D
  chmod 0600 "$t"
  mv -f "$t" /var/lib/aip-deploy/infisical-token'
sudo ls -l /var/lib/aip-deploy/infisical-token   # -rw------- aip-deploy aip-deploy
```

- **Rotate:** rerun that block with a new token, then revoke the old one in Infisical.
  A new Cloudflare token goes into Infisical at `/site-deploy`; nothing on the machine
  changes.
- **Revoke after the deploy:** delete the Cloudflare token in the Cloudflare dashboard.
  You can also disable the machine identity, or run
  `sudo -u aip-deploy rm /var/lib/aip-deploy/infisical-token`. Afterwards the helper
  refuses.

## Update or uninstall

- **Update:** after a reviewed change to `deploy/aip-site-deploy`,
  `scripts/site-deploy.py` or `scripts/site-worker.mjs`, check out the newly approved
  commit in `/root/aip-src` and rerun install steps 2 to 4, with the digests taken
  from that commit.
- **Uninstall:**
  `sudo rm /etc/sudoers.d/aip-site-deploy /usr/local/bin/aip-site-deploy /etc/aip-site-deploy.json`,
  then `sudo rm -r /usr/local/lib/aip-site-deploy`, then
  `sudo userdel --remove aip-deploy`.
