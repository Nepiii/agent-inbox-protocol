#!/bin/sh
# The owner's root steps for the read-only review service (#156, merged as 8f9150d): install it,
# check it, and, on any failure, take back exactly what this script changed. Run as root,
# downloaded by its own pinned SHA-256 (the owner's paste does that), as:
#
#   sh review-service-root.sh install && sh review-service-root.sh check \
#       || sh review-service-root.sh rollback
#
# so that a failed install (after a partial change) or a failed check is followed by rollback.
#
# install, in order, stopping at the first failure with one line "review-service: stopped: ...":
#  1. Root only; one run at a time (a lock in its own root-only folder, also held by check and
#     rollback). No record of an earlier run.
#  2. The launcher the service imports, /usr/local/bin/aip-gh-review, is a regular file,
#     root:root 755, with its reviewed SHA-256.
#  3. The baseline, as systemd resolves it: each unit either not found or loaded from exactly its
#     file in /etc/systemd/system, with no drop-in of any kind (systemd's own DropInPaths, which
#     include global type drop-ins); the socket disabled or enabled, the service static; each
#     inactive or active, and the service never active without the socket. Anything else stops
#     before any change. /run/aip-github, if present, is a real root:root 755 folder.
#  4. Each target file is absent (it will be added) or already the pinned bytes, root:root and
#     the pinned mode (adopted; never rewritten). Anything else stops before any change.
#  5. The three files come from the merged commit over HTTPS only, redirects included, with no
#     .curlrc, into a private folder of this run (removed on every exit), each against its pin.
#  6. Every change is written to the record before it is made: each file is placed under a new
#     name and linked into place (a link never replaces an existing file); systemd is reloaded,
#     and the effective configuration is checked before anything starts: the unit sources and
#     no drop-ins again, and the service's and socket's settings that keep it read-only and
#     reachable only by comms. Then the socket is enabled (if it was not) and started (if it was
#     not), and must be active, /run/aip-github a real root:root 755 folder and the socket
#     root:comms 660.
#
# check is the functional test, run after install: the socket's identity again; GitHub's limit
# for reads without a token (60 an hour for the machine, shared with anything else reading
# that way) must leave room for its two reads, or it says so and waits for GitHub's reset (at
# most an hour), since the paste rolls back on any failure; then, as comms
# through the socket, pr and checks on fixed public targets, and a well-formed post that the
# service's read-only policy must refuse; each reply judged exactly, and each request's own audit
# line (bound to the client's PID, read after a journal cursor taken first) judged exactly. Its
# 'checks' target is a merge commit with no commit statuses: a transport check. Functional
# acceptance on a reviewed pull request head waits for the launcher's fix for statuses posted by
# a GitHub App (the combined status answer gives no creator for them), and its new digest here.
#
# rollback undoes, in reverse, only what the record says this run did, and only when the state
# is provably this run's: it stops the service only if it was inactive before the session and
# the socket only if this run started it, disables the socket only if this run enabled it, and
# removes a file only if this run added it and it still has the pinned bytes, owner and mode.
# When something cannot be proved, it stops and keeps the record. Without a record, it changes
# nothing.
set -u
umask 022

# What a test copy may rewrite (scripts/review-service-root-test.py); nothing else does.
OWNER='root'
GROUP='root'
BUILDER='comms'
LAUNCHER='/usr/local/bin/aip-gh-review'
SVC='/usr/local/bin/aip-gh-review-service'
UNITS='/etc/systemd/system'
RUN_DIR='/run/aip-github'
RECORD_DIR='/var/lib/aip-review-service-root'
WORK_PARENT='/root'

C='8f9150dca75c6fd68cc07d0f3e83f4c7bab169a0'
BASE="https://raw.githubusercontent.com/Nepiii/agent-inbox-protocol/$C"
LAUNCHER_SHA='ffbe34a6aebf3fb121a6ac4616913968708bc90c2bb6dfd0b3747fc7b75e3b36'
SVC_SHA='ab44383b9ba5fc9abe0ea0b34fdffe468f193205b41c26ad99c42e175b343bf7'
SOCKET_SHA='501916b0468ae7f15e1d03786db3c07f196e4481471cf234ea542e86a574d2ef'
SERVICE_SHA='7425674d75f40df76f9a0cd0f1414ffbbedca771c0e491e74b7bbf9af88ff32c'
CHECK_PR='240'
CHECK_SHA='5d309d2df0cb7f322ccea40cf78898752c551d2f'
CHECKS_SHA='0fbbc99f6cadadc34e4ac271a589c3855e00ca85'
CHECK_ROW='qitem-review-service-root-check'
READ_ONLY='this service only reads (pr, checks); posting a status is not supported'

