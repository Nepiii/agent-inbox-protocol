#!/bin/sh
# The owner's root steps for the read-only review service (#156, merged as 8f9150d). Run as root,
# downloaded by its own pinned SHA-256 (the owner's paste checks that before running anything):
#
#   sh review-service-root.sh run        install, check, and on a failure of either, roll back
#                                        exactly what this run changed; one transaction
#   sh review-service-root.sh check      the functional check again, changing nothing
#   sh review-service-root.sh rollback   deliberate undo of a recorded install
#
# All three hold one lock (a regular file in the root-only record folder) for their whole run.
#
# run, in order, stopping at the first failure with one line "review-service: stopped: ...":
#  1. Root only; the lock; no record of an earlier run (an earlier record stops run before any
#     change, and run then never rolls anything back).
#  2. The launcher the service imports, /usr/local/bin/aip-gh-review, is a regular file,
#     root:root 755, with its reviewed SHA-256.
#  3. The baseline, as systemd resolves it (a systemd query that fails stops; it is never read as
#     "absent"): each unit either not found or loaded from exactly its file in
#     /etc/systemd/system, with no drop-in of any kind (systemd's own DropInPaths, which include
#     global type drop-ins); the socket disabled or enabled, the service static; each inactive or
#     active, and the service never active without the socket. /run/aip-github, if present, is a
#     real root:root 755 folder. Anything else stops before any change.
#  4. Each target is absent (it will be added) or already the pinned bytes, root:root and the
#     pinned mode (adopted; never rewritten). Anything else stops before any change.
#  5. The three files come from the merged commit over HTTPS only, redirects included, with no
#     .curlrc, into a private folder of this run (removed on every exit), each against its pin.
#  6. The record starts with this run's own identifier; every change is written to it before it
#     is made. A file is written to a new temporary file created exclusively beside its target
#     (its name recorded), linked to exactly the target name (never into a folder, never over an
#     existing file), its temporary name removed (on every exit), and then its identity recorded:
#     device, inode and change time to the nanosecond. systemd is reloaded and the effective configuration checked before anything starts:
#     the unit sources and no drop-ins again, and the settings that keep the service read-only
#     and the socket for comms only. Then the socket is enabled (if it was not) and started (if it
#     was not), and must be active, /run/aip-github a real root:root 755 folder and the socket
#     root:comms 660.
#  7. The functional check (below). If 6 or 7 fails, run rolls back the record it started, and
#     only that one.
#
# check: the socket's identity again; GitHub's limit for reads without a token (60 an hour for
# the machine, shared with anything else reading that way) must leave room for its reads, or it
# says so and waits for GitHub's reset (at most an hour); a cursor of the whole system journal is
# taken first (no cursor, no check); then, as comms through the socket, pr and checks on fixed
# public targets, and a well-formed post that the service's read-only policy must refuse; each
# reply judged exactly, and each request's own audit line (bound to the client's PID, read after
# that cursor; a failed read fails the check) judged exactly. Its 'checks' target is a merge
# commit with no commit statuses: a transport check only. Functional acceptance on a reviewed
# pull request head waits for the launcher's fix for statuses posted by a GitHub App (the
# combined status answer gives no creator for them), and its new digest here.
#
# rollback undoes, in reverse, only what the record says that run did, and only what is provably
# its own: it stops the socket only if the run started it and the service only if it was
# inactive before, disables the socket only if the run enabled it, and removes a file only if
# its recorded identity (device, inode, change time) still matches and it still has the pinned
# bytes, owner and mode. A file whose placement was begun but not recorded as finished, or that
# no longer matches, is left in place, with the record. Without a record, nothing.
set -u
umask 077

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
LOCK="$RECORD_DIR/lock"
SOCKET_UNIT="$UNITS/aip-gh-review.socket"
SERVICE_UNIT="$UNITS/aip-gh-review.service"
work=''
tmp=''

stop() {
    printf 'review-service: stopped: %s\n' "$1" >&2
    exit 1
}

