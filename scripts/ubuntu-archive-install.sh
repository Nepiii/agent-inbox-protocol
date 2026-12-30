#!/usr/bin/env bash
# Installs packages on a hosted Ubuntu runner from the Ubuntu archive only.
# Usage: scripts/ubuntu-archive-install.sh <package>...
#
# The runner image also lists third-party package sources. A plain `apt-get update` reads
# those too, so one that is down fails the job, and what is installed could come from it.
# Here apt gets its own source list (the Ubuntu archive, checked against Ubuntu's archive
# key and no other) and its own, empty index folder: no other source is read at all. The
# runner's own configuration is not changed. At the end, each installed version must be one
# the archive offers, also when the image already had the package.
set -euo pipefail

fail() { echo "ubuntu-archive-install: $*" >&2; exit 1; }

# Writes apt's source list and configuration into the directory $1, for the Ubuntu release
# $2 (its code name) and the architecture $3.
write_config() {
  local dir="$1" release="$2" arch="$3" key=/usr/share/keyrings/ubuntu-archive-keyring.gpg suite
  [[ "$release" =~ ^[a-z]+$ ]] || fail "not an Ubuntu code name: '$release'"
  [ -f "$key" ] || fail "Ubuntu's archive key is missing: $key"
  # Mirrors in the order they are tried. What they serve is checked against the key. A file
  # one mirror does not give comes from the next, so nothing is asked twice of the same one:
  # with apt's retries, a mirror that is down held the update for minutes.
  case "$arch" in
    amd64)
      printf '%s\tpriority:%s\n' http://azure.archive.ubuntu.com/ubuntu/ 1 \
        http://archive.ubuntu.com/ubuntu/ 2 http://security.ubuntu.com/ubuntu/ 3 ;;
    arm64)
      printf '%s\tpriority:%s\n' http://azure.ports.ubuntu.com/ubuntu-ports/ 1 \
        http://ports.ubuntu.com/ubuntu-ports/ 2 ;;
    *) fail "no Ubuntu archive is listed here for '$arch'" ;;
  esac > "$dir/mirrors.txt"
  # No arch= here: it would shut out the build variant a runner uses (amd64v3 on 26.04), and
  # the package it already has would count as a downgrade.
  for suite in "$release" "$release-updates" "$release-security"; do
    echo "deb [signed-by=$key] mirror+file:$dir/mirrors.txt $suite main universe"
  done > "$dir/ubuntu.list"
  mkdir -p "$dir/lists/partial"
  cat > "$dir/apt.conf" <<CONF
Dir::Etc::sourcelist "$dir/ubuntu.list";
Dir::Etc::sourceparts "-";
Dir::State::lists "$dir/lists";
Dir::Cache::pkgcache "";
Dir::Cache::srcpkgcache "";
Acquire::Retries "0";
Acquire::http::Timeout "10";
Acquire::Languages "none";
Acquire::AllowInsecureRepositories "false";
APT::Get::AllowUnauthenticated "false";
CONF
}

# Fails unless the installed version of the package $2 is one the sources in $1 offer.
check_origin() {
  local installed offered
  installed="$(dpkg-query -W -f='${Version}' "$2")" || fail "$2 is not installed"
  offered="$(apt-cache -c "$1/apt.conf" madison "$2" | cut -d'|' -f2 | tr -d ' ')"
  [ -n "$installed" ] || fail "$2 has no installed version"
  grep -qxF -- "$installed" <<< "$offered" \
    || fail "$2 $installed is installed, and the Ubuntu archive does not offer that version"
  echo "$2 $installed: offered by the Ubuntu archive"
}

# Sourced by the tests (scripts/ubuntu-archive-install-test.sh): the functions only.
if [ "${BASH_SOURCE[0]}" != "$0" ]; then
  return 0
fi

[ $# -gt 0 ] || fail "usage: scripts/ubuntu-archive-install.sh <package>..."
for package in "$@"; do
  [[ "$package" =~ ^[a-z0-9][a-z0-9.+-]*$ ]] || fail "not a package name: '$package'"
done
# shellcheck source=/dev/null
. /etc/os-release
[ "${ID:-}" = ubuntu ] || fail "this is not Ubuntu"
dir="$(mktemp -d)"
trap 'sudo rm -rf "$dir"' EXIT
chmod 755 "$dir" # apt drops to its own user to fetch
write_config "$dir" "$VERSION_CODENAME" "$(dpkg --print-architecture)"
sudo apt-get -c "$dir/apt.conf" update -q --error-on=any
apt-cache -c "$dir/apt.conf" policy "$@"
sudo apt-get -c "$dir/apt.conf" install -y --no-install-recommends "$@"
for package in "$@"; do check_origin "$dir" "$package"; done
