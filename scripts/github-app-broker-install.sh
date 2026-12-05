#!/usr/bin/env bash
# Installs the GitHub App token broker (scripts/github-app-token.py) and its adapters
# (scripts/github-app-adapters.py) on the team's machine. Run by the owner, as root, from a
# root-owned staging directory holding only this script and the two programs, downloaded at one
# approved commit and checked against published SHA-256 digests (the owner's steps). Never from
# a checkout the seats can write: root would run and copy whatever is there.
# It changes nothing on GitHub and reads no secret: the two Infisical credentials are put in
# place afterwards by the owner, one per App, at the paths printed at the end.
#
#   sudo <staging>/github-app-broker-install.sh <repo_id> <agents_app_id> <agents_installation_id> \
#        <review_app_id> <review_installation_id> <infisical_project_id>
#
# What it does, and nothing else:
#   - the account aip-github (system, no login shell, no home of its own);
#   - /var/lib/aip-github (aip-github, 0700), where the two Infisical credentials go (0600 each);
#   - /etc/aip-github/config.json (root, 0644): the API host, the repository ID, and per App its
#     IDs and Infisical coordinates (env prod, paths /github-apps/agents and /github-apps/review);
#   - /usr/local/bin/aip-gh-token and /usr/local/bin/aip-gh-adapter (root, 0755), copied from
#     this staging directory;
#   - /etc/sudoers.d/aip-github (root, 0440, checked with visudo first): the seats' user may run
#     exactly `aip-gh-token agents` and `aip-gh-token review` as aip-github, with a reset
#     environment and no input or output logging.
# Re-running it replaces these files with the staging directory's versions.
set -euo pipefail
export PATH=/usr/sbin:/usr/bin:/sbin:/bin
umask 022
[ "$(id -u)" = 0 ] || { echo "run as root" >&2; exit 1; }
[ "$#" = 6 ] || { sed -n '10,11p' "$0" >&2; exit 2; }
for v in "$@"; do
  [[ "$v" =~ ^[A-Za-z0-9-]{1,64}$ ]] || { echo "not a plain ID: $v" >&2; exit 2; }
done
for v in "$1" "$2" "$3" "$4" "$5"; do
  [[ "$v" =~ ^[1-9][0-9]{0,18}$ ]] || { echo "not a numeric ID: $v" >&2; exit 2; }
done
repo_id="$1" agents_app="$2" agents_inst="$3" review_app="$4" review_inst="$5" project="$6"
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
seat_user=comms

# Root-controlled: this directory, the files copied from it, and every program the broker or
# the adapters run (owned by root, no group or other write on them or their directories).
root_only() {
  local p="$1"
  while :; do
    [ "$(stat -c %u "$p")" = 0 ] || { echo "not root-owned: $p" >&2; exit 1; }
    case "$(stat -c %A "$p")" in ?????w????|????????w?) echo "writable by others: $p" >&2; exit 1 ;; esac
    [ "$p" = / ] && break
    p="$(dirname "$p")"
  done
}
for f in "$here" "$here/github-app-token.py" "$here/github-app-adapters.py" "$here/github-app-broker-install.sh"; do
  [ ! -L "$f" ] || { echo "a link: $f" >&2; exit 1; }
  root_only "$f"
done
for prog in /usr/bin/python3 /usr/bin/openssl /usr/bin/infisical /usr/bin/gh /usr/bin/sudo /usr/bin/git; do
  [ -x "$prog" ] || { echo "missing: $prog" >&2; exit 1; }
  root_only "$(readlink -f "$prog")"
done

id aip-github >/dev/null 2>&1 || useradd --system --no-create-home --home-dir /var/lib/aip-github \
  --shell /usr/sbin/nologin aip-github
install -d -o aip-github -g aip-github -m 0700 /var/lib/aip-github
install -d -o root -g root -m 0755 /etc/aip-github
tmp="$(mktemp)"
trap 'rm -f "$tmp"' EXIT
python3 -I - "$repo_id" "$agents_app" "$agents_inst" "$review_app" "$review_inst" "$project" > "$tmp" <<'PY'
import json, sys
repo, a_app, a_inst, r_app, r_inst, project = sys.argv[1:]
coords = lambda app: {"project_id": project, "environment": "prod", "path": f"/github-apps/{app}"}
print(json.dumps({"api": "https://api.github.com", "repo_id": int(repo), "apps": {
    "agents": {"app_id": int(a_app), "installation_id": int(a_inst), "infisical": coords("agents")},
    "review": {"app_id": int(r_app), "installation_id": int(r_inst), "infisical": coords("review")}}}, indent=2))
PY
install -o root -g root -m 0644 "$tmp" /etc/aip-github/config.json
install -o root -g root -m 0755 "$here/github-app-token.py" /usr/local/bin/aip-gh-token
install -o root -g root -m 0755 "$here/github-app-adapters.py" /usr/local/bin/aip-gh-adapter
cat > "$tmp" <<EOF
# The GitHub App token broker (scripts/github-app-broker-install.sh). Two exact commands only.
Defaults!/usr/local/bin/aip-gh-token env_reset, !setenv, !log_input, !log_output
$seat_user ALL=(aip-github) NOPASSWD: /usr/local/bin/aip-gh-token agents, /usr/local/bin/aip-gh-token review
EOF
visudo -cf "$tmp" >/dev/null
install -o root -g root -m 0440 "$tmp" /etc/sudoers.d/aip-github
echo "installed. Next, as root, one Infisical machine-identity token per App, readable by aip-github only:"
echo "  /var/lib/aip-github/infisical-token-agents   (aip-github, 0600): reads only /github-apps/agents AIP_AGENTS_APP_KEY"
echo "  /var/lib/aip-github/infisical-token-review   (aip-github, 0600): reads only /github-apps/review AIP_REVIEW_APP_KEY"
