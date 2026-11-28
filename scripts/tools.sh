#!/usr/bin/env bash
# Sourced helper: install pinned, checksum-verified tool binaries on Linux
# (x86_64 for CI, aarch64 for local runs). Never trusts an unverified download.
set -euo pipefail

TOOLS_DIR="${TOOLS_DIR:-$(mktemp -d)}"
export TOOLS_DIR
PATH="$TOOLS_DIR:$PATH"

case "$(uname -m)" in
  x86_64)  ARCH=x86_64 ;;
  aarch64|arm64) ARCH=aarch64 ;;
  *) echo "unsupported architecture: $(uname -m)" >&2; exit 1 ;;
esac

# fetch_verified URL SHA256 DEST_ARCHIVE
fetch_verified() {
  curl -fsSL --retry 3 -o "$3" "$1"
  echo "$2  $3" | sha256sum -c - >/dev/null || { echo "checksum mismatch for $1" >&2; exit 1; }
}

install_gitleaks() {
  local ver=8.30.1 sha a
  case "$ARCH" in
    x86_64)  a=x64;   sha=551f6fc83ea457d62a0d98237cbad105af8d557003051f41f3e7ca7b3f2470eb ;;
    aarch64) a=arm64; sha=e4a487ee7ccd7d3a7f7ec08657610aa3606637dab924210b3aee62570fb4b080 ;;
  esac
  fetch_verified "https://github.com/gitleaks/gitleaks/releases/download/v${ver}/gitleaks_${ver}_linux_${a}.tar.gz" "$sha" "$TOOLS_DIR/gl.tgz"
  tar -xzf "$TOOLS_DIR/gl.tgz" -C "$TOOLS_DIR" gitleaks
}

install_actionlint() {
  local ver=1.7.12 sha a
  case "$ARCH" in
    x86_64)  a=amd64; sha=8aca8db96f1b94770f1b0d72b6dddcb1ebb8123cb3712530b08cc387b349a3d8 ;;
    aarch64) a=arm64; sha=325e971b6ba9bfa504672e29be93c24981eeb1c07576d730e9f7c8805afff0c6 ;;
  esac
  fetch_verified "https://github.com/rhysd/actionlint/releases/download/v${ver}/actionlint_${ver}_linux_${a}.tar.gz" "$sha" "$TOOLS_DIR/al.tgz"
  tar -xzf "$TOOLS_DIR/al.tgz" -C "$TOOLS_DIR" actionlint
}

install_shellcheck() {
  local ver=0.11.0 sha
  case "$ARCH" in
    x86_64)  sha=8c3be12b05d5c177a04c29e3c78ce89ac86f1595681cab149b65b97c4e227198 ;;
    aarch64) sha=12b331c1d2db6b9eb13cfca64306b1b157a86eb69db83023e261eaa7e7c14588 ;;
  esac
  fetch_verified "https://github.com/koalaman/shellcheck/releases/download/v${ver}/shellcheck-v${ver}.linux.${ARCH}.tar.xz" "$sha" "$TOOLS_DIR/sc.txz"
  tar -xJf "$TOOLS_DIR/sc.txz" -C "$TOOLS_DIR" --strip-components=1 "shellcheck-v${ver}/shellcheck"
}
