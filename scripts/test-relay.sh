#!/usr/bin/env bash
# Installs the test relay into .relay/ inside the project folder: Tuwunel (Apache-2.0),
# a pinned release binary verified against a pinned SHA-256. Test-only: the tests bind it
# to 127.0.0.1 with synthetic accounts. It is never linked into or shipped with the agent.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
# What this makes (.relay, its relay binary) is private to you, whatever your umask: a
# permissive one (002 on many desktops) would leave .relay open to your group, and
# scripts/dev-relay.sh then refuses it. A .relay that already exists is not changed.
umask 077

VERSION=1.9.4
case "$(uname -m)" in
  x86_64)        asset=release-all-x86_64-v1-linux-gnu;  sha=78628e6d13deda9e4832aeb93f2d10332e3c4e70a8815b45e6ef773404edd5a3 ;;
  aarch64|arm64) asset=release-all-aarch64-v8-linux-gnu; sha=67295bb052d5973e51ce63620bbb0d7864cced19f7ad3018b1fc6e10062b97f7 ;;
  *) echo "unsupported architecture: $(uname -m)" >&2; exit 1 ;;
esac

dest=.relay/tuwunel
mkdir -p "$dest"
if [ ! -x "$dest/tuwunel" ] || [ "$(cat "$dest/VERSION" 2>/dev/null)" != "$VERSION $sha" ]; then
  tmp="$(mktemp -d)"
  trap 'rm -rf "$tmp"' EXIT
  curl -fsSL --retry 3 -o "$tmp/tuwunel.zst" \
    "https://github.com/matrix-construct/tuwunel/releases/download/v${VERSION}/v${VERSION}-${asset}-tuwunel.zst"
  echo "$sha  $tmp/tuwunel.zst" | sha256sum -c - >/dev/null \
    || { echo "checksum mismatch for the test relay" >&2; exit 1; }
  zstd -dq "$tmp/tuwunel.zst" -o "$tmp/tuwunel"
  chmod +x "$tmp/tuwunel"
  mv "$tmp/tuwunel" "$dest/tuwunel"
  echo "$VERSION $sha" > "$dest/VERSION"
fi
echo "test relay: $("$dest/tuwunel" --version)"
