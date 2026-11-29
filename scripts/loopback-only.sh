#!/usr/bin/env bash
# Runs a command in a new network namespace whose only interface is loopback, so nothing
# it starts can reach another host: a connection to any non-loopback address fails with
# "network unreachable" before a packet is sent. Used for the website's browser check.
#
# Uses bubblewrap when it may create the namespace without privileges; otherwise
# `sudo -n unshare --net` (hosted CI runners), dropping back to the calling user before
# the command runs. Fails if neither is available. The command itself should verify the
# boundary (scripts/site-browser-check.py does), rather than trust this wrapper.
set -euo pipefail
if [ "$#" -eq 0 ]; then
  echo "usage: loopback-only.sh COMMAND [ARG...]" >&2
  exit 2
fi
if command -v bwrap >/dev/null 2>&1 && bwrap --dev-bind / / --unshare-net -- true 2>/dev/null; then
  exec bwrap --dev-bind / / --unshare-net --die-with-parent -- "$@"
fi
if command -v unshare >/dev/null 2>&1 && command -v setpriv >/dev/null 2>&1 && sudo -n true 2>/dev/null; then
  uid="$(id -u)" gid="$(id -g)"
  # sudo resets the environment: carry over only what the command needs.
  exec sudo -n unshare --net -- /bin/sh -c '
    ip link set lo up || exit 2
    uid="$1" gid="$2"; shift 2
    exec setpriv --reuid="$uid" --regid="$gid" --clear-groups -- "$@"' \
    sh "$uid" "$gid" env PATH="$PATH" HOME="${HOME:-/nonexistent}" CHROME="${CHROME:-}" LANG=C.UTF-8 "$@"
fi
echo "loopback-only: cannot create a network namespace (no usable bubblewrap, no passwordless sudo)" >&2
exit 2
