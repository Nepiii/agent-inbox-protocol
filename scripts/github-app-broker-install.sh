#!/usr/bin/env bash
# Installs the GitHub App token broker (scripts/github-app-token.py) and its adapters
# (scripts/github-app-adapters.py) on the team's machine, then, one at a time, the two Infisical
# credentials it reads. Run by the owner, as root, from a root-owned staging directory holding
# only this script and the two programs, downloaded at one approved commit and checked against
# published SHA-256 digests (the owner's steps). Never from a checkout the seats can write: root
# would run and copy whatever is there.
#
#   sudo <staging>/github-app-broker-install.sh <repo_id> <agents_app_id> <agents_installation_id> \
#        <review_app_id> <review_installation_id> <infisical_project_id>
#   sudo <staging>/github-app-broker-install.sh --token agents|review
#
# The first form changes nothing on GitHub and reads no secret. What it does, and nothing else:
#   - the account aip-github (system, no login shell, no home of its own);
#   - /var/lib/aip-github (aip-github, 0700), where the two Infisical credentials go;
#   - /etc/aip-github/config.json (root, 0644): the API host, the repository ID, and per App its
#     IDs and Infisical coordinates (env prod, paths /github-apps/agents and /github-apps/review);
#   - /usr/local/bin/aip-gh-token and /usr/local/bin/aip-gh-adapter (root, 0755), copied from
#     this staging directory;
#   - /etc/sudoers.d/aip-github (root, 0440, checked with visudo first): the seats' user may run
#     exactly `aip-gh-token agents` and `aip-gh-token review` as aip-github, with a reset
#     environment and no input or output logging.
# Re-running it replaces these files with the staging directory's versions.
#
# The second form reads one App's Infisical machine-identity token from the terminal, without
# echo, and puts it at /var/lib/aip-github/infisical-token-<app> (aip-github, 0600). Only as a
# new file: if anything is already there, it is left as it is and nothing is written. The token
# never appears in a command line, the shell history, a shell trace or the output. Use a private
# terminal that is not being recorded.
set -euo pipefail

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

