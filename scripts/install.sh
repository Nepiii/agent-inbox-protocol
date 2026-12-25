#!/bin/sh
# Agent Inbox installer (Decision 016). One release's copy of this file is published at
# https://agentinboxprotocol.com/install-<tag>, with the tag, the commit and the four archives'
# SHA-256 below filled in from that release's reviewed build log. The pasted command checks this
# file's own SHA-256 before running it; this file then checks the archive before running anything
# from it:
#
# 1. The platform: macOS on Apple silicon, Linux x86_64 or Linux aarch64 (--musl: the static
#    build, Linux x86_64 only). Anything else stops before any download.
# 2. The destination, ~/aip, must not exist (checked here for a clear message; the program's
#    own exclusive publish is the check that counts). For a real folder there, it adds how an
#    earlier install is opened; nothing in the folder is looked at.
# 3. A private staging folder of its own, made in the person's home folder (never in TMPDIR) only
#    after the home folder and every folder above it are shown to be real folders owned by root
#    or the person, not writable by others unless sticky, with no access-control entry that
#    grants anything; then made 700 (ACLs removed on macOS) and shown to be exactly drwx------
#    and the person's. Only from then on is it removed when the installer ends, whatever
#    happens. Nothing else is written or removed.
# 4. The archive is downloaded over HTTPS only, redirects included (curl -q: no .curlrc).
# 5. Its SHA-256 must equal the one pinned below for this release and platform.
# 6. If the GitHub CLI (2.49 or later, which the check needs) holds a github.com credential,
#    the archive's build provenance attestation must also verify on github.com: this
#    repository's release workflow at the tag, built from the commit, on a GitHub-hosted runner.
#    If that check cannot complete or does not verify, the install stops: there is no fallback
#    to the checksum alone. An older GitHub CLI (or one whose version cannot be read) that holds
#    a detectable github.com credential stops too, asking for an update. With no GitHub CLI, or
#    none signed in to github.com, the check is not attempted, and the screen says which.
# 7. The archives a release pins were read strictly when the release composed this file
#    (scripts/install-compose.py): exactly two plain ustar members, agent-inbox and
#    THIRD-PARTY-NOTICES, no links or extension records. Here, with tar's ambient options
#    cleared, the listing must be exactly those two names; only they are extracted, into an
#    empty folder that must then hold exactly those two regular files, not links to each other.
# 8. The verified program is run by its exact staged path to install itself
#    (agent-inbox self-install --to ~/aip, with the two members' SHA-256 pinned below): it
#    checks the folders above ~/aip, hashes exactly the bytes it copies against those pins, runs
#    itself once, and publishes ~/aip with one exclusive atomic rename, or stops with nothing
#    installed. Not as root: it installs into the person's own home folder.
# 9. The staging folder is removed, without an error, and seen to be gone. Then the installed program is run by its
#    full path (agent-inbox first-start): it says how to open the inbox, and makes one with the
#    person when they are at a terminal and have none. It never opens an inbox that is there.
#
# No start-up file is changed. Any stop prints one line in the program's own format, ending with
# the check's code in square brackets: "agent-inbox install: <what> Nothing was installed. [<code>]".
set -u
umask 077
unset TAR_OPTIONS TAR_READER_OPTIONS TAR_WRITER_OPTIONS TAPE

TAG='v0.0.0'
COMMIT='0000000000000000000000000000000000000000'
SHA256_MACOS_ARM64='0000000000000000000000000000000000000000000000000000000000000000'
SHA256_MACOS_ARM64_PROGRAM='0000000000000000000000000000000000000000000000000000000000000000'
SHA256_MACOS_ARM64_NOTICES='0000000000000000000000000000000000000000000000000000000000000000'
SHA256_LINUX_X86_64='0000000000000000000000000000000000000000000000000000000000000000'
SHA256_LINUX_X86_64_PROGRAM='0000000000000000000000000000000000000000000000000000000000000000'
SHA256_LINUX_X86_64_NOTICES='0000000000000000000000000000000000000000000000000000000000000000'
SHA256_LINUX_AARCH64='0000000000000000000000000000000000000000000000000000000000000000'
SHA256_LINUX_AARCH64_PROGRAM='0000000000000000000000000000000000000000000000000000000000000000'
SHA256_LINUX_AARCH64_NOTICES='0000000000000000000000000000000000000000000000000000000000000000'
SHA256_LINUX_X86_64_MUSL='0000000000000000000000000000000000000000000000000000000000000000'
SHA256_LINUX_X86_64_MUSL_PROGRAM='0000000000000000000000000000000000000000000000000000000000000000'
SHA256_LINUX_X86_64_MUSL_NOTICES='0000000000000000000000000000000000000000000000000000000000000000'

