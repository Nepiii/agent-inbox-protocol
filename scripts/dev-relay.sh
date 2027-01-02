#!/usr/bin/env bash
# Starts the pinned local relay by hand, for trying the agent-inbox program with
# synthetic accounts. It is the same Tuwunel release the tests use, installed and
# checksum-verified by scripts/test-relay.sh.
#
#   scripts/dev-relay.sh [--port <n>] [--name <name>]   runs the relay in the foreground;
#                                                       Ctrl-C stops it
#   scripts/dev-relay.sh [--name <name>] reset          deletes its accounts and data
#
# The relay runs in a sandbox with no network (scripts/relay-sandbox.sh): it cannot
# connect anywhere, and listens only on a Unix socket in its own directory. A forwarder
# (scripts/relay-forward.py) offers that socket on 127.0.0.1 only (port 8008 unless
# --port is given), which is the address the agent uses. With --port 0 the forwarder takes
# a free port itself, and the ready line names it. Federation is off.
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
# is printed only once the listener on 127.0.0.1:<port> is the forwarder this script
# started, and the relay answers through it.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

usage() {
  echo "usage: scripts/dev-relay.sh [--port <0 | 1024-65535>] [--name <name>] | [--name <name>] reset" >&2
  exit 2
}
port=8008
name=default
reset=no
while [ $# -gt 0 ]; do
  case "$1" in
    --port)
      # 0, or 1024 to 65535 written plainly. The string is checked first (at most five
      # digits, no leading zero), so no comparison below ever sees a number too large for
      # the shell, and nothing malformed gets past this.
      if [ $# -lt 2 ] || ! [[ "$2" =~ ^(0|[1-9][0-9]{0,4})$ ]]; then usage; fi
      if [ "$2" -ne 0 ] && { [ "$2" -lt 1024 ] || [ "$2" -gt 65535 ]; }; then usage; fi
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
# What the check below saw, for the refusal: kinds of address and process numbers only, no
# program's name, command line or path.
what_listens() { # the lines of ss, the number of the forwarder started here
  local local_ users where pids pid who
  while read -r _ _ _ local_ _ users; do
    case "$local_" in
      "127.0.0.1:$port") where="127.0.0.1" ;;
      127.*) where="another loopback address" ;;
      "0.0.0.0:$port" | "*:$port" | "[::]:$port") where="every address" ;;
      *) where="another address" ;;
    esac
    pids="$(grep -oE 'pid=[0-9]+' <<<"$users" || true)"
    who=""
    for pid in ${pids//pid=/}; do
      if [ "$pid" = "$2" ]; then who="$who process $pid (the forwarder started here)"; else who="$who process $pid"; fi
    done
    echo "  seen: a listener on $where,${who:- no process shown}" >&2
  done <<<"$1"
}
command -v ss >/dev/null || fail "ss (iproute2) is needed to check who listens on the port"
# --port 0: the forwarder binds a free port itself and writes it to $portfile, which is
# read before the readiness checks below; nothing picks a port that another process could
# take first.
any_port=no
[ "$port" -eq 0 ] && any_port=yes
[ "$any_port" = yes ] || [ -z "$(ss -Hltn "sport = :$port")" ] || fail "port $port is already in use; choose another with --port"

config="$leaf/tuwunel.toml"
# The relay's socket. One left by an earlier run of this name (the name is locked, so
# that run has ended) is removed; anything else there is refused.
socket="$leaf/relay.sock"
if [ -e "$socket" ] || [ -L "$socket" ]; then
  [ -S "$socket" ] && [ ! -L "$socket" ] && [ "$(stat -c %u "$socket")" = "$(id -u)" ] \
    || fail "$socket is not a socket of yours; nothing done"
  rm -f -- "$socket"
fi
command -v python3 >/dev/null || fail "python3 is needed for the relay's forwarder"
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

