#!/usr/bin/env bash
# Installs agent-inbox from a published release, for the person's guide (step 1), and checks
# each stage before the next. Run it from this repository's clone, checked out at the commit
# the operator gave you:
#
#   scripts/install-release.sh <tag> <commit> [--musl] [--digest <sha256>]
#
# 1. The clone: HEAD must be <commit>, and <tag> must point at it.
# 2. The platform: macOS on Apple silicon, Linux x86_64 or Linux aarch64 (--musl: the static
#    build, Linux x86_64 only). Anything else stops here, before any download.
# 3. The download: the one archive for this platform and SHA256SUMS, into a new temporary
#    folder only you can read, over HTTPS only.
# 4. The checksum: SHA256SUMS must hold exactly one well-formed record for that archive, and
#    the archive must match it.
# 5. Provenance (the checksum alone proves nothing: it came with the archive):
#    - with the GitHub CLI, signed in: the archive's build provenance attestation must be
#      signed by this repository's release workflow at <tag>, built from <commit>, on a
#      GitHub-hosted runner;
#    - or, without it, --digest: the archive's SHA-256 as the operator gave it to you through a
#      channel you trust (never one read next to the archive).
#    With neither, it stops.
# 6. The archive must hold exactly two regular files, agent-inbox and THIRD-PARTY-NOTICES.
# 7. They are installed into ~/aip, which must not exist yet; it is made for you only (700).
# 8. The installed program is run by its exact path, as a smoke check.
#
# Any failure stops it, before anything is extracted or run. It never removes or overwrites
# anything of yours; it removes only its own temporary folder when it ends.
set -euo pipefail

REPO=Nepiii/agent-inbox-protocol
DEST="${AIP_INSTALL_DIR:-$HOME/aip}"

die() { echo "install: stopped: $*" >&2; exit 1; }
usage() { echo "usage: scripts/install-release.sh <tag> <commit> [--musl] [--digest <sha256>]" >&2; exit 2; }

[ "$#" -ge 2 ] || usage
TAG=$1 COMMIT=$2
shift 2
MUSL=0 DIGEST=""
while [ "$#" -gt 0 ]; do
  case "$1" in
    --musl) MUSL=1; shift ;;
    --digest) [ "$#" -ge 2 ] || usage; DIGEST=$2; shift 2 ;;
    *) usage ;;
  esac
done
[[ "$TAG" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "not a release tag: $TAG"
[[ "$COMMIT" =~ ^[0-9a-f]{40}$ ]] || die "the commit must be the full 40-character one the operator gave you"
[ -z "$DIGEST" ] || [[ "$DIGEST" =~ ^[0-9a-f]{64}$ ]] || die "--digest must be 64 lowercase hexadecimal characters"

# 1. The clone.
cd "$(dirname "${BASH_SOURCE[0]}")/.."
[ "$(git rev-parse HEAD)" = "$COMMIT" ] || die "this clone is not at $COMMIT: run git checkout $COMMIT first"
[ "$(git rev-parse --verify --quiet "refs/tags/$TAG^{commit}")" = "$COMMIT" ] \
  || die "the tag $TAG does not point at $COMMIT in this clone (git fetch --tags, then compare with the operator)"

# 2. The platform.
case "$(uname -s) $(uname -m)" in
  "Darwin arm64") P=macos-arm64 ;;
  "Linux x86_64") P=linux-x86_64 ;;
  "Linux aarch64") P=linux-aarch64 ;;
  *) die "no release build for $(uname -s) $(uname -m)" ;;
esac
if [ "$MUSL" = 1 ]; then
  [ "$P" = linux-x86_64 ] || die "--musl is for Linux x86_64 only"
  P=linux-x86_64-musl
fi
F="agent-inbox-$TAG-$P.tar"

# 7, checked before any download: the destination must be new, in a folder that is yours and
# that nobody else can write to.
[ ! -e "$DEST" ] && [ ! -L "$DEST" ] || die "$DEST exists already: move it away yourself, then run this again"
PARENT=$(dirname "$DEST")
[ -d "$PARENT" ] && [ ! -L "$PARENT" ] || die "$PARENT is not a folder"
[ -n "$(find "$PARENT" -maxdepth 0 -user "$(id -u)" -print)" ] || die "$PARENT is not yours"
[ -z "$(find "$PARENT" -maxdepth 0 \( -perm -020 -o -perm -002 \) -print)" ] \
  || die "others can write to $PARENT: install somewhere only you can write"

# 3. The download.
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT   # its own temporary folder, and nothing else
chmod 700 "$WORK"
cd "$WORK"
URL="https://github.com/$REPO/releases/download/$TAG"
curl -fsSL --proto '=https' --tlsv1.2 -o "$F" "$URL/$F" || die "could not download $F"
curl -fsSL --proto '=https' --tlsv1.2 -o SHA256SUMS "$URL/SHA256SUMS" || die "could not download SHA256SUMS"

# 4. The checksum: exactly one well-formed record for this file.
records=$(grep -c -E "^[0-9a-f]{64}  ${F//./\\.}\$" SHA256SUMS || true)
mentions=$(grep -c -F "$F" SHA256SUMS || true)
[ "$records" = 1 ] && [ "$mentions" = 1 ] || die "SHA256SUMS does not hold exactly one well-formed record for $F"
want=$(grep -E "^[0-9a-f]{64}  ${F//./\\.}\$" SHA256SUMS | cut -c1-64)
if command -v sha256sum >/dev/null; then
  have=$(sha256sum "$F" | cut -c1-64)
else
  have=$(shasum -a 256 "$F" | cut -c1-64)
fi
[ "$have" = "$want" ] || die "$F does not match its SHA256SUMS record"

# 5. Provenance.
if [ -n "$DIGEST" ]; then
  [ "$have" = "$DIGEST" ] || die "$F does not match the digest the operator gave you"
  echo "install: $F matches the operator's digest"
elif command -v gh >/dev/null && gh auth status >/dev/null 2>&1; then
  gh attestation verify "$F" --repo "$REPO" \
    --cert-identity "https://github.com/$REPO/.github/workflows/release.yml@refs/tags/$TAG" \
    --source-ref "refs/tags/$TAG" --source-digest "$COMMIT" --deny-self-hosted-runners >/dev/null \
    || die "the build provenance attestation of $F did not verify for $TAG at $COMMIT"
  echo "install: $F was built by the release workflow at $TAG, from $COMMIT"
else
  die "no provenance check is possible: sign in to the GitHub CLI (gh auth login), or ask the operator for the archive's SHA-256 and pass it with --digest"
fi

# 6. The archive's contents.
listing=$(tar -tvf "$F")
[ "$(printf '%s\n' "$listing" | wc -l | tr -d ' ')" = 2 ] || die "$F does not hold exactly two files"
for name in agent-inbox THIRD-PARTY-NOTICES; do
  printf '%s\n' "$listing" | grep -q -E "^-.* ${name}\$" || die "$F has no regular file $name"
done

# 7. The install.
(umask 077 && mkdir "$DEST")
tar -xf "$F" -C "$DEST" --no-same-owner agent-inbox THIRD-PARTY-NOTICES
chmod 700 "$DEST/agent-inbox"
chmod 600 "$DEST/THIRD-PARTY-NOTICES"

# 8. The smoke check, by exact path.
first=$("$DEST/agent-inbox" --help | head -1)
[ "$first" = "Usage: agent-inbox setup" ] || die "the installed program did not answer as expected"

echo "install: done: $DEST/agent-inbox"
echo "In each terminal where you use it, first run:"
echo "  export PATH=$DEST:\$PATH"