REPO='Nepiii/agent-inbox-protocol'
stage=''

stop() {
    printf 'agent-inbox install: %s Nothing was installed. [%s]\n' "$2" "$1" >&2
    exit 1
}

# shellcheck disable=SC2329  # called by the EXIT trap
cleanup() {
    if [ -n "$stage" ] && [ -d "$stage" ]; then
        rm -rf "$stage"
    fi
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM

case "$TAG" in
    v0.0.0) stop not-a-release "This is the installer's template, not one release's installer: take the command from the release notes." ;;
esac

musl=no
case "$#:${1-}" in
    0:) ;;
    1:--musl) musl=yes ;;
    *) stop usage "The installer takes no arguments, or --musl on Linux x86_64." ;;
esac

system=$(uname -s)
machine=$(uname -m)
case "$system/$machine/$musl" in
    Darwin/arm64/no) platform=macos-arm64; label='macOS (Apple silicon)'
        want=$SHA256_MACOS_ARM64; program_sha=$SHA256_MACOS_ARM64_PROGRAM
        notices_sha=$SHA256_MACOS_ARM64_NOTICES ;;
    Linux/x86_64/no) platform=linux-x86_64; label='Linux (x86_64)'
        want=$SHA256_LINUX_X86_64; program_sha=$SHA256_LINUX_X86_64_PROGRAM
        notices_sha=$SHA256_LINUX_X86_64_NOTICES ;;
    Linux/aarch64/no) platform=linux-aarch64; label='Linux (aarch64)'
        want=$SHA256_LINUX_AARCH64; program_sha=$SHA256_LINUX_AARCH64_PROGRAM
        notices_sha=$SHA256_LINUX_AARCH64_NOTICES ;;
    Linux/x86_64/yes) platform=linux-x86_64-musl; label='Linux (x86_64, static)'
        want=$SHA256_LINUX_X86_64_MUSL; program_sha=$SHA256_LINUX_X86_64_MUSL_PROGRAM
        notices_sha=$SHA256_LINUX_X86_64_MUSL_NOTICES ;;
    */*/yes) stop platform "--musl is for Linux x86_64 only." ;;
    *) stop platform "There is no Agent Inbox build for $system on $machine." ;;
esac

if [ "$(id -u)" = 0 ]; then
    stop root "Run it as yourself, not as root or with sudo: it installs into your own home folder."
fi

case "${HOME-}" in
    /*) ;;
    *) stop home "HOME is not set to an absolute folder." ;;
esac
dest="$HOME/aip"
if [ -e "$dest" ] || [ -L "$dest" ]; then
    (stop destination-exists "$dest already exists. Nothing in it was changed.")
    # Only for a real folder, as an install makes it: it names no path and vouches for nothing,
    # because what is in it was not looked at. An earlier version is upgraded, not opened.
    if [ -d "$dest" ] && [ ! -L "$dest" ]; then
        printf 'If you know this is the %s you installed here,\nopen it with the line printed at the end of that install.\n' "$TAG" >&2
        printf 'For an older version, first follow "How to upgrade" on the install page.\nIf unsure, stop and run nothing.\n' >&2
    fi
    exit 1
fi

if command -v shasum >/dev/null 2>&1; then
    sha256() { shasum -a 256 "$1"; }
elif command -v sha256sum >/dev/null 2>&1; then
    sha256() { sha256sum "$1"; }
else
    stop no-hash-tool "Neither shasum nor sha256sum is available to check the download."
fi

me=$(id -u)
# trusted_folder <physical path>: a real folder owned by root or this user, not writable by group
# or others unless sticky, and with no access-control entry that grants anything (a macOS ACL
# holding only deny entries is allowed). The installer uses it for every folder from its staging
# folder up to /, so no other account can rename, replace or enter any of them.
trusted_folder() {
    # shellcheck disable=SC2012
    line=$(ls -ldn "$1") || return 1
    mode=$(printf '%s\n' "$line" | cut -d ' ' -f 1)
    owner=$(printf '%s\n' "$line" | tr -s ' ' | cut -d ' ' -f 3)
    case "$mode" in d*) ;; *) return 1 ;; esac
    [ "$owner" = 0 ] || [ "$owner" = "$me" ] || return 1
    case "$mode" in
        ?????w* | ????????w*) case "$mode" in ?????????[tT]*) ;; *) return 1 ;; esac ;;
    esac
    case "$mode" in
        ??????????+*)
            # An access-control list: only on macOS, read successfully, holding at least one
            # entry, every one a recognised deny record (" 0: group:everyone deny delete"). A
            # failed read, an empty or unrecognised listing, and any grant all refuse.
            [ "$system" = Darwin ] || return 1
            # shellcheck disable=SC2012
            acl=$(ls -lde "$1") || return 1
            printf '%s\n' "$acl" | {
                IFS= read -r _ || exit 1
                entries=0
                while IFS= read -r entry; do
                    case "$entry" in
                        *' allow '* | *' allow') exit 1 ;;
                        ' '*[0-9]': '?*' deny '?*) entries=$((entries + 1)) ;;
                        *) exit 1 ;;
                    esac
                done
                [ "$entries" -gt 0 ]
            } || return 1
            ;;
    esac
    return 0
}

# trusted_chain <path>: its physical path and every folder above it, up to /.
trusted_chain() {
    p=$(cd -P "$1" 2>/dev/null && pwd -P) || return 1
    while :; do
        trusted_folder "$p" || return 1
        [ "$p" = / ] && return 0
        p=$(dirname "$p")
    done
}

# The staging folder is made in the person's own home folder, never in TMPDIR, and only once
# the home folder and every folder above it are trusted; cleanup is armed only once the new
# folder itself is shown to be private.
home=$(cd -P "$HOME" 2>/dev/null && pwd -P) || stop staging "Your home folder could not be read."
trusted_chain "$home" \
    || stop staging "Your home folder, or a folder above it, can be changed by another account."
fresh=$(mktemp -d "$home/.aip-install.XXXXXX") || stop staging "Could not make a private folder to download into."
if ! chmod 700 "$fresh"; then
    rmdir "$fresh"
    stop staging "Could not make the download folder private."
fi
if [ "$system" = Darwin ] && ! chmod -N "$fresh"; then
    rmdir "$fresh"
    stop staging "Could not remove access-control entries from the download folder."
fi
# private_leaf <path>: owned by this user and exactly drwx------ (a macOS '@' for extended
# attributes grants no access), in a trusted chain.
private_leaf() {
    # shellcheck disable=SC2012
    case "$(ls -ldn "$1" | cut -d ' ' -f 1)" in drwx------ | drwx------@) ;; *) return 1 ;; esac
    # shellcheck disable=SC2012
    [ "$(ls -ldn "$1" | tr -s ' ' | cut -d ' ' -f 3)" = "$me" ] && trusted_chain "$1"
}
if ! private_leaf "$fresh"; then
    rmdir "$fresh"
    stop staging "The download folder is not private to you."
fi
stage=$fresh

name="agent-inbox-$TAG-$platform.tar"
archive="$stage/$name"
printf 'Agent Inbox %s for %s\n' "${TAG#v}" "$label"
curl -q --proto =https --proto-redir =https --tlsv1.2 -fsSL -o "$archive" \
    "https://github.com/$REPO/releases/download/$TAG/$name" \
    || stop download "Could not download $name."
printf 'Downloaded. Checking it\342\200\246\n'

have=$(sha256 "$archive" | cut -d ' ' -f 1)
[ "$have" = "$want" ] \
    || stop checksum "The download does not match the SHA-256 this installer pins for $name."

pinned="Matches the SHA-256 this installer pins for $TAG."
if ! command -v gh >/dev/null 2>&1; then
    checked="$pinned"
else
    version=$(gh --version 2>/dev/null | sed -n '1s/^gh version \([0-9][0-9]*\)\.\([0-9][0-9]*\)\..*$/\1 \2/p')
    major=${version%% *}
    minor=${version##* }
    if [ -n "$version" ] && { [ "$major" -gt 2 ] || { [ "$major" -eq 2 ] && [ "$minor" -ge 49 ]; }; }; then
        if gh auth token --hostname github.com >/dev/null 2>&1; then
            gh attestation verify "$archive" --hostname github.com --repo "$REPO" \
                --cert-identity "https://github.com/$REPO/.github/workflows/release.yml@refs/tags/$TAG" \
                --source-ref "refs/tags/$TAG" --source-digest "$COMMIT" --deny-self-hosted-runners \
                >/dev/null 2>&1 \
                || stop attestation "Your GitHub CLI is signed in to github.com, and the build provenance check with it did not verify $name for $TAG at $COMMIT."
            checked="Built by the project's release workflow from commit $COMMIT, and matches the SHA-256 this installer pins."
        else
            checked="$pinned"
        fi
    else
        if [ -n "$version" ]; then
            why='is older than 2.49'
        else
            why='could not be confirmed as 2.49 or later'
        fi
        if gh auth token --hostname github.com >/dev/null 2>&1 \
            || [ -n "${GH_TOKEN-}${GITHUB_TOKEN-}" ] \
            || gh auth status --hostname github.com >/dev/null 2>&1; then
            stop github-cli-too-old "Your GitHub CLI holds a github.com sign-in, but its version $why, which the build provenance check needs: update it and run the command again."
        fi
        checked="$pinned (Build provenance not checked: this GitHub CLI's version $why, which the check needs.)"
    fi
fi

listing=$(tar -tf "$archive" 2>/dev/null) || stop archive "The archive could not be read."
[ "$(printf '%s\n' "$listing" | LC_ALL=C sort)" = "$(printf 'THIRD-PARTY-NOTICES\nagent-inbox')" ] \
    || stop archive "The archive does not hold exactly agent-inbox and THIRD-PARTY-NOTICES."
staged="$stage/aip"
mkdir -m 700 "$staged" || stop staging "Could not make the staging folder."
tar -xf "$archive" -C "$staged" agent-inbox THIRD-PARTY-NOTICES 2>/dev/null \
    || stop archive "The archive could not be extracted."
entries=0
for entry in "$staged"/* "$staged"/.[!.]* "$staged"/..?*; do
    if [ -e "$entry" ] || [ -L "$entry" ]; then
        entries=$((entries + 1))
    fi
done
for member in agent-inbox THIRD-PARTY-NOTICES; do
    if [ ! -f "$staged/$member" ] || [ -L "$staged/$member" ]; then
        entries=0
    fi
done
if [ "$staged/agent-inbox" -ef "$staged/THIRD-PARTY-NOTICES" ]; then
    entries=0
fi
if [ "$entries" -ne 2 ]; then
    stop archive "The archive's two members are not two regular files."
fi
if ! chmod 700 "$staged/agent-inbox" || ! chmod 600 "$staged/THIRD-PARTY-NOTICES"; then
    stop staging "Could not set the staged files' modes."
fi
# The two members against their pins before anything from them runs (self-install checks the
# bytes it copies again).
if [ "$(sha256 "$staged/agent-inbox" | cut -d ' ' -f 1)" != "$program_sha" ] \
    || [ "$(sha256 "$staged/THIRD-PARTY-NOTICES" | cut -d ' ' -f 1)" != "$notices_sha" ]; then
    stop member-digest "An extracted file does not match the SHA-256 this installer pins for it."
fi
private_leaf "$stage" || stop staging "The download folder changed while installing."
printf '%s\n' "$checked"

errors="$stage/self-install.err"
if ! "$staged/agent-inbox" self-install --to "$dest" --program-sha256 "$program_sha" \
    --notices-sha256 "$notices_sha" >/dev/null 2>"$errors"; then
    line=$(tail -n 1 "$errors")
    case "$line" in
        'agent-inbox: '*'['*']') printf '%s\n' "$line" >&2; exit 1 ;;
    esac
    stop self-install "The program did not install itself."
fi

reopen="$dest/agent-inbox"
case "$reopen" in
    *[!A-Za-z0-9/._-]*) reopen="'$(printf '%s' "$reopen" | sed "s/'/'\\\\''/g")'" ;;
esac
not_started() {
    printf 'Installed, but not started.\nTo start it, paste this line:\n  %s\n' "$reopen"
    exit 1
}

# The staging folder is gone, and seen to be gone, before anything else starts.
if ! rm -rf "$stage" 2>/dev/null || [ -e "$stage" ] || [ -L "$stage" ]; then
    not_started
fi
stage=''

# The installed program says the rest, by its full path. It starts setup only in the foreground
# of a terminal, with no secret in the environment and nothing in the default folder yet; it
# never opens an inbox that is there. 126 and 127: it could not be run.
"$dest/agent-inbox" first-start
status=$?
case "$status" in
    126 | 127) not_started ;;
esac
exit "$status"
