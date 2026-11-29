#!/usr/bin/env bash
# Starts the pinned local relay by hand, for trying the agent-inbox program with
# synthetic accounts. It is the same Tuwunel release the tests use, installed and
# checksum-verified by scripts/test-relay.sh.
#
#   scripts/dev-relay.sh [--port <n>] [--name <name>]   runs the relay in the foreground;
#                                                       Ctrl-C stops it
#   scripts/dev-relay.sh [--name <name>] reset          deletes its accounts and data
#
# It listens on 127.0.0.1 only (port 8008 unless --port is given). Federation is off.
# Anyone on this machine who can reach 127.0.0.1 can register an account on it: open
# registration is a property of this local pilot relay, not a recommendation for any
# other relay.
#
# Its data is kept in .relay/dev/<name>/ in the project folder (name "default" unless
# --name is given; the tests use names of their own). Only directories this script
# made are used or deleted. It refuses any path on the way that is a link or not
# yours. It refuses a <name> directory that it did not create (no marker it made
# there) and writes nothing to it. One lock per name, held by the running relay
# itself, keeps a start and a reset of the same name from overlapping. The ready line
# is printed only once the listener on 127.0.0.1:<port> is the relay this script
# started.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

usage() {
  echo "usage: scripts/dev-relay.sh [--port <1024-65535>] [--name <name>] | [--name <name>] reset" >&2
  exit 2
}
port=8008
name=default
reset=no
while [ $# -gt 0 ]; do
  case "$1" in
    --port)
      [ $# -ge 2 ] && [[ "$2" =~ ^[0-9]+$ ]] && [ "$2" -ge 1024 ] && [ "$2" -le 65535 ] || usage
      port="$2"; shift 2 ;;
    --name)
      [ $# -ge 2 ] && [[ "$2" =~ ^[a-z0-9][a-z0-9-]{0,39}$ ]] || usage
      name="$2"; shift 2 ;;
    reset) reset=yes; shift ;;
    *) usage ;;
  esac
done

fail() { echo "$*" >&2; exit 1; }
# The paths go into the relay's TOML configuration as they are: only characters that
# need no quoting there.
[[ "$PWD" =~ ^/[A-Za-z0-9/._-]+$ ]] || fail "the project path has characters this script does not put into a configuration: $PWD"

# A directory of this script's own: a real directory (not a link), yours, private.
# Made here if absent; an existing one is checked and never changed.
own_dir() {
  local d="$1"
  # Another start may make it at the same moment; what exists is checked below.
  if [ ! -e "$d" ] && [ ! -L "$d" ]; then
    mkdir -m 700 "$d" 2>/dev/null || [ -d "$d" ] || fail "cannot create $d"
  fi
  [ ! -L "$d" ] && [ -d "$d" ] || fail "$d is a link or not a directory; nothing done"
  [ "$(stat -c %u "$d")" = "$(id -u)" ] || fail "$d is not yours; nothing done"
  case "$(stat -c %a "$d")" in
    700) ;;
    *) fail "$d must be mode 700 (it is $(stat -c %a "$d")); nothing done" ;;
  esac
}

# A start first installs the pinned relay if it is not there yet, and refuses an install
# that is not safe to run (scripts/relay-pins.sh), before anything is made here.
if [ "$reset" = no ]; then
  scripts/test-relay.sh >/dev/null
fi
# shellcheck source=scripts/relay-pins.sh
source scripts/relay-pins.sh
binary="$PWD/$RELAY_BINARY"

root="$PWD/.relay/dev"
leaf="$root/$name"
marker="$leaf/.dev-relay"
lock="$root/$name.lock"

[ -e .relay ] || mkdir -m 700 .relay 2>/dev/null || [ -d .relay ] || fail "cannot create .relay"
[ ! -L .relay ] && [ -d .relay ] && [ "$(stat -c %u .relay)" = "$(id -u)" ] \
  || fail ".relay is a link, not a directory or not yours; nothing done"
# Nobody else may be able to replace what is checked below it. Its mode is not changed
# here: that is the owner's decision.
[ $(( 0$(stat -c %a .relay) & 022 )) = 0 ] \
  || fail ".relay can be written by group or others (mode $(stat -c %a .relay)); make it 700 or 755 first (chmod go-w .relay); nothing done"
own_dir "$root"
[ ! -L "$lock" ] || fail "$lock is a link; nothing done"
umask 077
exec 9>>"$lock"
[ "$(stat -c %u "$lock")" = "$(id -u)" ] && [ -f "$lock" ] || fail "$lock is not a file of yours; nothing done"

