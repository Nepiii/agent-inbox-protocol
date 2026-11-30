#!/bin/sh
# Install or update the website deploy helper. Run by the project owner, as root, from a clean
# clone of the repository checked out at the approved commit:
#
#   sudo sh deploy/install.sh <commit> <helper_sha256> <uploader_sha256> <infisical_project_id>
#
# The commit and the two digests are the pins posted for this release. The script stops on any
# mismatch, and decides everything before it changes anything. It never touches a credential:
# the Infisical machine-identity token is stored separately (docs/website-deploy-helper.md).
#
# A fresh install (no aip-deploy account, configuration or state) creates all three, with the
# baseline set to <commit>. An update (all three exist and are well formed) replaces the helper
# and uploader and the uploader digest, and keeps the baseline and the deployment state exactly as
# they are. Anything in between (a partial install, a missing or malformed configuration or
# state) stops before any change; a lost state is recovered separately:
#
#   sudo sh deploy/install.sh --recover-state <live commit>
#
# where <live commit> is the commit the owner verified as live in the Cloudflare dashboard.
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
SRC=$(cd "$(dirname "$0")/.." && pwd)
cd "$SRC"
[ -z "$(git status --porcelain)" ] || fail "the clone has local changes; use a clean clone at the approved commit"
PLAN="/usr/bin/python3 -I $SRC/deploy/install-plan.py"
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
if id aip-deploy >/dev/null 2>&1; then ACCOUNT=1; else ACCOUNT=0; fi

if [ "${1:-}" = "--recover-state" ]; then
  [ $# -eq 2 ] || fail "usage: sh deploy/install.sh --recover-state <live commit>"
  $PLAN recover "$CONFIG" "$STATE/state.json" "$ACCOUNT" "$2" "$TMP/state.json" || fail "recovery refused"
  install -o aip-deploy -g aip-deploy -m 0600 "$TMP/state.json" "$STATE/state.json"
  echo "Recovered: the deployment state now confirms $2 as live."
  cat "$STATE/state.json"
  exit 0
fi

[ $# -eq 4 ] || fail "usage: sh deploy/install.sh <commit> <helper_sha256> <uploader_sha256> <infisical_project_id>"
C=$1 H=$2 U=$3 PROJECT=$4
echo "$C" | grep -Eqx '[0-9a-f]{40}' || fail "the commit pin is not a 40-hex commit SHA"
echo "$H" | grep -Eqx '[0-9a-f]{64}' || fail "the helper pin is not a SHA-256"
echo "$U" | grep -Eqx '[0-9a-f]{64}' || fail "the uploader pin is not a SHA-256"
echo "$PROJECT" | grep -Eqx '[A-Za-z0-9_-]{1,128}' || fail "the Infisical project ID has unexpected characters"

# 1. the source: this clone is at the pinned commit, and its files match the pins
[ "$(git rev-parse HEAD)" = "$C" ] || fail "the clone is not at the pinned commit $C"
[ "$(git show "$C:deploy/aip-site-deploy" | sha256sum | cut -d' ' -f1)" = "$H" ] || fail "deploy/aip-site-deploy in $C does not match the helper pin"
[ "$(git show "$C:scripts/site-deploy.py" | sha256sum | cut -d' ' -f1)" = "$U" ] || fail "scripts/site-deploy.py in $C does not match the uploader pin"
[ "$(sha deploy/aip-site-deploy)" = "$H" ] && [ "$(sha scripts/site-deploy.py)" = "$U" ] || fail "the files on disk differ from the commit"
[ -x /usr/bin/infisical ] || echo "install.sh: note: /usr/bin/infisical is missing; the helper needs it to fetch its two values"

# 2. decide, before changing anything: fresh install or update
MODE=$($PLAN plan "$CONFIG" "$STATE/state.json" "$ACCOUNT") || fail "see the reason above"
if [ "$MODE" = fresh ]; then
  $PLAN config "$TMP/config.json" - "$REPO" "$REPO_ID" "$TEAM_USER_IDS" "$C" "$U" "$PROJECT"
  $PLAN state "$TMP/state.json"
else
  $PLAN config "$TMP/config.json" "$CONFIG" "$REPO" "$REPO_ID" "$TEAM_USER_IDS" "$C" "$U" "$PROJECT"
fi
printf '%s\n' \
  "Defaults!$BIN env_reset, !setenv, !log_input, !log_output" \
  "$SEAT_ACCOUNT ALL=(aip-deploy) NOPASSWD: $BIN \"\"" > "$TMP/sudoers"
visudo -cf "$TMP/sudoers" >/dev/null || fail "the sudo rule did not pass visudo"
echo "install.sh: $MODE install from $C"

# 3. the account and its private directory (fresh only)
if [ "$MODE" = fresh ]; then
  useradd --system --home-dir "$STATE" --create-home --shell /usr/sbin/nologin aip-deploy
fi
install -d -o aip-deploy -g aip-deploy -m 0700 "$STATE"

# 4. the helper and the uploader, root-owned, checked after copying
install -d -o root -g root -m 0755 "$LIB"
install -o root -g root -m 0644 scripts/site-deploy.py "$LIB/site-deploy.py"
rm -f "$LIB/site-worker.mjs"     # not installed any more: each release's Worker module is fetched as data
install -o root -g root -m 0755 deploy/aip-site-deploy "$BIN"
[ "$(sha "$BIN")" = "$H" ] && [ "$(sha "$LIB/site-deploy.py")" = "$U" ] || fail "an installed copy does not match its pin"

# 5. configuration; the initial state only on a fresh install (an update never touches it)
install -o root -g root -m 0644 "$TMP/config.json" "$CONFIG"
if [ "$MODE" = fresh ]; then
  install -o aip-deploy -g aip-deploy -m 0600 "$TMP/state.json" "$STATE/state.json"
fi

# 6. the one sudo rule: the seat account may run the helper as aip-deploy, with no arguments,
#    no preserved environment and no input or output logging
install -o root -g root -m 0440 "$TMP/sudoers" "$SUDOERS"

# 7. what was installed
echo
echo "Installed from commit $C ($MODE)"
echo "  $BIN  sha256 $(sha "$BIN")"
echo "  $LIB/site-deploy.py  sha256 $(sha "$LIB/site-deploy.py")"
echo "Configuration ($CONFIG):"
cat "$CONFIG"
echo "Deployment state ($STATE/state.json):"
cat "$STATE/state.json"
ls -ld "$STATE"; ls -l "$BIN" "$CONFIG" "$SUDOERS" "$STATE/state.json"
echo "Sudo rule for $SEAT_ACCOUNT:"
sudo -l -U "$SEAT_ACCOUNT" | grep aip-site-deploy || fail "the sudo rule is not in effect"
if [ -e "$STATE/infisical-token" ]; then
  echo "The Infisical token file exists; it was not read or changed."
else
  echo "Next: store the helper's Infisical machine-identity token (docs/website-deploy-helper.md)."
fi
