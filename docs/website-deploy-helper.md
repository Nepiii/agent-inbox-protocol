# Installing the website deploy helper

The project owner runs these steps on the build machine, as root, once. Afterwards a
seat can deploy the website with `sudo -n -u aip-deploy /usr/local/bin/aip-site-deploy`.
It never sees the Cloudflare token, cannot choose where it is sent, and can only deploy
a build that matches a reviewed manifest on `main`. This follows the same pattern as
the image helper `aip-gemini-image`.

## What the helper checks

The seat sends the commit SHA on the first line of standard input, followed by a tar of
the built site. The helper takes no arguments. It then:

1. accepts only a SHA of exactly 40 lowercase hex characters;
2. asks GitHub itself whether that commit is in the history of `main`, and fetches
   `site/dist-manifest.json` at that commit. Both requests use verified TLS, no proxy,
   and refuse redirects;
3. requires the tar to hold exactly the manifest's files: regular files only, each
   once, and each matching its SHA-256;
4. reads the token and account ID from a file that only the `aip-deploy` account can
   read, then runs the reviewed uploader (`site-deploy.py`) on Cloudflare's
   documented upload flow.

If any check fails, it stops before contacting Cloudflare.

## Install

Run these from a clean checkout of the commit review-security approved and product-lead
named:

```sh
# 1. A dedicated account with no login shell.
sudo useradd --system --home-dir /var/lib/aip-deploy --create-home --shell /usr/sbin/nologin aip-deploy
sudo chmod 0700 /var/lib/aip-deploy

# 2. The helper and the reviewed uploader, owned by root.
sudo install -d -o root -g root -m 0755 /usr/local/lib/aip-site-deploy/scripts
sudo install -o root -g root -m 0644 scripts/site-deploy.py scripts/site-worker.mjs /usr/local/lib/aip-site-deploy/scripts/
sudo install -o root -g root -m 0755 deploy/aip-site-deploy /usr/local/bin/aip-site-deploy
sha256sum deploy/aip-site-deploy /usr/local/bin/aip-site-deploy \
  scripts/site-deploy.py scripts/site-worker.mjs /usr/local/lib/aip-site-deploy/scripts/*   # pairs must match

# 3. Allow the seat account to run that one command as aip-deploy, with no arguments.
echo 'comms ALL=(aip-deploy) NOPASSWD: /usr/local/bin/aip-site-deploy ""' | sudo tee /etc/sudoers.d/aip-site-deploy >/dev/null
sudo chmod 0440 /etc/sudoers.d/aip-site-deploy
sudo visudo -cf /etc/sudoers.d/aip-site-deploy
```

## Store the token

Create the token in the Cloudflare dashboard (My Profile, API Tokens, Custom token):

- one permission: Account, Workers Scripts: Edit;
- restricted to your account;
- an expiry of a few days.

The permission covers every Worker on the account, which is why the expiry is short.
Then write the two values into the helper's file. Type or paste them at the prompt, so
they stay out of shell history, process arguments and logs:

```sh
sudo -u aip-deploy sh -c 'umask 077; cat > /var/lib/aip-deploy/cloudflare'
# type two lines, then Ctrl-D:
# CLOUDFLARE_API_TOKEN=<the token>
# CLOUDFLARE_ACCOUNT_ID=<your 32-character account ID>
sudo ls -l /var/lib/aip-deploy/cloudflare   # -rw------- aip-deploy aip-deploy
```

## Rotate or revoke

- **Rotate:** create the new token, rerun the store step (it overwrites the file),
  then delete the old token in the dashboard.
- **Revoke after the deploy:** delete the token in the dashboard (API Tokens, then
  Delete), then remove the file with
  `sudo -u aip-deploy rm /var/lib/aip-deploy/cloudflare`. The helper then refuses,
  saying the credentials file is unavailable.

## Update or uninstall

- **Update:** after a reviewed change to `deploy/aip-site-deploy`,
  `scripts/site-deploy.py` or `scripts/site-worker.mjs`, rerun step 2 of the install
  from the newly approved commit.
- **Uninstall:**
  `sudo rm /etc/sudoers.d/aip-site-deploy /usr/local/bin/aip-site-deploy`, then
  `sudo rm -r /usr/local/lib/aip-site-deploy`, then
  `sudo userdel --remove aip-deploy`.
