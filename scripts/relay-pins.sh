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

RELAY_VERSION=1.9.4
# RELAY_ASSET and RELAY_ASSET_SHA are used by scripts/test-relay.sh, which sources this.
# shellcheck disable=SC2034
case "$(uname -m)" in
  x86_64)
    RELAY_ASSET=release-all-x86_64-v1-linux-gnu
    RELAY_ASSET_SHA=78628e6d13deda9e4832aeb93f2d10332e3c4e70a8815b45e6ef773404edd5a3
    RELAY_BINARY_SHA=8e9a5873d8a2cea62c808106426fbeae16bf49333089f1eb2adec9fd3d6e0b2b ;;
  aarch64|arm64)
    RELAY_ASSET=release-all-aarch64-v8-linux-gnu
    RELAY_ASSET_SHA=67295bb052d5973e51ce63620bbb0d7864cced19f7ad3018b1fc6e10062b97f7
    RELAY_BINARY_SHA=8dd2d2f106080c8115e327649e2f1b8df597cbd3a06b7e6d4d992ee0b18f7c79 ;;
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
