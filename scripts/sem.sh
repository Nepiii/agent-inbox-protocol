#!/usr/bin/env bash
# Runs Sem (https://github.com/Ataraxy-Labs/sem, Apache-2.0), the semantic diff tool,
# as a local, read-only advisory aid. It is not part of any check: no CI job and no
# merge gate calls it (docs/evaluations/001-sem.md).
#
#   scripts/sem.sh diff [<args>]     and the other read-only commands listed below
#
# - Installed inside the project only: the pinned release binary, verified against
#   the SHA-256 pinned here, in .tools/sem/ (gitignored).
# - Its state stays in the project: HOME, the XDG directories and SEM_CACHE_DIR point
#   into .tools/sem/, so nothing is written to your home directory.
# - No network: every Sem switch for it is set (DO_NOT_TRACK, SEM_NO_UPDATE_CHECK,
#   SEM_NO_TELEMETRY, SEM_NO_NETWORK, SEM_LOCAL), and it runs in a network namespace
#   of its own with no interface but loopback (bwrap --unshare-net), so that it
#   cannot connect anywhere even if a switch were missed.
# - Only read-only commands are passed on; cloud, login, setup (which would take over
#   `git diff` and add a pre-commit hook), update and mcp are refused.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

VERSION=0.30.1
case "$(uname -m)" in
  x86_64)        asset=sem-linux-x86_64.tar.gz; sha=a673a8448d24294ea63c2a366dbc425beeb63b7653322094f6b4d4345406ffb9 ;;
  aarch64|arm64) asset=sem-linux-arm64.tar.gz;  sha=336193dfe156d05eaa9b06c41f69d8798221e29351bc9373f5279c914a9af36e ;;
  *) echo "unsupported architecture: $(uname -m)" >&2; exit 1 ;;
esac

case "${1:-}" in
  diff|impact|find|blame|log|history|--version|--help) ;;
  *) echo "scripts/sem.sh passes on only: diff impact find blame log history --version --help" >&2; exit 2 ;;
esac
command -v bwrap >/dev/null || { echo "bwrap (bubblewrap) is needed: sem runs without network access" >&2; exit 1; }

base="$PWD/.tools/sem"
dest="$base/$VERSION"
mkdir -p "$base"
chmod 700 "$base"
if [ ! -x "$dest/sem" ] || [ "$(cat "$dest/SHA256" 2>/dev/null)" != "$sha" ]; then
  tmp="$(mktemp -d)"
  trap 'rm -rf "$tmp"' EXIT
  curl -fsSL --retry 3 -o "$tmp/$asset" \
    "https://github.com/Ataraxy-Labs/sem/releases/download/v${VERSION}/${asset}"
  echo "$sha  $tmp/$asset" | sha256sum -c - >/dev/null \
    || { echo "checksum mismatch for $asset" >&2; exit 1; }
  mkdir -p "$tmp/x"
  tar -xzf "$tmp/$asset" -C "$tmp/x"
  found="$(find "$tmp/x" -type f -name sem | head -1)"
  [ -n "$found" ] || { echo "no sem binary in $asset" >&2; exit 1; }
  rm -rf "$dest"
  mkdir -p "$dest"
  install -m 755 "$found" "$dest/sem"
  echo "$sha" > "$dest/SHA256"
fi

mkdir -p "$base/home" "$base/cache" "$base/config" "$base/data"
exec bwrap --unshare-net --dev-bind / / --chdir "$PWD" \
  env -i PATH="/usr/bin:/bin" TERM="${TERM:-dumb}" \
  HOME="$base/home" XDG_CACHE_HOME="$base/cache" XDG_CONFIG_HOME="$base/config" \
  XDG_DATA_HOME="$base/data" SEM_CACHE_DIR="$base/cache" \
  DO_NOT_TRACK=1 SEM_NO_UPDATE_CHECK=1 SEM_NO_TELEMETRY=1 SEM_NO_NETWORK=1 SEM_LOCAL=1 \
  "$dest/sem" "$@"
