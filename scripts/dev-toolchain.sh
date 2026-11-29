#!/usr/bin/env bash
# Installs the pinned Rust toolchain INSIDE the project folder (.toolchain/, gitignored).
# Nothing is written to the home directory or a shell profile. The rustup installer is
# checksum-verified here; rustup verifies the toolchain components against the signed
# channel manifest. Usage: scripts/dev-toolchain.sh, then scripts/cargo.sh <args>.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

RUSTUP_VERSION=1.29.3
case "$(uname -m)" in
  x86_64)        triple=x86_64-unknown-linux-gnu;  sha=b1c8cb14e30889e7e2999e6b69e62d9e9b9ffc0f4df8180564d306d9680e6c55 ;;
  aarch64|arm64) triple=aarch64-unknown-linux-gnu; sha=9f608c142e0e38a78957d0661ba1dfaf0b6fb37184cfaa4b9a0aa57af6184282 ;;
  *) echo "unsupported architecture: $(uname -m)" >&2; exit 1 ;;
esac

export RUSTUP_HOME="$PWD/.toolchain/rustup" CARGO_HOME="$PWD/.toolchain/cargo"
mkdir -p "$RUSTUP_HOME" "$CARGO_HOME"

if [ ! -x "$CARGO_HOME/bin/rustup" ]; then
  tmp="$(mktemp -d)"
  trap 'rm -rf "$tmp"' EXIT
  curl -fsSL --retry 3 -o "$tmp/rustup-init" \
    "https://static.rust-lang.org/rustup/archive/${RUSTUP_VERSION}/${triple}/rustup-init"
  echo "$sha  $tmp/rustup-init" | sha256sum -c - >/dev/null \
    || { echo "checksum mismatch for rustup-init" >&2; exit 1; }
  chmod +x "$tmp/rustup-init"
  "$tmp/rustup-init" -y --no-modify-path --default-toolchain none --profile minimal >/dev/null
fi

# Installs exactly the toolchain named in rust-toolchain.toml.
"$CARGO_HOME/bin/rustup" show active-toolchain >/dev/null 2>&1 || "$CARGO_HOME/bin/rustup" toolchain install
"$CARGO_HOME/bin/cargo" --version