cleanup() {
    if [ -n "$tmp" ] && [ -f "$tmp" ] && [ ! -L "$tmp" ]; then
        rm -f "$tmp"
    fi
    if [ -n "$work" ] && [ -d "$work" ]; then
        rm -rf "$work"
    fi
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM

sha_of() {
    sha256sum "$1" | cut -d ' ' -f 1
}

# identity: device, inode and the change time to the nanosecond (an inode number alone can be
# reused by a file made after ours was removed).
identity() {
    stat -c '%d:%i:%.9Z' "$1"
}

# exact <path> <sha256> <mode>: a regular file, not a link, owned as expected, with that mode
# and those bytes.
exact() {
    [ -f "$1" ] && [ ! -L "$1" ] \
        && [ "$(stat -c '%U:%G %a' "$1")" = "$OWNER:$GROUP $3" ] \
        && [ "$(sha_of "$1")" = "$2" ]
}

# prop <unit> <property>: systemd's value; a failed query stops (it is never read as empty).
prop() {
    systemctl show -p "$2" --value "$1" || stop "systemd did not answer for $1 $2"
}

note() {
    printf '%s\n' "$1" >> "$RECORD" || stop "could not write the record; nothing more was changed"
}

recorded() {
    grep -qx "$1" "$RECORD"
}

private_file() {
    [ -f "$1" ] && [ ! -L "$1" ] && [ "$(stat -c '%U:%G %a' "$1")" = "$OWNER:$GROUP 600" ]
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
    if [ -e "$LOCK" ] || [ -L "$LOCK" ]; then
        private_file "$LOCK" || stop "$LOCK is not a $OWNER:$GROUP 600 file"
    fi
    exec 9>>"$LOCK" || stop "could not open the lock"
    private_file "$LOCK" || stop "$LOCK is not a $OWNER:$GROUP 600 file"
    flock -n 9 || stop "another run of this script holds the lock"
    if [ -e "$RECORD" ] || [ -L "$RECORD" ]; then
        private_file "$RECORD" || stop "$RECORD is not a $OWNER:$GROUP 600 file"
    fi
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
        v=$(prop "$unit" FragmentPath) || exit 1
        [ "$v" = "$UNITS/$unit" ] || stop "$unit is not loaded from $UNITS/$unit ($1)"
        v=$(prop "$unit" DropInPaths) || exit 1
        [ -z "$v" ] || stop "$unit has drop-ins: $v ($1)"
        v=$(prop "$unit" SourcePath) || exit 1
        [ -z "$v" ] || stop "$unit is generated from $v ($1)"
    done
}

# effective_ok: the settings that keep the service read-only and the socket for comms only.
effective_ok() {
    sources_ok 'after reloading'
    for want in DynamicUser=yes NoNewPrivileges=yes PrivateTmp=yes ProtectSystem=strict \
        ProtectHome=yes; do
        v=$(prop aip-gh-review.service "${want%%=*}") || exit 1
        [ "$v" = "${want#*=}" ] || stop "the service's effective $want is not set"
    done
    v=$(prop aip-gh-review.service ExecStart) || exit 1
    case "$v" in
        *"path=$SVC ; argv[]=$SVC ;"*) ;;
        *) stop "the service does not start exactly $SVC" ;;
    esac
    v=$(prop aip-gh-review.socket Listen) || exit 1
    [ "$v" = "$SOCK (Stream)" ] || stop "the socket does not listen on exactly $SOCK"
    for want in "SocketGroup=$BUILDER" SocketMode=0660 Accept=no; do
        v=$(prop aip-gh-review.socket "${want%%=*}") || exit 1
        [ "$v" = "${want#*=}" ] || stop "the socket's effective $want is not set"
    done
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

# place <source> <path> <mode>: a temporary file created exclusively beside the target, its
# identity recorded, then linked to exactly the target name (ln -T: never into a folder, never
# over an existing name).
place() {
    tmp=$(mktemp "$2.aip-new.XXXXXX") || stop "could not create a temporary file beside $2"
    cat "$1" > "$tmp" || stop "could not write $tmp"
    if ! { chown "$OWNER:$GROUP" "$tmp" && chmod "$3" "$tmp"; }; then
        stop "could not set $tmp's owner and mode"
    fi
    note "adding $2 $tmp"
    ln -T "$tmp" "$2" || stop "$2 could not be placed (something is there)"
    rm -f "$tmp" || stop "could not remove $tmp"
    tmp=''
    note "placed $2 $(identity "$2")"
}

