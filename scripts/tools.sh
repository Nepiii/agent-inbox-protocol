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
# The checksum is verified on every call. With TOOL_CACHE_DIR set, an archive
# already in that directory is used instead of the network, and a freshly
# verified download is saved there; a cached file is never trusted unverified.
fetch_verified() {
  local cached=""
  [ -z "${TOOL_CACHE_DIR:-}" ] || cached="$TOOL_CACHE_DIR/$(basename "$1")"
  if [ -n "$cached" ] && [ -f "$cached" ] && [ ! -L "$cached" ]; then
    cp -- "$cached" "$3"
  else
    # At most 4 tries. Each is limited (30 s to connect, TOOLS_FETCH_MAX_TIME seconds in
    # all, 600 by default, at most 3600), so a stalled transfer ends; the waits between
    # tries are fixed here (1, 2 and 4 s) and do not follow anything the server asks for
    # (curl's own retries, which honour Retry-After, are not used). So a download ends
    # within 4 x TOOLS_FETCH_MAX_TIME + 7 s. Retrying never widens what is accepted:
    # whatever arrives is checked against the pinned SHA-256 below, exactly as a first try
    # is, and a download that fails every try fails this script.
    local max_time="${TOOLS_FETCH_MAX_TIME:-600}" try wait_s
    if ! [[ "$max_time" =~ ^[1-9][0-9]{0,3}$ ]] || [ "$max_time" -gt 3600 ]; then
      echo "TOOLS_FETCH_MAX_TIME must be a whole number of seconds from 1 to 3600" >&2
      exit 1
    fi
    for try in 1 2 3 4; do
      # -q first: no user curl configuration (.curlrc), which could otherwise add curl's
      # own retries back, with the server's Retry-After, inside this loop.
      if curl -q -fsSL --connect-timeout 30 --max-time "$max_time" -o "$3" "$1"; then
        break
      fi
      if [ "$try" = 4 ]; then
        echo "download failed after 4 tries: $1" >&2
        exit 1
      fi
      wait_s=$((1 << (try - 1)))
      sleep "$wait_s"
    done
  fi
  echo "$2  $3" | sha256sum -c - >/dev/null || { echo "checksum mismatch for $1" >&2; exit 1; }
  if [ -n "$cached" ] && [ ! -e "$cached" ]; then cp -- "$3" "$cached"; fi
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

install_osv_scanner() {
  local ver=2.7.1 sha a
  case "$ARCH" in
    x86_64)  a=amd64; sha=fb7dab19a8bd9bbe5c3189f09d4b7ee1820c9553a23bac202648a56efd2f6ee8 ;;
    aarch64) a=arm64; sha=983d22fbad9724514e3fcc6acc83b5fa64c5ffa6b0d9f510028f22c1b223ff81 ;;
  esac
  fetch_verified "https://github.com/google/osv-scanner/releases/download/v${ver}/osv-scanner_linux_${a}" "$sha" "$TOOLS_DIR/osv-scanner"
  chmod +x "$TOOLS_DIR/osv-scanner"
}

# Pinned Rust toolchain (cargo + rustc only), unpacked into TOOLS_DIR. It is used
# for `cargo metadata --locked`; nothing is compiled and no rustup state is touched.
install_rust() {
  local ver=1.100.1 date=2026-11-27 cargo_sha rustc_sha triple="${ARCH}-unknown-linux-gnu"
  case "$ARCH" in
    x86_64)
      cargo_sha=f0a81f7ea2e3238e85fadb3b9f5bc03111ed368697a04dd350567f6ed836d638
      rustc_sha=e8e8f0a79da23a7526aea34f2da59e96ea8f51e4ef5e5a3831f71f41e63a495e ;;
    aarch64)
      cargo_sha=c1996df187de68a3b637a211424ad17988c78eed483199067333081f38989ee9
      rustc_sha=1c195c642704e29d908f784e4df6b3fd90bc792f8ac8a1b222b1dfa36c8f9e40 ;;
  esac
  fetch_verified "https://static.rust-lang.org/dist/${date}/cargo-${ver}-${triple}.tar.xz" "$cargo_sha" "$TOOLS_DIR/cargo.txz"
  fetch_verified "https://static.rust-lang.org/dist/${date}/rustc-${ver}-${triple}.tar.xz" "$rustc_sha" "$TOOLS_DIR/rustc.txz"
  mkdir -p "$TOOLS_DIR/rust"
  tar -xJf "$TOOLS_DIR/cargo.txz" -C "$TOOLS_DIR/rust" --strip-components=2 --wildcards '*/cargo/bin/cargo'
  tar -xJf "$TOOLS_DIR/rustc.txz" -C "$TOOLS_DIR/rust" --strip-components=2 --wildcards '*/rustc/bin/rustc' '*/rustc/lib/lib*'
  rm -f "$TOOLS_DIR/cargo.txz" "$TOOLS_DIR/rustc.txz"
  ln -sf "$TOOLS_DIR/rust/bin/cargo" "$TOOLS_DIR/cargo"
  ln -sf "$TOOLS_DIR/rust/bin/rustc" "$TOOLS_DIR/rustc"
}

# Pinned pip, run straight from its wheel (never installed into any environment).
install_pip() {
  fetch_verified "https://files.pythonhosted.org/packages/07/25/ee8c38ae72d66b844ce8eb9711ba905dba21ca1a8a0c960057c41cd23337/pip-26.3-py3-none-any.whl" \
    f3b60b20ffaadd4415ed7957212a38ac63fa4c5fa375bd0f4a797777940fad13 "$TOOLS_DIR/pip.whl"
}

# Pinned Node.js (and its bundled npm) unpacked into TOOLS_DIR. The audit uses npm
# only for an offline `npm ls --package-lock-only`; no package code or script runs.
install_node() {
  local ver=22.23.5 sha a
  case "$ARCH" in
    x86_64)  a=x64;   sha=cdeb8670a0c81f51b4dc4ac61919f9b1ad917b304bf8221eb939570663d240f8 ;;
    aarch64) a=arm64; sha=2babb9eb5264860d540849f4b064a6fbdebcdc323657d9d382ce23d313fd5e09 ;;
  esac
  fetch_verified "https://nodejs.org/dist/v${ver}/node-v${ver}-linux-${a}.tar.xz" "$sha" "$TOOLS_DIR/node.txz"
  mkdir -p "$TOOLS_DIR/node-dist"
  tar -xJf "$TOOLS_DIR/node.txz" -C "$TOOLS_DIR/node-dist" --strip-components=1
  rm -f "$TOOLS_DIR/node.txz"
  # npm starts with `#!/usr/bin/env node`, so the pinned node must be first on PATH.
  ln -sf "$TOOLS_DIR/node-dist/bin/node" "$TOOLS_DIR/node"
  ln -sf "$TOOLS_DIR/node-dist/bin/npm" "$TOOLS_DIR/npm"
}
