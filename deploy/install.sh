#!/bin/sh
# Install or update the website deploy helper. Run by the project owner, as root, from a clean
# clone of the repository checked out at the approved commit:
#
#   sudo sh deploy/install.sh <helper_sha256> <uploader_sha256> <infisical_project_id>
#
# The two digests are the pins posted for this release. The script stops on any mismatch and
# changes nothing it has not checked. It never touches a credential: the Infisical
# machine-identity token is stored separately (docs/website-deploy-helper.md).
#
# What it does, in order:
#   1. checks it runs as root, the clone is clean, and the helper and uploader in this commit
#      match the two pins;
#   2. creates the aip-deploy system account (no login shell) and its private state directory;
#   3. installs the helper and the uploader, root-owned, and checks the installed copies;
#   4. writes /etc/aip-site-deploy.json (root-owned). On a first install the baseline is this
#      commit; on an update the existing baseline is kept;
#   5. writes the initial deployment state only if none exists. An update never resets it, so it
#      never lowers what is live;
#   6. installs the one sudo rule (checked with visudo first);
#   7. prints what it installed, for the owner to confirm.
set -eu
umask 022

REPO="Nepiii/agent-inbox-protocol"
REPO_ID=1475856590          # GitHub's immutable ID for the repository
TEAM_USER_IDS=117275089     # GitHub's immutable user IDs of the team (today: Nepiii), comma-separated
SEAT_ACCOUNT=comms          # the local account the seats run as
BIN=/usr/local/bin/aip-site-deploy
LIB=/usr/local/lib/aip-site-deploy/scripts
CONFIG=/etc/aip-site-deploy.json
STATE=/var/lib/aip-deploy
SUDOERS=/etc/sudoers.d/aip-site-deploy

fail() { echo "install.sh: STOPPED: $*" >&2; exit 1; }
sha() { sha256sum "$1" | cut -d' ' -f1; }

[ "$(id -u)" = 0 ] || fail "run as root (sudo sh deploy/install.sh ...)"
[ $# -eq 3 ] || fail "usage: sh deploy/install.sh <helper_sha256> <uploader_sha256> <infisical_project_id>"
H=$1 U=$2 PROJECT=$3
echo "$H" | grep -Eqx '[0-9a-f]{64}' || fail "the helper pin is not a SHA-256"
echo "$U" | grep -Eqx '[0-9a-f]{64}' || fail "the uploader pin is not a SHA-256"
echo "$PROJECT" | grep -Eqx '[A-Za-z0-9_-]{1,128}' || fail "the Infisical project ID has unexpected characters"

# 1. the source: a clean clone, and the files in this commit match the pins
SRC=$(cd "$(dirname "$0")/.." && pwd)
cd "$SRC"
[ -z "$(git status --porcelain)" ] || fail "the clone has local changes; use a clean clone at the approved commit"
COMMIT=$(git rev-parse HEAD)
[ "$(git show "$COMMIT:deploy/aip-site-deploy" | sha256sum | cut -d' ' -f1)" = "$H" ] || fail "deploy/aip-site-deploy in $COMMIT does not match the helper pin"
[ "$(git show "$COMMIT:scripts/site-deploy.py" | sha256sum | cut -d' ' -f1)" = "$U" ] || fail "scripts/site-deploy.py in $COMMIT does not match the uploader pin"
[ "$(sha deploy/aip-site-deploy)" = "$H" ] && [ "$(sha scripts/site-deploy.py)" = "$U" ] || fail "the files on disk differ from the commit"
[ -x /usr/bin/infisical ] || echo "install.sh: note: /usr/bin/infisical is missing; the helper needs it to fetch its two values"

# 2. the account and its private directory
if ! id aip-deploy >/dev/null 2>&1; then
  useradd --system --home-dir "$STATE" --create-home --shell /usr/sbin/nologin aip-deploy
fi
install -d -o aip-deploy -g aip-deploy -m 0700 "$STATE"

# 3. the helper and the uploader, root-owned, checked after copying
install -d -o root -g root -m 0755 "$LIB"
install -o root -g root -m 0644 scripts/site-deploy.py "$LIB/site-deploy.py"
rm -f "$LIB/site-worker.mjs"     # not installed any more: each release's Worker module is fetched as data
install -o root -g root -m 0755 deploy/aip-site-deploy "$BIN"
[ "$(sha "$BIN")" = "$H" ] && [ "$(sha "$LIB/site-deploy.py")" = "$U" ] || fail "an installed copy does not match its pin"

# 4. the owner configuration (keeps an existing baseline)
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
/usr/bin/python3 -I - "$CONFIG" "$TMP/config.json" "$REPO" "$REPO_ID" "$TEAM_USER_IDS" "$COMMIT" "$U" "$PROJECT" <<'PY'
import json, sys
existing, out, repo, repo_id, team, commit, uploader, project = sys.argv[1:]
baseline = commit
try:
    old = json.load(open(existing))
    if isinstance(old, dict) and isinstance(old.get("baseline_commit"), str) and len(old["baseline_commit"]) == 40:
        baseline = old["baseline_commit"]
except (OSError, ValueError):
    pass
json.dump({"repo": repo, "repo_id": int(repo_id), "team_user_ids": [int(t) for t in team.split(",")],
           "baseline_commit": baseline, "uploader_sha256": uploader,
           "infisical": {"project_id": project, "environment": "dev", "path": "/site-deploy"}},
          open(out, "w"), indent=1)
PY
install -o root -g root -m 0644 "$TMP/config.json" "$CONFIG"

# 5. the initial deployment state, only if there is none
if [ ! -e "$STATE/state.json" ]; then
  printf '%s' '{"version": 1, "confirmed": null, "pending": null}' > "$TMP/state.json"
  install -o aip-deploy -g aip-deploy -m 0600 "$TMP/state.json" "$STATE/state.json"
fi

# 6. the one sudo rule: the seat account may run the helper as aip-deploy, with no arguments,
#    no preserved environment and no input or output logging
printf '%s\n' \
  "Defaults!$BIN env_reset, !setenv, !log_input, !log_output" \
  "$SEAT_ACCOUNT ALL=(aip-deploy) NOPASSWD: $BIN \"\"" > "$TMP/sudoers"
visudo -cf "$TMP/sudoers" >/dev/null || fail "the sudo rule did not pass visudo"
install -o root -g root -m 0440 "$TMP/sudoers" "$SUDOERS"

# 7. what was installed
echo
echo "Installed from commit $COMMIT"
echo "  $BIN  sha256 $(sha "$BIN")"
echo "  $LIB/site-deploy.py  sha256 $(sha "$LIB/site-deploy.py")"
echo "Configuration ($CONFIG):"
cat "$CONFIG"; echo
echo "Deployment state ($STATE/state.json):"
cat "$STATE/state.json"; echo
ls -ld "$STATE"; ls -l "$BIN" "$CONFIG" "$SUDOERS" "$STATE/state.json"
echo "Sudo rule for $SEAT_ACCOUNT:"
sudo -l -U "$SEAT_ACCOUNT" | grep aip-site-deploy || fail "the sudo rule is not in effect"
if [ -e "$STATE/infisical-token" ]; then
  echo "The Infisical token file exists; it was not read or changed."
else
  echo "Next: store the helper's Infisical machine-identity token (docs/website-deploy-helper.md)."
fi