# install_steps <run id>: steps 2 to 6; the caller holds the lock and has checked there is no
# record.
install_steps() {
    trap cleanup EXIT
    trap 'exit 1' HUP INT TERM
    exact "$LAUNCHER" "$LAUNCHER_SHA" 755 \
        || stop "$LAUNCHER is not the reviewed launcher ($OWNER:$GROUP 755, its SHA-256)"
    sock_files=$(prop aip-gh-review.socket UnitFileState) || exit 1
    sock_active=$(prop aip-gh-review.socket ActiveState) || exit 1
    svc_files=$(prop aip-gh-review.service UnitFileState) || exit 1
    svc_active=$(prop aip-gh-review.service ActiveState) || exit 1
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
        v=$(prop "$unit" DropInPaths) || exit 1
        [ -z "$v" ] || stop "$unit has drop-ins: $v"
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

    ( umask 077 && : > "$RECORD" ) || stop "could not create the record; nothing was changed"
    if ! { chown "$OWNER:$GROUP" "$RECORD" && chmod 600 "$RECORD"; }; then
        stop "could not make the record private"
    fi
    note "run $run_id"
    note "baseline socket=${sock_files:-none}/$sock_active service=${svc_files:-none}/$svc_active"
    for item in "$p_svc svc.py $SVC 755" "$p_socket socket $SOCKET_UNIT 644" \
        "$p_service service $SERVICE_UNIT 644"; do
        # shellcheck disable=SC2086
        set -- $item
        if [ "$1" = add ]; then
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
    v=$(prop aip-gh-review.socket ActiveState) || exit 1
    [ "$v" = active ] || stop "the socket is not active"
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
        || stop "could not read GitHub's limit for reads without a token"
    left=${rate%% *}
    wait_s=${rate##* }
    if [ "$left" -lt 3 ]; then
        [ "$wait_s" -le 3700 ] || stop "GitHub's limit answer is not as expected (reset in $wait_s s)"
        printf 'waiting %s seconds: GitHub allows this machine %s more reads until then\n' \
            "$wait_s" "$left"
        sleep "$wait_s"
    fi
}

# check_steps: the functional check; the caller holds the lock.
check_steps() {
    trap cleanup EXIT
    trap 'exit 1' HUP INT TERM
    recorded installed || stop "no completed install is recorded"
    v=$(prop aip-gh-review.socket ActiveState) || exit 1
    [ "$v" = active ] || stop "the socket is not active"
    socket_ok || stop "$RUN_DIR or $SOCK is not as reviewed"
    sources_ok 'at check'
    uid=$(id -u "$BUILDER") || stop "there is no $BUILDER account"
    room_to_read
    [ -n "$work" ] || work=$(mktemp -d "$WORK_PARENT/aip-review-svc.XXXXXX") \
        || stop "could not make a private folder"
    cursor_out=$(journalctl -n 1 --show-cursor -o cat --no-pager) \
        || stop "could not read the journal's cursor"
    cursor=$(printf '%s\n' "$cursor_out" | sed -n 's/^-- cursor: //p')
    [ -n "$cursor" ] && [ "$(printf '%s\n' "$cursor" | wc -l)" -eq 1 ] \
        || stop "the journal gave no single cursor"
    note "checking"
    {
        ask pr "$CHECK_PR"
        ask checks "$CHECKS_SHA"
        ask post "$CHECK_PR" "$CHECK_SHA" pending "$CHECK_ROW"
    } > "$work/replies" 2>/dev/null
    sleep 1
    journalctl -u aip-gh-review.service --after-cursor "$cursor" -o cat --no-pager \
        > "$work/journal" || stop "could not read the service's journal after the cursor"
    if python3 -I -c "$JUDGE" "$work/replies" "$work/journal" "$uid" "$CHECK_PR" "$CHECK_SHA" \
        "$CHECKS_SHA" "$CHECK_ROW" "$READ_ONLY"; then
        note "checked"
        echo 'check: all ok'
    else
        stop "the functional check failed"
    fi
}

# The record, validated whole before anything is undone: the first line is a run's identifier,
# the baseline one install accepts, and every other line one install writes, for these paths.
VALID_RECORD='
import re, sys
record, paths = sys.argv[1], sys.argv[2:]
# Exactly the bytes note writes: printable ASCII lines, each ended by one LF, nothing else (the
# shell tools that read the record after this split on LF only).
data = open(record, "rb").read()
if not data.endswith(b"\n") or any(b < 0x20 and b != 0x0A or b > 0x7E for b in data):
    sys.exit(1)
lines = data[:-1].decode("ascii").split("\n")
if any(line == "" for line in lines):
    sys.exit(1)
alts = "|".join(re.escape(p) for p in paths)
shapes = [r"baseline socket=(none|disabled|enabled)/(inactive|active) service=(none|static)/(inactive|active)",
          r"adding (%s) (%s)\.aip-new\.[A-Za-z0-9]{6}" % (alts, alts),
          r"placed (%s) [0-9]+:[0-9]+:[0-9]+\.[0-9]{9}" % alts,
          r"reloading|enabling the socket|starting the socket|installed|checking|checked"]
ok = bool(lines) and re.fullmatch(r"run [0-9]{8}T[0-9]{6}Z-[0-9]+", lines[0]) is not None
for line in lines[1:]:
    ok = ok and any(re.fullmatch(s, line) for s in shapes)
for line in lines:
    m = re.fullmatch(r"adding (\S+) (\S+)", line)
    ok = ok and (m is None or m.group(2).startswith(m.group(1) + ".aip-new."))
# Anything after the run identifier needs the one baseline, directly after it.
base = [l for l in lines if l.startswith("baseline ")]
if ok and len(lines) > 1:
    m = re.fullmatch(r"baseline socket=(\w+)/(\w+) service=(\w+)/(\w+)", lines[1])
    ok = m is not None and len(base) == 1
    if ok:
        files, active = (m.group(1), m.group(3)), (m.group(2), m.group(4))
        ok = files in (("none", "none"), ("disabled", "static"), ("enabled", "static")) \
            and active in (("inactive", "inactive"), ("active", "inactive"), ("active", "active"))
        # Each install phase at most once (a later check may repeat "checking" and "checked"),
        # and only where that baseline lets install take it.
        for word in ("reloading", "enabling the socket", "starting the socket", "installed"):
            ok = ok and lines.count(word) <= 1
        ok = ok and ("enabling the socket" not in lines or files[0] != "enabled")
        ok = ok and ("starting the socket" not in lines or active[0] != "active")
        # A placement only after its own "adding", each at most once.
        for i, line in enumerate(lines):
            m = re.fullmatch(r"(adding|placed) (\S+) \S+", line)
            if m:
                ok = ok and sum(1 for l in lines if l.startswith(m.group(1) + " " + m.group(2) + " ")) == 1
                if m.group(1) == "placed":
                    ok = ok and any(l.startswith("adding " + m.group(2) + " ") for l in lines[:i])
if ok:
    print(len(lines))
sys.exit(0 if ok else 1)
'

# stop_if_running <unit>: stops it only when it is running; a failed query keeps the record.
stop_if_running() {
    state=$(prop "$1" ActiveState) || stop "systemd did not answer for $1; the record is kept"
    case "$state" in
        inactive | failed) ;;
        *) systemctl stop "$1" || stop "could not stop $1; the record is kept" ;;
    esac
    state=$(prop "$1" ActiveState) || stop "systemd did not answer for $1; the record is kept"
    case "$state" in
        inactive | failed) printf 'stopped: %s\n' "$1" ;;
        *) stop "$1 is still $state; the record is kept" ;;
    esac
}

