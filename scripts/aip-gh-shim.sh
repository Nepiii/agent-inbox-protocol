#!/bin/sh
# GitHub access for the seats of the shared comms account, through the GitHub App broker only
# (scripts/github-app-token.py and scripts/github-app-adapters.py). Installed by hand as
# /home/comms/bin/gh, first on the account's PATH, at the cutover (docs/agent-github-identity.md);
# git reaches it through the repository's credential helper '!/home/comms/bin/gh auth git-credential'.
#
# There is no owner token here and no fallback to one. Everything that is not exactly right stops,
# with a message and a non-zero exit:
#   - no seat: OPENRIG_SESSION_NAME unset or empty;
#   - no seat map: /etc/aip-github/seats missing, not a regular file or unreadable;
#   - the seat not in the map, in it more than once, on a line that is not "<seat> <app>", or
#     with an App other than agents or review.
# The map is root-owned and lists every seat: "<OPENRIG_SESSION_NAME> <agents|review>", one per
# line; lines starting with # are comments. It routes; it is not access control: every seat can
# run the broker for either App (shared sudo rule), so review independence is not enforced.
# The adapter's own exit status is the shim's (it refuses anything outside this repository).
set -eu
MAP=/etc/aip-github/seats
ADAPTER=/usr/local/bin/aip-gh-adapter

fail() { echo "aip-gh-shim: $*; nothing was sent to GitHub" >&2; exit 1; }

seat=${OPENRIG_SESSION_NAME:-}
[ -n "$seat" ] || fail "no seat (OPENRIG_SESSION_NAME is not set)"
if [ ! -f "$MAP" ] || [ ! -r "$MAP" ]; then fail "no readable seat map at $MAP"; fi

# Every line for this seat: its App, or "bad" for a line that is not exactly two fields.
apps=$(awk -v s="$seat" '$1 == s { if (NF == 2) print $2; else print "bad" }' "$MAP") \
  || fail "the seat map at $MAP could not be read"
case "$apps" in
  agents | review) app=$apps ;;
  "") fail "seat $seat is not in $MAP" ;;
  *) fail "seat $seat has no single valid App in $MAP (agents or review)" ;;
esac

if [ "${1:-}" = auth ] && [ "${2:-}" = git-credential ]; then
  shift 2
  exec env AIP_GH_APP="$app" "$ADAPTER" credential "$@"
fi
exec env AIP_GH_APP="$app" "$ADAPTER" gh "$@"