SOCK="$RUN_DIR/review.sock"
RECORD="$RECORD_DIR/record"
SOCKET_UNIT="$UNITS/aip-gh-review.socket"
SERVICE_UNIT="$UNITS/aip-gh-review.service"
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

# exact <path> <sha256> <mode>: a regular file, not a link, owned as expected, with that mode
# and those bytes.
exact() {
    [ -f "$1" ] && [ ! -L "$1" ] \
        && [ "$(stat -c '%U:%G %a' "$1")" = "$OWNER:$GROUP $3" ] \
        && [ "$(sha_of "$1")" = "$2" ]
}

prop() {
    systemctl show -p "$2" --value "$1" 2>/dev/null
}

note() {
    printf '%s\n' "$1" >> "$RECORD" || stop "could not write the record; nothing more was changed"
}

recorded() {
    [ -f "$RECORD" ] && grep -qx "$1" "$RECORD"
}

as_root_with_lock() {
    [ "$(id -u)" = 0 ] || stop "run it as root"
    if [ -e "$RECORD_DIR" ] || [ -L "$RECORD_DIR" ]; then
        if ! { [ -d "$RECORD_DIR" ] && [ ! -L "$RECORD_DIR" ] \
            && [ "$(stat -c '%U:%G %a' "$RECORD_DIR")" = "$OWNER:$GROUP 700" ]; }; then
            stop "$RECORD_DIR is not a $OWNER:$GROUP 700 folder"
        fi
    else
        mkdir -m 700 "$RECORD_DIR" || stop "could not make $RECORD_DIR"
    fi
    exec 9>>"$RECORD_DIR/lock" || stop "could not open the lock"
    flock -n 9 || stop "another run of this script holds the lock"
}

run_dir_ok() {
    [ -d "$RUN_DIR" ] && [ ! -L "$RUN_DIR" ] \
        && [ "$(stat -c '%U:%G %a' "$RUN_DIR")" = "$OWNER:$GROUP 755" ]
}

socket_ok() {
    run_dir_ok && [ -S "$SOCK" ] && [ ! -L "$SOCK" ] \
        && [ "$(stat -c '%U:%G %a' "$SOCK")" = "$OWNER:$BUILDER 660" ]
}

# sources_ok <when>: each unit loaded from exactly its file here, with no drop-in at all.
sources_ok() {
    for unit in aip-gh-review.socket aip-gh-review.service; do
        [ "$(prop "$unit" FragmentPath)" = "$UNITS/$unit" ] \
            || stop "$unit is not loaded from $UNITS/$unit ($1)"
        [ -z "$(prop "$unit" DropInPaths)" ] \
            || stop "$unit has drop-ins: $(prop "$unit" DropInPaths) ($1)"
        [ -z "$(prop "$unit" SourcePath)" ] \
            || stop "$unit is generated from $(prop "$unit" SourcePath) ($1)"
    done
}

# effective_ok: the settings that keep the service read-only and the socket for comms only.
effective_ok() {
    sources_ok 'after reloading'
    for want in DynamicUser=yes NoNewPrivileges=yes PrivateTmp=yes ProtectSystem=strict \
        ProtectHome=yes; do
        [ "$(prop aip-gh-review.service "${want%%=*}")" = "${want#*=}" ] \
            || stop "the service's effective $want is not set"
    done
    case "$(prop aip-gh-review.service ExecStart)" in
        *"path=$SVC ; argv[]=$SVC ;"*) ;;
        *) stop "the service does not start exactly $SVC" ;;
    esac
    [ "$(prop aip-gh-review.socket Listen)" = "$SOCK (Stream)" ] \
        || stop "the socket does not listen on exactly $SOCK"
    if ! { [ "$(prop aip-gh-review.socket SocketGroup)" = "$BUILDER" ] \
        && [ "$(prop aip-gh-review.socket SocketMode)" = 0660 ] \
        && [ "$(prop aip-gh-review.socket Accept)" = no ]; }; then
        stop "the socket's group, mode or accept setting is not as reviewed"
    fi
}

