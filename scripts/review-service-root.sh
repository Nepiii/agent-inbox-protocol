#!/bin/sh
# The owner's root steps for the read-only review service (#156, merged as 8f9150d): install it,
# check that it really serves the two reads, and, if needed, take back exactly what this script
# changed. Run as root, downloaded by its own pinned SHA-256 (the owner's paste does that):
#
#   sh review-service-root.sh install    preflight, then install and start the socket
#   sh review-service-root.sh check      pr and checks as comms through the socket, a post
#                                        refused, and the three audit lines in the journal
#   sh review-service-root.sh rollback   stop the service and socket; undo only what install
#                                        recorded doing (files it added, enabling it did)
#
# install, in order, stopping at the first failure with one line "review-service: stopped: ...":
#  1. Root only. The launcher the service imports, /usr/local/bin/aip-gh-review, must be a
#     regular file owned by root:root, mode 755, with its reviewed SHA-256.
#  2. No other definition of the units: no drop-in folders and no copies of aip-gh-review.socket
#     or .service under /run/systemd/system, /usr/lib/systemd/system or /lib/systemd/system.
#  3. Each of the three target files is either absent (it will be added) or already exactly the
#     pinned bytes, root:root and the pinned mode (it is adopted, never rewritten); anything else
#     stops, and nothing is overwritten.
#  4. The three files are downloaded into a private folder of this run (removed on every exit),
#     over HTTPS only, redirects included, with no .curlrc, and checked against their pins.
#  5. The record of what this run does is /var/lib/aip-review-service-root/record (root, 700);
#     an earlier record stops install (run rollback, or remove it once you know why it is there).
#  6. Absent files are installed; systemd is reloaded; the socket is enabled and started; the
#     socket must be active and /run/aip-github/review.sock root:comms 660 in a root:root 755
#     folder.
# check exits 0 only if every one of its lines says ok. rollback undoes only what the record says
# install did: it stops the socket and the service (and checks both are inactive) only if install
# started the socket, disables it only if install enabled it, and removes only the files install
# added. Without a record it changes nothing.
set -u
umask 022

C='8f9150dca75c6fd68cc07d0f3e83f4c7bab169a0'
BASE="https://raw.githubusercontent.com/Nepiii/agent-inbox-protocol/$C"
LAUNCHER='/usr/local/bin/aip-gh-review'
LAUNCHER_SHA='ffbe34a6aebf3fb121a6ac4616913968708bc90c2bb6dfd0b3747fc7b75e3b36'
SVC='/usr/local/bin/aip-gh-review-service'
SVC_SHA='ab44383b9ba5fc9abe0ea0b34fdffe468f193205b41c26ad99c42e175b343bf7'
UNITS='/etc/systemd/system'
SOCKET_SHA='501916b0468ae7f15e1d03786db3c07f196e4481471cf234ea542e86a574d2ef'
SERVICE_SHA='7425674d75f40df76f9a0cd0f1414ffbbedca771c0e491e74b7bbf9af88ff32c'
SOCK='/run/aip-github/review.sock'
RECORD_DIR='/var/lib/aip-review-service-root'
RECORD="$RECORD_DIR/record"
# Fixed public targets for the functional check: a merged pull request and its head, and that
# pull request's merge commit on main, which has check runs and no commit statuses (the
# launcher's checks refuses a status without a creator, which is how GitHub returns a status a
# GitHub App posted; build-protocol and review-security have that finding).
CHECK_PR='240'
CHECK_SHA='5d309d2df0cb7f322ccea40cf78898752c551d2f'
CHECKS_SHA='0fbbc99f6cadadc34e4ac271a589c3855e00ca85'
work=''

stop() {
    printf 'review-service: stopped: %s\n' "$1" >&2
    exit 1
}