# The marker proves the directory was made by this script: it is created, exclusively,
# only in a directory this script has just made.
is_ours() {
  [ ! -L "$leaf" ] && [ -d "$leaf" ] && [ "$(stat -c %u "$leaf")" = "$(id -u)" ] \
    && [ ! -L "$marker" ] && [ -f "$marker" ]
}

if [ "$reset" = yes ]; then
  flock -n 9 || fail "the local relay '$name' is running; stop it first (Ctrl-C in its terminal)"
  if [ ! -e "$leaf" ] && [ ! -L "$leaf" ]; then
    echo "no local relay data for '$name'"
    exit 0
  fi
  is_ours || fail "$leaf was not made by this script; nothing deleted"
  rm -rf -- "$leaf"
  echo "local relay data deleted ($leaf)"
  exit 0
fi

flock -n 9 || fail "the local relay '$name' is already running"
if [ ! -e "$leaf" ] && [ ! -L "$leaf" ]; then
  mkdir -m 700 "$leaf" || fail "cannot create $leaf"
  ( set -C; : > "$marker" ) || fail "cannot mark $leaf"
fi
is_ours || fail "$leaf was not made by this script; nothing written to it"
own_dir "$leaf"

# The port must be free, and the listener found there later must be the relay started
# here: a process that already answers on it is never taken for the relay.
listeners() { ss -Hltnp "sport = :$port" 2>/dev/null; }
command -v ss >/dev/null || fail "ss (iproute2) is needed to check who listens on the port"
[ -z "$(ss -Hltn "sport = :$port")" ] || fail "port $port is already in use; choose another with --port"

config="$leaf/tuwunel.toml"
[ ! -L "$config" ] || fail "$config is a link; nothing written"
# The database directory handed to the relay: absent (the relay makes it) or a real
# directory of yours.
db="$leaf/db"
if [ -e "$db" ] || [ -L "$db" ]; then
  [ ! -L "$db" ] && [ -d "$db" ] && [ "$(stat -c %u "$db")" = "$(id -u)" ] \
    || fail "$db is a link, not a directory or not yours; nothing done"
fi
rm -f -- "$config"
( set -C; cat > "$config" ) <<EOF
[global]
server_name = "relay.test"
database_path = "$db"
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

# The known outbound features of the loopback relay are off (#54): federation above;
# room policy servers, which Tuwunel 2.x enforces by default and which would ask another
# server to sign events in a room that names one; and Sentry reporting, built in and off
# by default. This turns features off; it does not confine outbound connections
# (decision 001, section 5b).
[global.rooms.policy_server]
enable = false

[global.telemetry.sentry]
enable = false
EOF

# In a session of its own: Ctrl-C reaches this script, which stops the relay; the relay
# itself would open its admin console on the terminal. It inherits the lock (fd 9), so
# the name stays locked for as long as the relay runs, even if this script is killed.
# The binary is run as you: checked again (owner, modes up to .relay, its pinned
# SHA-256) immediately before it is started.
relay_check_install || fail "the relay is not installed"
# With an empty environment: Tuwunel reads TUWUNEL_*, CONDUWUIT_* and CONDUIT_* variables
# over its file (and a config file named by one of them), so an inherited variable could
# undo what the file above sets (#54). `env` replaces itself with the relay: $! is the
# relay's own pid.
setsid env -i "$binary" -c "$config" </dev/null &
pid=$!
stop() {
  kill -TERM "$pid" 2>/dev/null || true
  wait "$pid" 2>/dev/null || true
  echo "local relay stopped"
}
trap 'stop; exit 0' INT TERM HUP

url="http://127.0.0.1:$port"
for _ in $(seq 1 240); do
  kill -0 "$pid" 2>/dev/null || fail "the relay did not start (is port $port in use?)"
  # Ready only when the listener on 127.0.0.1:<port> belongs to the process started
  # here, and nothing else listens on that port.
  found="$(listeners)"
  if [ -n "$found" ] && ! grep -qv "pid=$pid," <<<"$found" \
     && grep -q "127.0.0.1:$port " <<<"$found" \
     && curl -fsS -o /dev/null "$url/_matrix/client/versions" 2>/dev/null; then
    echo "local relay ready: $url (Tuwunel $("$binary" --version | awk '{print $2}'), data in $leaf). Ctrl-C stops it."
    wait "$pid"
    exit $?
  fi
  if [ -n "$found" ] && grep -qv "pid=$pid," <<<"$found"; then
    stop >/dev/null
    fail "another process listens on port $port; the relay was stopped and nothing is ready"
  fi
  sleep 0.25
done
stop >/dev/null
fail "the relay did not answer on $url"