# rollback_steps: undo what the record says; the caller holds the lock.
rollback_steps() {
    if [ ! -f "$RECORD" ]; then
        echo 'rollback: no record of an install: nothing was changed'
        return 0
    fi
    entries=$(python3 -I -c "$VALID_RECORD" "$RECORD" "$SVC" "$SOCKET_UNIT" "$SERVICE_UNIT") \
        || stop "the record is not one this script writes; nothing was undone"
    if [ "$entries" = 1 ]; then
        rm -f "$RECORD" || stop "could not remove $RECORD"
        echo 'rollback: the record shows no change: nothing was changed'
        return 0
    fi
    baseline=$(sed -n 's/^baseline //p' "$RECORD")
    svc_before=${baseline##*/}
    # The socket runs only if that run started it; the service can have been started by the
    # socket that run started, or by its check's requests.
    if recorded 'starting the socket'; then
        stop_if_running aip-gh-review.socket
    else
        echo 'kept: aip-gh-review.socket (not started by that run)'
    fi
    if [ "$svc_before" = active ]; then
        echo 'kept: aip-gh-review.service (active before)'
    elif recorded 'starting the socket' || recorded 'checking'; then
        stop_if_running aip-gh-review.service
    else
        echo 'kept: aip-gh-review.service (that run never reached a step that could start it)'
    fi
    if recorded 'enabling the socket'; then
        systemctl disable aip-gh-review.socket \
            || stop "could not disable the socket; the record is kept"
        echo 'undone: enabling the socket'
    fi
    kept=''
    for item in "$SERVICE_UNIT $SERVICE_SHA 644" "$SOCKET_UNIT $SOCKET_SHA 644" \
        "$SVC $SVC_SHA 755"; do
        # shellcheck disable=SC2086
        set -- $item
        grep -q "^adding $1 " "$RECORD" || continue
        tmp_rec=$(sed -n "s|^adding $1 \\(.*\\)\$|\\1|p" "$RECORD")
        case "$tmp_rec" in
            "$1".aip-new.??????)
                if [ -f "$tmp_rec" ] && [ ! -L "$tmp_rec" ]; then
                    rm -f "$tmp_rec" && printf 'removed: %s (the temporary file of that run)\n' "$tmp_rec"
                fi
                ;;
        esac
        id_rec=$(sed -n "s|^placed $1 \\([0-9]*:[0-9]*:[0-9.]*\\)\$|\\1|p" "$RECORD")
        if [ ! -e "$1" ] && [ ! -L "$1" ]; then
            printf 'absent: %s\n' "$1"
        elif [ -n "$id_rec" ] && [ ! -L "$1" ] && [ "$(identity "$1")" = "$id_rec" ] \
            && exact "$1" "$2" "$3"; then
            rm -f "$1" || stop "could not remove $1; the record is kept"
            printf 'removed: %s\n' "$1"
        else
            printf 'kept: %s (not provably the file that run placed)\n' "$1"
            kept=yes
        fi
    done
    if recorded 'reloading'; then
        systemctl daemon-reload || stop "systemctl daemon-reload failed; the record is kept"
    fi
    [ -z "$kept" ] || stop "a file was kept; so is the record, for a person to decide"
    rm -f "$RECORD" || stop "could not remove $RECORD"
    echo 'rollback: done'
}

run_cmd() {
    as_root_with_lock
    if [ -e "$RECORD" ]; then
        stop "$RECORD exists from an earlier run: nothing was changed (see 'rollback' to undo that run)"
    fi
    run_id="$(date -u +%Y%m%dT%H%M%SZ)-$$"
    if ( install_steps ) && ( check_steps ); then
        echo 'run: installed and checked'
        return 0
    fi
    if [ -f "$RECORD" ] && [ "$(sed -n 1p "$RECORD")" = "run $run_id" ]; then
        echo 'run: failed: rolling back what this run changed'
        rollback_steps
    fi
    stop "the install was not completed"
}

case "${1-}:$#" in
    run:1) run_cmd ;;
    check:1) as_root_with_lock; check_steps ;;
    rollback:1) as_root_with_lock; rollback_steps ;;
    *) stop "usage: sh review-service-root.sh run | check | rollback" ;;
esac