cleanup() {
    if [ -n "$work" ] && [ -d "$work" ]; then
        rm -rf "$work"
    fi
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM

sha_of() {
    sha256sum "$1" | cut -d ' ' -f 1
}

# exact <path> <sha256> <mode>: 0 when the path is a regular file, not a link, root:root, with
# that mode and those bytes.
exact() {
    [ -f "$1" ] && [ ! -L "$1" ] \
        && [ "$(stat -c '%U:%G %a' "$1")" = "root:root $3" ] \
        && [ "$(sha_of "$1")" = "$2" ]
}

note() {
    printf '%s\n' "$1" >> "$RECORD" || stop "could not write the record"
}

preflight() {
    [ "$(id -u)" = 0 ] || stop "run it as root"
    exact "$LAUNCHER" "$LAUNCHER_SHA" 755 \
        || stop "$LAUNCHER is not the reviewed launcher (root:root 755, its SHA-256)"
    for unit in aip-gh-review.socket aip-gh-review.service; do
        for other in "$UNITS/$unit.d" "/run/systemd/system/$unit" "/run/systemd/system/$unit.d" \
            "/usr/lib/systemd/system/$unit" "/lib/systemd/system/$unit"; do
            if [ -e "$other" ] || [ -L "$other" ]; then
                stop "$other exists: another definition of $unit; nothing was changed"
            fi
        done
    done
}

# plan <path> <sha256> <mode>: prints "add" when absent, "adopt" when already exact; stops
# otherwise.
plan() {
    if [ ! -e "$1" ] && [ ! -L "$1" ]; then
        echo add
    elif exact "$1" "$2" "$3"; then
        echo adopt
    else
        stop "$1 exists and is not the pinned file (root:root $3, its SHA-256); nothing was changed"
    fi
}

install_cmd() {
    preflight
    if [ -e "$RECORD" ]; then
        stop "$RECORD exists from an earlier run: run rollback, or remove it once you know why"
    fi
    p_svc=$(plan "$SVC" "$SVC_SHA" 755) || exit 1
    p_socket=$(plan "$UNITS/aip-gh-review.socket" "$SOCKET_SHA" 644) || exit 1
    p_service=$(plan "$UNITS/aip-gh-review.service" "$SERVICE_SHA" 644) || exit 1
    was_enabled=$(systemctl is-enabled aip-gh-review.socket 2>/dev/null)
    was_active=$(systemctl is-active aip-gh-review.socket 2>/dev/null)

    work=$(mktemp -d /root/aip-review-svc.XXXXXX) || stop "could not make a private folder"
    for pair in "svc.py scripts/aip-gh-review-service.py $SVC_SHA" \
        "socket scripts/systemd/aip-gh-review.socket $SOCKET_SHA" \
        "service scripts/systemd/aip-gh-review.service $SERVICE_SHA"; do
        # shellcheck disable=SC2086
        set -- $pair
        curl -q --proto =https --proto-redir =https --tlsv1.2 -fsSL -o "$work/$1" "$BASE/$2" \
            || stop "could not download $2"
        [ "$(sha_of "$work/$1")" = "$3" ] || stop "$2 does not match its pinned SHA-256"
        printf 'downloaded: %s ok\n' "$2"
    done

    if [ -e "$RECORD_DIR" ] || [ -L "$RECORD_DIR" ]; then
        [ -d "$RECORD_DIR" ] && [ ! -L "$RECORD_DIR" ] \
            && [ "$(stat -c '%U:%G %a' "$RECORD_DIR")" = "root:root 700" ] \
            || stop "$RECORD_DIR exists and is not a root:root 700 folder"
    else
        mkdir -m 700 "$RECORD_DIR" || stop "could not make $RECORD_DIR"
    fi
    note "begun $(date -u +%Y-%m-%dT%H:%M:%SZ) socket-was enabled=${was_enabled:-none} active=${was_active:-none}"
    if [ "$p_svc" = add ]; then
        install -o root -g root -m 0755 "$work/svc.py" "$SVC" || stop "could not install $SVC"
        note "added $SVC"
    fi
    if [ "$p_socket" = add ]; then
        install -o root -g root -m 0644 "$work/socket" "$UNITS/aip-gh-review.socket" \
            || stop "could not install the socket unit"
        note "added $UNITS/aip-gh-review.socket"
    fi
    if [ "$p_service" = add ]; then
        install -o root -g root -m 0644 "$work/service" "$UNITS/aip-gh-review.service" \
            || stop "could not install the service unit"
        note "added $UNITS/aip-gh-review.service"
    fi
    for f in "$SVC $SVC_SHA 755" "$UNITS/aip-gh-review.socket $SOCKET_SHA 644" \
        "$UNITS/aip-gh-review.service $SERVICE_SHA 644"; do
        # shellcheck disable=SC2086
        set -- $f
        exact "$1" "$2" "$3" || stop "$1 is not the pinned file after installing"
        printf 'in place: %s ok\n' "$1"
    done
    systemctl daemon-reload || stop "systemctl daemon-reload failed"
    if [ "$was_enabled" != enabled ]; then
        note "enabled the socket"
    fi
    if [ "$was_active" != active ]; then
        note "started the socket"
    fi
    systemctl enable --now aip-gh-review.socket || stop "could not enable and start the socket"
    [ "$(systemctl is-active aip-gh-review.socket)" = active ] || stop "the socket is not active"
    [ "$(stat -c '%U:%G %a' /run/aip-github)" = "root:root 755" ] \
        || stop "/run/aip-github is not root:root 755"
    [ -S "$SOCK" ] && [ "$(stat -c '%U:%G %a' "$SOCK")" = "root:comms 660" ] \
        || stop "$SOCK is not a socket owned root:comms 660"
    note "done"
    printf 'installed: socket active, %s root:comms 660\n' "$SOCK"
    printf 'next: sh %s check\n' "$0"
}

CLIENT='
import json, socket, sys
s = socket.socket(socket.AF_UNIX)
s.settimeout(30)
s.connect(sys.argv[1])
s.sendall((json.dumps({"argv": sys.argv[2:]}) + "\n").encode())
print(s.makefile().readline().strip())
'

# The verdict of one reply, as one line: "<what>: ok" or "<what>: FAILED".
VERDICT='
import json, sys
what, pr, sha, checks_sha = sys.argv[1], int(sys.argv[2]), sys.argv[3], sys.argv[4]
try:
    r = json.loads(sys.stdin.read())
except ValueError:
    r = None
ok = isinstance(r, dict) and (
    (what == "pr" and r.get("number") == pr and r.get("head_sha") == sha)
    or (what == "checks" and r.get("sha") == checks_sha and isinstance(r.get("check_runs"), list)
        and len(r["check_runs"]) > 0)
    or (what == "post refused" and isinstance(r.get("refused"), str) and len(r) == 1))
print(what + (": ok" if ok else ": FAILED"))
sys.exit(0 if ok else 1)
'

# The journal since <time>: exactly the three expected audit lines from comms's UID.
AUDIT='
import json, sys
uid, pr, checks_sha = int(sys.argv[1]), sys.argv[2], sys.argv[3]
seen = []
for line in sys.stdin:
    head, _, body = line.strip().partition(": ")
    if head != "aip-gh-review-service":
        continue
    try:
        seen.append(json.loads(body))
    except ValueError:
        pass
def has(op, args, outcome):
    return any(a.get("uid") == uid and a.get("op") == op and a.get("args") == args
               and str(a.get("outcome", "")).startswith(outcome) for a in seen)
ok = (len(seen) == 3 and has("pr", [pr], "done") and has("checks", [checks_sha], "done")
      and any(a.get("uid") == uid and str(a.get("outcome", "")).startswith("refused") for a in seen))
print("audit lines: " + ("ok" if ok else "FAILED (%d lines)" % len(seen)))
sys.exit(0 if ok else 1)
'

ask() {
    runuser -u comms -- python3 -I -c "$CLIENT" "$SOCK" "$@"
}

check_cmd() {
    [ "$(id -u)" = 0 ] || stop "run it as root"
    [ "$(systemctl is-active aip-gh-review.socket)" = active ] || stop "the socket is not active"
    uid=$(id -u comms) || stop "there is no comms account"
    since=$(date -u '+%Y-%m-%d %H:%M:%S')
    sleep 1
    failed=0
    ask pr "$CHECK_PR" \
        | python3 -I -c "$VERDICT" pr "$CHECK_PR" "$CHECK_SHA" "$CHECKS_SHA" || failed=1
    ask checks "$CHECKS_SHA" \
        | python3 -I -c "$VERDICT" checks "$CHECK_PR" "$CHECK_SHA" "$CHECKS_SHA" || failed=1
    ask post "$CHECK_PR" "$CHECK_SHA" success row-0 \
        | python3 -I -c "$VERDICT" 'post refused' "$CHECK_PR" "$CHECK_SHA" "$CHECKS_SHA" || failed=1
    sleep 1
    journalctl -u aip-gh-review.service --since "$since" --utc -o cat --no-pager \
        | python3 -I -c "$AUDIT" "$uid" "$CHECK_PR" "$CHECKS_SHA" || failed=1
    if [ "$failed" = 0 ]; then
        echo 'check: all ok'
    else
        echo 'check: FAILED: run rollback'
        exit 1
    fi
}

rollback_cmd() {
    [ "$(id -u)" = 0 ] || stop "run it as root"
    if [ ! -f "$RECORD" ]; then
        echo 'rollback: no record of an install: nothing was changed'
        return 0
    fi
    if grep -qx 'started the socket' "$RECORD"; then
        systemctl stop aip-gh-review.socket aip-gh-review.service
        for unit in aip-gh-review.socket aip-gh-review.service; do
            state=$(systemctl is-active "$unit" 2>/dev/null)
            case "$state" in
                inactive | failed | unknown) printf 'stopped: %s (%s)\n' "$unit" "$state" ;;
                *) stop "$unit is still $state; nothing else was undone" ;;
            esac
        done
    fi
    if grep -qx 'enabled the socket' "$RECORD"; then
        systemctl disable aip-gh-review.socket || stop "could not disable the socket"
        echo 'undone: enabled the socket'
    fi
    for path in "$UNITS/aip-gh-review.service" "$UNITS/aip-gh-review.socket" "$SVC"; do
        if grep -qx "added $path" "$RECORD"; then
            rm -f "$path" || stop "could not remove $path"
            printf 'removed: %s\n' "$path"
        fi
    done
    systemctl daemon-reload || stop "systemctl daemon-reload failed"
    rm -f "$RECORD" || stop "could not remove $RECORD"
    rmdir "$RECORD_DIR" || stop "could not remove $RECORD_DIR"
    echo 'rollback: done'
}

case "${1-}:$#" in
    install:1) install_cmd ;;
    check:1) check_cmd ;;
    rollback:1) rollback_cmd ;;
    *) stop "usage: sh review-service-root.sh install | check | rollback" ;;
esac