# plan <path> <sha256> <mode>: "add" when absent, "adopt" when already exact; stops otherwise.
plan() {
    if [ ! -e "$1" ] && [ ! -L "$1" ]; then
        echo add
    elif exact "$1" "$2" "$3"; then
        echo adopt
    else
        stop "$1 exists and is not the pinned file ($OWNER:$GROUP $3, its SHA-256); nothing was changed"
    fi
}

# place <source> <path> <mode>: a new file under a temporary name, then linked into place (a
# link never replaces an existing file).
place() {
    tmp="$2.aip-new.$$"
    if [ -e "$tmp" ] || [ -L "$tmp" ]; then
        stop "$tmp exists"
    fi
    install -o "$OWNER" -g "$GROUP" -m "$3" "$1" "$tmp" || stop "could not write $tmp"
    if ! ln "$tmp" "$2"; then
        rm -f "$tmp"
        stop "$2 appeared before it could be placed"
    fi
    rm -f "$tmp" || stop "could not remove $tmp"
}

install_cmd() {
    as_root_with_lock
    [ ! -e "$RECORD" ] || stop "$RECORD exists from an earlier run: run rollback first"
    exact "$LAUNCHER" "$LAUNCHER_SHA" 755 \
        || stop "$LAUNCHER is not the reviewed launcher ($OWNER:$GROUP 755, its SHA-256)"
    sock_files=$(prop aip-gh-review.socket UnitFileState)
    sock_active=$(prop aip-gh-review.socket ActiveState)
    svc_files=$(prop aip-gh-review.service UnitFileState)
    svc_active=$(prop aip-gh-review.service ActiveState)
    case "$sock_files/$svc_files" in
        / | disabled/static | enabled/static) ;;
        *) stop "unsupported unit file states: socket '$sock_files', service '$svc_files'" ;;
    esac
    case "$sock_active/$svc_active" in
        inactive/inactive | active/inactive | active/active) ;;
        *) stop "unsupported states: socket $sock_active, service $svc_active" ;;
    esac
    if [ -n "$sock_files" ]; then
        sources_ok 'before any change'
    fi
    for unit in aip-gh-review.socket aip-gh-review.service; do
        [ -z "$(prop "$unit" DropInPaths)" ] \
            || stop "$unit has drop-ins: $(prop "$unit" DropInPaths)"
    done
    if [ -e "$RUN_DIR" ] || [ -L "$RUN_DIR" ]; then
        run_dir_ok || stop "$RUN_DIR is not a real $OWNER:$GROUP 755 folder"
    fi
    p_svc=$(plan "$SVC" "$SVC_SHA" 755) || exit 1
    p_socket=$(plan "$SOCKET_UNIT" "$SOCKET_SHA" 644) || exit 1
    p_service=$(plan "$SERVICE_UNIT" "$SERVICE_SHA" 644) || exit 1

    work=$(mktemp -d "$WORK_PARENT/aip-review-svc.XXXXXX") || stop "could not make a private folder"
    for item in "svc.py scripts/aip-gh-review-service.py $SVC_SHA" \
        "socket scripts/systemd/aip-gh-review.socket $SOCKET_SHA" \
        "service scripts/systemd/aip-gh-review.service $SERVICE_SHA"; do
        # shellcheck disable=SC2086
        set -- $item
        curl -q --proto =https --proto-redir =https --tlsv1.2 -fsSL -o "$work/$1" "$BASE/$2" \
            || stop "could not download $2; nothing was changed"
        [ "$(sha_of "$work/$1")" = "$3" ] || stop "$2 does not match its pin; nothing was changed"
        printf 'downloaded: %s ok\n' "$2"
    done

    note "baseline socket=${sock_files:-none}/$sock_active service=${svc_files:-none}/$svc_active"
    for item in "$p_svc svc.py $SVC 755" "$p_socket socket $SOCKET_UNIT 644" \
        "$p_service service $SERVICE_UNIT 644"; do
        # shellcheck disable=SC2086
        set -- $item
        if [ "$1" = add ]; then
            note "adding $3"
            place "$work/$2" "$3" "$4"
        fi
    done
    for item in "$SVC $SVC_SHA 755" "$SOCKET_UNIT $SOCKET_SHA 644" \
        "$SERVICE_UNIT $SERVICE_SHA 644"; do
        # shellcheck disable=SC2086
        set -- $item
        exact "$1" "$2" "$3" || stop "$1 is not the pinned file after placing it"
        printf 'in place: %s ok\n' "$1"
    done
    note "reloading"
    systemctl daemon-reload || stop "systemctl daemon-reload failed"
    effective_ok
    echo 'effective configuration: ok'
    if [ "$sock_files" != enabled ]; then
        note "enabling the socket"
        systemctl enable aip-gh-review.socket || stop "could not enable the socket"
    fi
    if [ "$sock_active" != active ]; then
        note "starting the socket"
        systemctl start aip-gh-review.socket || stop "could not start the socket"
    fi
    [ "$(prop aip-gh-review.socket ActiveState)" = active ] || stop "the socket is not active"
    socket_ok || stop "$RUN_DIR or $SOCK is not as reviewed"
    note "installed"
    printf 'installed: socket active, %s %s:%s 660\n' "$SOCK" "$OWNER" "$BUILDER"
}

