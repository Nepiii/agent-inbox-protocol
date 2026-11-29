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
   once, each matching its SHA-256. After the archive only NUL padding may follow.
   The whole input (commit line, tar and padding) is limited to 64 MiB.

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

Get the manifest digest from a checkout of that commit:
`git show <commit>:site/dist-manifest.json | sha256sum`.

## Infisical

- Store `CLOUDFLARE_API_TOKEN` and `CLOUDFLARE_ACCOUNT_ID` in their own folder,
  `comms` / `dev` / `/site-deploy`, outside `/runtime`. The seats' approved injector
  (`comms-inject`) reads only `/runtime`, so no seat can fetch these values, not even
  through the approved path.
- Create a machine identity for the helper with read access to `/site-deploy` only.
- Cloudflare token (My Profile, API Tokens, Custom token): one permission, Account,
  Workers Scripts: Edit, restricted to your account, with an expiry of a few days.
  That permission covers every Worker on the account, which is why the expiry is short.

## Install

Run these from a clean checkout of the commit that review-security approved and
product-lead named:

```sh
# 1. A dedicated account with no login shell.
sudo useradd --system --home-dir /var/lib/aip-deploy --create-home --shell /usr/sbin/nologin aip-deploy
sudo chmod 0700 /var/lib/aip-deploy

# 2. The helper and the reviewed uploader, owned by root.
sudo install -d -o root -g root -m 0755 /usr/local/lib/aip-site-deploy/scripts
sudo install -o root -g root -m 0644 scripts/site-deploy.py scripts/site-worker.mjs /usr/local/lib/aip-site-deploy/scripts/
sudo install -o root -g root -m 0755 deploy/aip-site-deploy /usr/local/bin/aip-site-deploy
sha256sum /usr/local/lib/aip-site-deploy/scripts/site-deploy.py /usr/local/lib/aip-site-deploy/scripts/site-worker.mjs
#    -> uploader_sha256 and worker_sha256 for the config

# 3. The release pin (root-owned, not writable by others), as shown above.
sudo install -o root -g root -m 0644 /dev/null /etc/aip-site-deploy.json
sudoedit /etc/aip-site-deploy.json

# 4. The seat account may run that one command as aip-deploy, with no arguments, no
#    preserved environment and no input or output logging.
sudo tee /etc/sudoers.d/aip-site-deploy >/dev/null <<'EOF'
Defaults!/usr/local/bin/aip-site-deploy env_reset, !setenv, !log_input, !log_output
comms ALL=(aip-deploy) NOPASSWD: /usr/local/bin/aip-site-deploy ""
EOF
sudo chmod 0440 /etc/sudoers.d/aip-site-deploy
sudo visudo -cf /etc/sudoers.d/aip-site-deploy
```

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
  `scripts/site-deploy.py` or `scripts/site-worker.mjs`, rerun install step 2 from
  the newly approved commit, then update `uploader_sha256` and `worker_sha256`.
- **Uninstall:**
  `sudo rm /etc/sudoers.d/aip-site-deploy /usr/local/bin/aip-site-deploy /etc/aip-site-deploy.json`,
  then `sudo rm -r /usr/local/lib/aip-site-deploy`, then
  `sudo userdel --remove aip-deploy`.
