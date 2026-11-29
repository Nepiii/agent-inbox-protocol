#!/usr/bin/env bash
# Installs the test relay into .relay/ inside the project folder: Tuwunel (Apache-2.0),
# a pinned release, its download and the binary in it each verified against a pinned
# SHA-256 (scripts/relay-pins.sh). Test-only: the tests bind it to 127.0.0.1 with
# synthetic accounts. It is never linked into or shipped with the agent.
#
# An existing install is checked before anything in it is read or run: .relay, its
# relay directory, the binary and its stamp must be yours and writable by you alone,
# and the binary must have its pinned SHA-256. One that is not is refused, and left as
# it is (the message says what to check and what you can do). Nothing that already
# exists is changed or deleted.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
# What this makes is private to you, whatever your umask: a permissive one (002 on many
# desktops) would leave .relay open to your group.
umask 077
# shellcheck source=scripts/relay-pins.sh
source scripts/relay-pins.sh

if ! relay_check_install; then
  # Nothing installed yet (what does exist of it has been checked).
  mkdir -p "$RELAY_DIR"
  relay_safe .relay dir
  relay_safe "$RELAY_DIR" dir
  tmp="$(mktemp -d)"
  trap 'rm -rf "$tmp"' EXIT
  curl -fsSL --retry 3 -o "$tmp/tuwunel.zst" \
    "https://github.com/matrix-construct/tuwunel/releases/download/v${RELAY_VERSION}/v${RELAY_VERSION}-${RELAY_ASSET}-tuwunel.zst"
  echo "$RELAY_ASSET_SHA  $tmp/tuwunel.zst" | sha256sum -c - >/dev/null \
    || { echo "checksum mismatch for the test relay download" >&2; exit 1; }
  zstd -dq "$tmp/tuwunel.zst" -o "$tmp/tuwunel"
  echo "$RELAY_BINARY_SHA  $tmp/tuwunel" | sha256sum -c - >/dev/null \
    || { echo "checksum mismatch for the test relay binary" >&2; exit 1; }
  chmod 700 "$tmp/tuwunel"
  [ -e "$RELAY_STAMP" ] || [ -L "$RELAY_STAMP" ] || echo "$RELAY_VERSION $RELAY_ASSET_SHA" > "$RELAY_STAMP"
  mv -n "$tmp/tuwunel" "$RELAY_BINARY"
  relay_check_install || { echo "the test relay was not installed" >&2; exit 1; }
fi
echo "test relay: $("$RELAY_BINARY" --version)"
