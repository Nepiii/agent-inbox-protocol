# shellcheck shell=bash
# Sourced by scripts/test-relay.sh and scripts/dev-relay.sh, from the project root: the
# pinned test relay and the checks that come before anything in .relay is read or run.
# Not a command of its own.
#
# The relay is untrusted by design, but these scripts run its binary as you, in the
# account that also holds the agent's store. So the binary, and every directory from
# it up to .relay, must be yours and writable by you alone, and the binary must be the
# pinned one, checked by its own SHA-256 every time before it runs. Nothing that
# already exists is changed: a check that fails says what to look at and what you
# can do.

RELAY_VERSION=2.1.0
# RELAY_ASSET and RELAY_ASSET_SHA are used by scripts/test-relay.sh, which sources this.
# shellcheck disable=SC2034
case "$(uname -m)" in
  x86_64)
    RELAY_ASSET=release-default-x86_64-v1-linux-gnu
    RELAY_ASSET_SHA=05c686aeae2c8ef01d288de844347c0630cd982862b5f9cbb8972cd20dc424a4
    RELAY_BINARY_SHA=099f497c4dbf5c1a17e750d5040fc4092073ed024d434a0e8c9434aacb51730a ;;
  aarch64|arm64)
    RELAY_ASSET=release-default-aarch64-v8-linux-gnu
    RELAY_ASSET_SHA=9e657ae6b960b93b215f6926e91c02e22fe478576cea765d13a4812f54386049
    RELAY_BINARY_SHA=107647699911998649d462f9d3e6c967d2d34f54a942abc3995ea0a61a4c7303 ;;
  *) echo "unsupported architecture: $(uname -m)" >&2; exit 1 ;;
esac
RELAY_DIR=.relay/tuwunel
RELAY_BINARY=$RELAY_DIR/tuwunel
RELAY_STAMP=$RELAY_DIR/VERSION

relay_refuse() {
  echo "$1" >&2
  echo "  check (read-only): stat -c '%U %a %F %n' .relay $RELAY_DIR $RELAY_BINARY $RELAY_STAMP" >&2
  echo "  then, your choice: if the files are yours and unchanged, chmod go-w the paths listed;" >&2
  echo "  or set the install aside (mv $RELAY_DIR $RELAY_DIR.old) and run scripts/test-relay.sh" >&2
  echo "  for a fresh, checksum-verified install. Nothing was changed." >&2
  exit 1
}

# An existing path that is not a link, is yours, and that group and others cannot write.
relay_safe() {
  local path="$1" kind="$2"
  [ ! -L "$path" ] || relay_refuse "$path is a link; the relay is not used."
  case "$kind" in
    dir) [ -d "$path" ] || relay_refuse "$path is not a directory; the relay is not used." ;;
    file) [ -f "$path" ] || relay_refuse "$path is not a regular file; the relay is not used." ;;
  esac
  [ "$(stat -c %u "$path")" = "$(id -u)" ] || relay_refuse "$path is not yours; the relay is not used."
  [ $(( 0$(stat -c %a "$path") & 022 )) = 0 ] \
    || relay_refuse "$path can be written by group or others (mode $(stat -c %a "$path")); the relay is not used."
}

# The installed relay, if any part of it exists: every part present is checked, and the
# binary, if present, must have its pinned SHA-256. Returns 1 only if nothing is
# installed yet.
relay_check_install() {
  [ -e .relay ] || [ -L .relay ] || return 1
  relay_safe .relay dir
  [ -e "$RELAY_DIR" ] || [ -L "$RELAY_DIR" ] || return 1
  relay_safe "$RELAY_DIR" dir
  if [ -e "$RELAY_STAMP" ] || [ -L "$RELAY_STAMP" ]; then relay_safe "$RELAY_STAMP" file; fi
  [ -e "$RELAY_BINARY" ] || [ -L "$RELAY_BINARY" ] || return 1
  relay_safe "$RELAY_BINARY" file
  relay_verify_binary
}

relay_verify_binary() {
  [ "$(sha256sum "$RELAY_BINARY" | cut -d' ' -f1)" = "$RELAY_BINARY_SHA" ] \
    || relay_refuse "$RELAY_BINARY is not the pinned Tuwunel $RELAY_VERSION (its SHA-256 differs); the relay is not used."
}
