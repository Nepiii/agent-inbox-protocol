#!/usr/bin/env bash
# Scans the full git history with a pinned, checksum-verified gitleaks.
set -euo pipefail
VER=8.30.1
SHA=551f6fc83ea457d62a0d98237cbad105af8d557003051f41f3e7ca7b3f2470eb
tmp="$(mktemp -d)"; trap 'rm -rf "$tmp"' EXIT
curl -fsSL -o "$tmp/gl.tgz" "https://github.com/gitleaks/gitleaks/releases/download/v${VER}/gitleaks_${VER}_linux_x64.tar.gz"
echo "${SHA}  $tmp/gl.tgz" | sha256sum -c -
tar -xzf "$tmp/gl.tgz" -C "$tmp" gitleaks
"$tmp/gitleaks" git --redact --no-banner --exit-code 1 .