# install_token DIR APP TOKEN OWNER: puts TOKEN at DIR/infisical-token-APP, owned by OWNER, 0600.
# DIR must be a real directory (not a link) of OWNER's, mode 0700. Nothing may be at the target,
# not even a dangling link; whatever is there is left unchanged.
# The token is written in a fresh staging directory beside DIR, which only the caller can reach,
# so nothing OWNER controls can redirect the write. It is published with an exclusive hard link
# (link(2), which refuses an occupied destination and never follows or replaces what is there),
# and the staging link is removed only after the target is confirmed to be that same file. DIR
# must be the same directory (device and inode, still OWNER's, 0700, not a link) before and after,
# and every directory above it must be one only root (or the caller) controls (trusted_parents),
# so its name cannot be substituted meanwhile.
# The end state must be a regular file, one link, OWNER's, mode 0600, the staged inode. Any
# other outcome stops with the target as it is. Returns 2 for a bad argument, 1 for a refused
# or unexpected state.
install_token() {
  local dir="$1" app="$2" token="$3" owner="$4" target stage staged ino dir_id got
  case "$app" in agents|review) ;; *) echo "no such App: $app (agents or review)" >&2; return 2 ;; esac
  [[ "$token" =~ ^[A-Za-z0-9._-]{20,4096}$ ]] || {
    echo "not an Infisical token (20 to 4096 letters, digits, '.', '_' or '-'); nothing written" >&2; return 2; }
  case "$dir" in /*) ;; *) echo "not an absolute path: $dir" >&2; return 2 ;; esac
  trusted_parents "$dir" || return 1
  token_dir_ok "$dir" "$owner" || return 1
  dir_id="$(stat -c '%d:%i' "$dir")"
  target="$dir/infisical-token-$app"
  if [ -e "$target" ] || [ -L "$target" ]; then
    echo "already there, left unchanged: $target (to replace it, remove it first)" >&2; return 1
  fi
  stage="$(mktemp -d "$(dirname "$dir")/.aip-token.XXXXXX")" || return 1
  staged="$stage/token"
  if ! [ "$(stat -c %d "$stage")" = "${dir_id%%:*}" ] \
     || ! ( umask 077 && printf '%s\n' "$token" > "$staged" ) \
     || ! chown "$owner:" "$staged" || ! chmod 0600 "$staged"; then
    rm -rf "$stage"; echo "could not stage the token beside $dir; nothing written" >&2; return 1
  fi
  ino="$(stat -c %i "$staged")"
  before_publish "$target"
  if ! ln -T -- "$staged" "$target" 2>/dev/null; then
    rm -rf "$stage"
    if [ -e "$target" ] || [ -L "$target" ]; then
      echo "refused: something appeared at $target meanwhile; left unchanged, nothing written" >&2
    else
      echo "could not publish $target (an I/O or file system error); nothing written, stop and report it" >&2
    fi
    return 1
  fi
  # Published: the target and the staging link are one file (two links) until the second goes.
  got="$(stat -c '%F|%h|%U|%a|%i' "$target" 2>/dev/null)" || got=missing
  if [ "$got" != "regular file|2|$owner|600|$ino" ] || ! token_dir_ok "$dir" "$owner" \
     || [ "$(stat -c '%d:%i' "$dir")" != "$dir_id" ]; then
    rm -rf "$stage"; echo "unexpected state at $target ($got); left as it is, stop and report it" >&2; return 1
  fi
  if ! rm -f -- "$staged" || ! rmdir "$stage"; then
    echo "could not remove the staging directory $stage; stop and report it" >&2; return 1
  fi
  got="$(stat -c '%F|%h|%U|%a|%i' "$target" 2>/dev/null)" || got=missing
  [ "$got" = "regular file|1|$owner|600|$ino" ] || {
    echo "unexpected state at $target ($got); left as it is, stop and report it" >&2; return 1; }
}

# The state directory's ancestors, from its parent up to /: each a real directory (not a
# link), owned by root or by the caller (as root: by root only), with no group or other write.
# So the directory's owner (the broker) can change files inside it but cannot substitute the
# directory itself, between the checks or during publishing.
trusted_parents() {
  local p uid
  uid="$(id -u)"
  p="$(dirname "$1")"
  while :; do
    if [ -L "$p" ] || [ ! -d "$p" ]; then echo "not a real directory: $p" >&2; return 1; fi
    case "$(stat -c %u "$p")" in 0|"$uid") ;; *) echo "not owned by root: $p" >&2; return 1 ;; esac
    case "$(stat -c %A "$p")" in ?????w????|????????w?) echo "writable by others: $p" >&2; return 1 ;; esac
    [ "$p" = / ] && break
    p="$(dirname "$p")"
  done
}

# The state directory: a real directory (not a link) of OWNER's, mode 0700.
token_dir_ok() {
  if [ -L "$1" ] || [ ! -d "$1" ]; then echo "not a directory: $1" >&2; return 1; fi
  [ "$(stat -c '%U %a' "$1")" = "$2 700" ] || { echo "$1 must be $2's, mode 0700 (run the install first)" >&2; return 1; }
}

# Called just before publishing, with the target path; nothing here. The self-test redefines it
# to make something appear at the target after the early check.
before_publish() { :; }

# token_mode DIR APP OWNER: the --token path. Shell tracing goes off first and stays off until
# exit, so the token is never expanded into a trace; the token is read from the terminal without
# echo and handed to install_token.
token_mode() {
  { set +x; } 2>/dev/null
  local dir="$1" app="$2" owner="$3" token=""
  case "$app" in agents|review) ;; *) echo "no such App: $app (agents or review)" >&2; return 2 ;; esac
  [ -t 0 ] || { echo "--token reads the token from a terminal" >&2; return 2; }
  IFS= read -rs -p "Paste the aip-github-$app machine-identity token, then Enter (not shown): " token \
    || { echo >&2; echo "no token read; nothing written" >&2; return 2; }
  echo >&2
  install_token "$dir" "$app" "$token" "$owner" || return $?
  echo "installed: $dir/infisical-token-$app ($owner, 0600)"
}

main() {
  export PATH=/usr/sbin:/usr/bin:/sbin:/bin
  umask 022
  [ "$(id -u)" = 0 ] || { echo "run as root" >&2; exit 1; }
  local mode=install
  if [ "$#" = 2 ] && [ "$1" = --token ]; then
    mode=token
  elif [ "$#" != 6 ]; then
    sed -n '9,11p' "$0" >&2; exit 2
  fi

  local here f prog
  here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
  for f in "$here" "$here/github-app-token.py" "$here/github-app-adapters.py" "$here/github-app-broker-install.sh"; do
    [ ! -L "$f" ] || { echo "a link: $f" >&2; exit 1; }
    root_only "$f"
  done
  for prog in /usr/bin/python3 /usr/bin/openssl /usr/bin/infisical /usr/bin/gh /usr/bin/sudo /usr/bin/git; do
    [ -x "$prog" ] || { echo "missing: $prog" >&2; exit 1; }
    root_only "$(readlink -f "$prog")"
  done

  if [ "$mode" = token ]; then
    token_mode /var/lib/aip-github "$2" aip-github || exit $?
    return
  fi

  local v
  for v in "$@"; do
    [[ "$v" =~ ^[A-Za-z0-9-]{1,64}$ ]] || { echo "not a plain ID: $v" >&2; exit 2; }
  done
  for v in "$1" "$2" "$3" "$4" "$5"; do
    [[ "$v" =~ ^[1-9][0-9]{0,18}$ ]] || { echo "not a numeric ID: $v" >&2; exit 2; }
  done
  local repo_id="$1" agents_app="$2" agents_inst="$3" review_app="$4" review_inst="$5" project="$6"
  local seat_user=comms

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
  echo "installed. Next, as root, each App's Infisical machine-identity token (it reads only that App's key):"
  echo "  bash $here/github-app-broker-install.sh --token agents   # reads only /github-apps/agents AIP_AGENTS_APP_KEY"
  echo "  bash $here/github-app-broker-install.sh --token review   # reads only /github-apps/review AIP_REVIEW_APP_KEY"
}

# Run as a program; the self-test (github-app-broker-install-test.sh) sources it for install_token
# and token_mode.
if [ "${BASH_SOURCE[0]}" = "$0" ]; then main "$@"; fi
