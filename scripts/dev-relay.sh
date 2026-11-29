#!/usr/bin/env bash
# Starts the pinned local relay by hand, for trying the agent-inbox program with
# synthetic accounts. It is the same Tuwunel release the tests use, installed and
# checksum-verified by scripts/test-relay.sh.
#
#   scripts/dev-relay.sh [--port <n>]   runs the relay in the foreground; Ctrl-C stops it
#   scripts/dev-relay.sh reset          deletes its accounts and data (relay stopped)
#
# It listens on 127.0.0.1 only (port 8008 unless --port is given), and its data is under
# .relay/dev/ in the project folder (gitignored, private to you). Anyone on this machine
# who can reach 127.0.0.1 can register an account on it: open registration is a
# property of this local pilot relay, not a recommendation for any other relay.
# Federation is off. --data <directory> keeps the data elsewhere (the tests use it so
# as not to touch .relay/dev/).
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

usage() {
  echo "usage: scripts/dev-relay.sh [--port <1024-65535>] [--data <directory>] | [--data <directory>] reset" >&2
  exit 2
}
dir=.relay/dev
port=8008
reset=no
while [ $# -gt 0 ]; do
  case "$1" in
    --port)
      [ $# -ge 2 ] && [[ "$2" =~ ^[0-9]+$ ]] && [ "$2" -ge 1024 ] && [ "$2" -le 65535 ] || usage
      port="$2"; shift 2 ;;
    --data)
      [ $# -ge 2 ] && [ -n "$2" ] || usage
      dir="$2"; shift 2 ;;
    reset) reset=yes; shift ;;
    *) usage ;;
  esac
done
case "$dir" in /*) ;; *) dir="$PWD/$dir" ;; esac

if [ "$reset" = yes ]; then
  if [ -e "$dir/relay.pid" ] && kill -0 "$(cat "$dir/relay.pid")" 2>/dev/null; then
    echo "the local relay is running; stop it first (Ctrl-C in its terminal)" >&2
    exit 1
  fi
  [ -e "$dir" ] || { echo "no local relay data at $dir"; exit 0; }
  # Deletes only a directory that this script set up.
  grep -qs '^server_name = "relay.test"$' "$dir/tuwunel.toml" \
    || { echo "$dir was not set up by this script; nothing deleted" >&2; exit 1; }
  rm -rf "$dir"
  echo "local relay data deleted ($dir)"
  exit 0
fi

scripts/test-relay.sh >/dev/null
binary=.relay/tuwunel/tuwunel

umask 077
mkdir -p "$dir"
chmod 700 "$dir"
if [ -e "$dir/relay.pid" ] && kill -0 "$(cat "$dir/relay.pid")" 2>/dev/null; then
  echo "a local relay is already running (pid $(cat "$dir/relay.pid"))" >&2
  exit 1
fi
cat > "$dir/tuwunel.toml" <<EOF
[global]
server_name = "relay.test"
database_path = "$dir/db"
address = ["127.0.0.1"]
port = $port
allow_registration = true
yes_i_am_very_very_sure_i_want_an_open_registration_server_prone_to_abuse = true
allow_federation = false
trusted_servers = []
grant_admin_to_first_user = false
create_admin_room = false
new_user_displayname_suffix = ""
startup_netburst = false
log = "warn"
log_colors = false
EOF

# In a session of its own: Ctrl-C reaches this script, which stops the relay; the relay
# itself would open its admin console on the terminal.
setsid "$binary" -c "$dir/tuwunel.toml" </dev/null &
pid=$!
echo "$pid" > "$dir/relay.pid"
stop() {
  kill -TERM "$pid" 2>/dev/null || true
  wait "$pid" 2>/dev/null || true
  rm -f "$dir/relay.pid"
  echo "local relay stopped"
}
trap 'stop; exit 0' INT TERM HUP
trap 'rm -f "$dir/relay.pid"' EXIT

url="http://127.0.0.1:$port"
for _ in $(seq 1 240); do
  if curl -fsS -o /dev/null "$url/_matrix/client/versions" 2>/dev/null; then
    echo "local relay ready: $url (Tuwunel $("$binary" --version | awk '{print $2}'), data in $dir). Ctrl-C stops it."
    wait "$pid"
    exit $?
  fi
  kill -0 "$pid" 2>/dev/null || { echo "the relay did not start (is port $port in use?)" >&2; exit 1; }
  sleep 0.25
done
echo "the relay did not answer on $url" >&2
stop
exit 1
