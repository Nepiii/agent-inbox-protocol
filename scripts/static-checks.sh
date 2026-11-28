#!/usr/bin/env bash
# Workflow analysis (actionlint) and shell analysis (shellcheck) on tracked files.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
here="$(dirname "${BASH_SOURCE[0]}")"
# shellcheck source=scripts/tools.sh
source "$here/tools.sh"
trap 'rm -rf "$TOOLS_DIR"' EXIT

install_actionlint
install_shellcheck

mapfile -t workflows < <(git ls-files '.github/workflows/*.yml' '.github/workflows/*.yaml')
mapfile -t shells < <(git ls-files '*.sh')
[ "${#workflows[@]}" -gt 0 ] || { echo "no workflows found" >&2; exit 1; }
actionlint -shellcheck="$TOOLS_DIR/shellcheck" "${workflows[@]}"
[ "${#shells[@]}" -eq 0 ] || shellcheck -x "${shells[@]}"
echo "static checks: ${#workflows[@]} workflow(s), ${#shells[@]} shell script(s) clean"