CLIENT='
import json, os, socket, sys
s = socket.socket(socket.AF_UNIX)
s.settimeout(30)
s.connect(sys.argv[1])
s.sendall((json.dumps({"argv": sys.argv[2:]}) + "\n").encode())
print(os.getpid(), s.makefile().readline().strip())
'

# Judges the three replies (file argv[1], "<pid> <json>" per line, in order pr, checks, post)
# and the journal after the cursor (file argv[2]): each reply exactly, and each request's own
# audit line (matched by its client's PID) exactly.
JUDGE='
import json, sys
replies, journal = sys.argv[1], sys.argv[2]
uid, pr, sha, checks_sha = int(sys.argv[3]), sys.argv[4], sys.argv[5], sys.argv[6]
row, read_only = sys.argv[7], sys.argv[8]
lines = open(replies).read().splitlines()
audits = []
for line in open(journal):
    head, _, body = line.strip().partition(": ")
    if head == "aip-gh-review-service":
        try:
            audits.append(json.loads(body))
        except ValueError:
            pass
expected = [
    ("pr", [pr], "done",
     lambda r: r.get("number") == int(pr) and r.get("head_sha") == sha),
    ("checks", [checks_sha], "done",
     lambda r: r.get("sha") == checks_sha and isinstance(r.get("check_runs"), list)
     and len(r["check_runs"]) > 0),
    ("post", [pr, sha, "pending", row], "refused: " + read_only,
     lambda r: r == {"refused": read_only}),
]
ok = len(lines) == 3
for i, (op, args, outcome, good) in enumerate(expected):
    try:
        pid, _, body = lines[i].partition(" ")
        pid, reply = int(pid), json.loads(body)
    except (IndexError, ValueError):
        print(op + ": FAILED (no reply)")
        ok = False
        continue
    mine = [a for a in audits if isinstance(a, dict) and a.get("pid") == pid]
    reply_ok = isinstance(reply, dict) and good(reply)
    audit_ok = len(mine) == 1 and mine[0] == {"pid": pid, "uid": uid, "op": op, "args": args,
                                              "outcome": outcome}
    print("%s: reply %s, audit %s" % (op, "ok" if reply_ok else "FAILED",
                                       "ok" if audit_ok else "FAILED"))
    ok = ok and reply_ok and audit_ok
sys.exit(0 if ok else 1)
'

ask() {
    runuser -u "$BUILDER" -- python3 -I -c "$CLIENT" "$SOCK" "$@"
}

# Prints "<remaining> <seconds until reset>" for GitHub's reads without a token (asking does not
# count against the limit).
RATE='
import json, sys, time
core = json.load(sys.stdin)["resources"]["core"]
print(int(core["remaining"]), max(0, int(core["reset"] - time.time()) + 2))
'