# No TCP listener: a Unix socket in the relay's own directory only. The sandbox has no
# network, so a TCP listener there could not be reached anyway. The name is relative:
# the sandbox runs the relay in its directory, so a deep project folder cannot make the
# socket's path longer than a socket address allows.
[global.http.listen]
address = []
unix_socket_path = "relay.sock"
unix_socket_perms = 600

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
# In the sandbox (scripts/relay-sandbox.sh): no network, an empty environment (Tuwunel
# reads TUWUNEL_*, CONDUWUIT_* and CONDUIT_* variables over its file, #54), and nothing
# of the machine but what it needs to run. It ends with this script.
setsid scripts/relay-sandbox.sh "$leaf" "$binary" -c "$config" </dev/null &
pid=$!
fpid=
stop() {
  [ -z "$fpid" ] || kill -TERM "$fpid" 2>/dev/null || true
  kill -TERM "$pid" 2>/dev/null || true
  [ -z "$fpid" ] || wait "$fpid" 2>/dev/null || true
  wait "$pid" 2>/dev/null || true
  # The sandbox has ended, but the relay in it is killed by the kernel when the sandbox
  # ends (--die-with-parent) and can still be exiting, with the name's lock (fd 9).
  # Stopped means gone: this script lets go of its own copy of the lock, then waits
  # until the relay has let go of its copy too.
  exec 9>&-
  if ! flock -w 30 "$lock" true; then
    echo "the relay has not ended after 30 s; '$name' stays locked until it does" >&2
    return 1
  fi
  echo "local relay stopped"
}
trap 'stop && exit 0; exit 1' INT TERM HUP

for _ in $(seq 1 240); do
  kill -0 "$pid" 2>/dev/null || fail "the relay did not start"
  [ -S "$socket" ] && break
  sleep 0.25
done
[ -S "$socket" ] || { stop >/dev/null; fail "the relay did not open its socket"; }
# The relay's only way in from this machine: 127.0.0.1:<port>, nothing else. The
# forwarder does not hold the name's lock (fd 9 is closed for it), and it stops when this
# script is gone however it ended, as the relay's sandbox does (--die-with-parent): after
# an abrupt end, the name can be started or reset again once the relay has gone.
portfile="$leaf/forward.port"
rm -f "$portfile"
python3 -I scripts/relay-forward.py --listen "127.0.0.1:$port" --socket "$socket" --parent "$$" --port-file "$portfile" </dev/null 9>&- &
fpid=$!

url="http://127.0.0.1:$port"
for _ in $(seq 1 240); do
  kill -0 "$pid" 2>/dev/null || { stop >/dev/null; fail "the relay stopped"; }
  kill -0 "$fpid" 2>/dev/null || { stop >/dev/null; fail "the forwarder did not start (is port $port in use?)"; }
  # The forwarder writes the port it listens on once it listens; with --port 0 that is
  # how the port becomes known. Until then, nothing is probed.
  if [ "$any_port" = yes ]; then
    if [ ! -s "$portfile" ]; then sleep 0.25; continue; fi
    port="$(cat "$portfile")"
    [[ "$port" =~ ^[0-9]+$ ]] && [ "$port" -ge 1 ] && [ "$port" -le 65535 ] || { stop >/dev/null; fail "the forwarder reported no valid port"; }
    any_port=known
    url="http://127.0.0.1:$port"
  fi
  # Ready only when the listener on 127.0.0.1:<port> is the forwarder started here,
  # nothing else listens on that port, and the relay answers through it. Each probe is
  # limited (--max-time 5), so a connection that is accepted and never answered counts
  # as not ready yet instead of holding this loop. The loop makes at most 240 tries, so
  # it ends; that is a count, not a fixed time (240 probes that each time out take far
  # longer than 240 x 0.25 s).
  found="$(listeners)"
  if [ -n "$found" ] && ! grep -qv "pid=$fpid," <<<"$found" \
     && grep -q "127.0.0.1:$port " <<<"$found" \
     && curl -fsS --max-time 5 -o /dev/null "$url/_matrix/client/versions" 2>/dev/null; then
    echo "local relay ready: $url (Tuwunel $RELAY_VERSION in a sandbox without network, data in $leaf). Ctrl-C stops it."
    # Until either ends; then both are stopped.
    rc=0
    wait -n "$pid" "$fpid" || rc=$?
    stop >/dev/null
    exit "$rc"
  fi
  if [ -n "$found" ] && grep -qv "pid=$fpid," <<<"$found"; then
    stop >/dev/null
    what_listens "$found" "$fpid"
    fail "another process listens on port $port; the relay was stopped and nothing is ready"
  fi
  sleep 0.25
done
stop >/dev/null
fail "the relay did not answer on $url"
