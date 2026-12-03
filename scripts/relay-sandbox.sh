#!/usr/bin/env bash
# Runs a command in the test relay's sandbox (#47): the relay's egress is enforced, not
# only configured. scripts/dev-relay.sh and the tests start the relay through this, and
# the egress test runs its probe through it.
#
#   scripts/relay-sandbox.sh <dir> <command> [args...]
#
# In the sandbox (bubblewrap, all namespaces unshared):
# - no network: a network namespace of its own with only its own loopback, so the
#   command cannot connect to this machine's network, to its loopback, or anywhere else;
# - an empty environment (--clearenv; bubblewrap itself always sets PWD);
# - read-only: /usr (with /bin, /lib, /lib64 as links into it), the system CA bundle
#   (/etc/ssl; the relay will not start without one, though it has no network to use it
#   on), the installed relay in .relay/tuwunel, and a resolver file naming the sandbox's
#   own loopback, where nothing listens;
# - writable: <dir> only (the relay's data and its Unix socket), and a private /tmp.
# Nothing else of the machine is visible: no home directory, no store of an owner.
# The private /tmp is mounted before the relay and <dir>, so a project folder under /tmp
# stays visible (a later mount covers an earlier one).
# The sandbox ends with the process that started it.
set -euo pipefail

[ $# -ge 2 ] || { echo "usage: scripts/relay-sandbox.sh <dir> <command> [args...]" >&2; exit 2; }
command -v bwrap >/dev/null \
  || { echo "bubblewrap (bwrap) is needed to sandbox the relay; install the bubblewrap package" >&2; exit 1; }
[ -d "$1" ] && [ ! -L "$1" ] || { echo "$1 is not a directory; nothing started" >&2; exit 1; }
dir="$(cd "$1" && pwd -P)"
shift
relay="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)/.relay/tuwunel"
[ -d "$relay" ] || { echo "the test relay is not installed: run scripts/test-relay.sh" >&2; exit 1; }

exec bwrap \
  --unshare-all --die-with-parent --new-session --clearenv \
  --ro-bind /usr /usr \
  --symlink usr/bin /bin --symlink usr/lib /lib --symlink usr/lib64 /lib64 --symlink usr/sbin /sbin \
  --ro-bind /etc/ssl /etc/ssl --ro-bind-try /etc/ca-certificates /etc/ca-certificates \
  --ro-bind-data 3 /etc/resolv.conf \
  --dev /dev --proc /proc --tmpfs /tmp \
  --ro-bind "$relay" "$relay" \
  --bind "$dir" "$dir" \
  --chdir "$dir" \
  -- "$@" 3<<<"nameserver 127.0.0.1"