room_to_read() {
    rate=$(curl -q --proto =https --proto-redir =https --tlsv1.2 -fsS \
        https://api.github.com/rate_limit | python3 -I -c "$RATE") \
        || stop "could not read GitHub's limit for reads without a token; run check again later"
    left=${rate%% *}
    wait_s=${rate##* }
    if [ "$left" -lt 3 ]; then
        [ "$wait_s" -le 3700 ] || stop "GitHub's limit answer is not as expected (reset in $wait_s s)"
        printf 'waiting %s seconds: GitHub allows this machine %s more reads until then\n' \
            "$wait_s" "$left"
        sleep "$wait_s"
    fi
}

check_cmd() {
    as_root_with_lock
    recorded installed || stop "no completed install is recorded"
    [ "$(prop aip-gh-review.socket ActiveState)" = active ] || stop "the socket is not active"
    socket_ok || stop "$RUN_DIR or $SOCK is not as reviewed"
    sources_ok 'at check'
    uid=$(id -u "$BUILDER") || stop "there is no $BUILDER account"
    room_to_read
    work=$(mktemp -d "$WORK_PARENT/aip-review-svc.XXXXXX") || stop "could not make a private folder"
    cursor=$(journalctl -u aip-gh-review.service -n 1 --show-cursor -o cat --no-pager 2>/dev/null \
        | sed -n 's/^-- cursor: //p')
    {
        ask pr "$CHECK_PR"
        ask checks "$CHECKS_SHA"
        ask post "$CHECK_PR" "$CHECK_SHA" pending "$CHECK_ROW"
    } > "$work/replies" 2>/dev/null
    sleep 1
    if [ -n "$cursor" ]; then
        journalctl -u aip-gh-review.service --after-cursor "$cursor" -o cat --no-pager \
            > "$work/journal"
    else
        journalctl -u aip-gh-review.service -o cat --no-pager > "$work/journal"
    fi
    if python3 -I -c "$JUDGE" "$work/replies" "$work/journal" "$uid" "$CHECK_PR" "$CHECK_SHA" \
        "$CHECKS_SHA" "$CHECK_ROW" "$READ_ONLY"; then
        note "checked"
        echo 'check: all ok'
    else
        stop "check failed: run rollback"
    fi
}

rollback_cmd() {
    as_root_with_lock
    if [ ! -f "$RECORD" ]; then
        echo 'rollback: no record of an install: nothing was changed'
        return 0
    fi
    baseline=$(sed -n 's/^baseline //p' "$RECORD")
    if [ -z "$baseline" ]; then
        rm -f "$RECORD" || stop "could not remove $RECORD"
        echo 'rollback: the record shows no change: nothing was changed'
        return 0
    fi
    svc_before=${baseline##*/}
    if recorded 'starting the socket'; then
        systemctl stop aip-gh-review.socket || stop "could not stop the socket; the record is kept"
    fi
    if [ "$svc_before" = inactive ]; then
        systemctl stop aip-gh-review.service \
            || stop "could not stop the service; the record is kept"
    fi
    for unit in aip-gh-review.socket aip-gh-review.service; do
        state=$(prop "$unit" ActiveState)
        if [ "$unit" = aip-gh-review.service ] && [ "$svc_before" = active ]; then
            printf 'kept: %s (%s, active before)\n' "$unit" "$state"
        elif [ "$unit" = aip-gh-review.socket ] && ! recorded 'starting the socket'; then
            printf 'kept: %s (%s, not started by this run)\n' "$unit" "$state"
        else
            case "$state" in
                inactive | failed | '') printf 'stopped: %s\n' "$unit" ;;
                *) stop "$unit is still $state; the record is kept" ;;
            esac
        fi
    done
    if recorded 'enabling the socket'; then
        systemctl disable aip-gh-review.socket \
            || stop "could not disable the socket; the record is kept"
        echo 'undone: enabling the socket'
    fi
    for item in "$SERVICE_UNIT $SERVICE_SHA 644" "$SOCKET_UNIT $SOCKET_SHA 644" \
        "$SVC $SVC_SHA 755"; do
        # shellcheck disable=SC2086
        set -- $item
        recorded "adding $1" || continue
        if [ ! -e "$1" ] && [ ! -L "$1" ]; then
            printf 'absent: %s\n' "$1"
        elif exact "$1" "$2" "$3"; then
            rm -f "$1" || stop "could not remove $1; the record is kept"
            printf 'removed: %s\n' "$1"
        else
            stop "$1 is no longer the file this run added; it is kept, and so is the record"
        fi
    done
    if recorded 'reloading'; then
        systemctl daemon-reload || stop "systemctl daemon-reload failed; the record is kept"
    fi
    rm -f "$RECORD" || stop "could not remove $RECORD"
    echo 'rollback: done'
}

case "${1-}:$#" in
    install:1) install_cmd ;;
    check:1) check_cmd ;;
    rollback:1) rollback_cmd ;;
    *) stop "usage: sh review-service-root.sh install | check | rollback" ;;
esac
