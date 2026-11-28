#!/usr/bin/env bash
# Install the hash-pinned Python test lock into an isolated, project-local
# virtual environment. Wheels only, exact hashes, no dependency resolution
# beyond the lock, public PyPI only. Usage: python-locked-install.sh LOCK [VENV]
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
lock="${1:?usage: python-locked-install.sh LOCK [VENV]}"
venv="${2:-.venv-test}"
case "$venv" in /*|*..*) echo "the virtual environment must be a path inside the repository" >&2; exit 1 ;; esac
git ls-files --error-unmatch -- "$lock" >/dev/null 2>&1 || { echo "$lock is not a tracked lockfile" >&2; exit 1; }
here="$(dirname "${BASH_SOURCE[0]}")"
# shellcheck source=scripts/tools.sh
source "$here/tools.sh"
trap 'rm -rf "$TOOLS_DIR"' EXIT
install_pip
python3 -I -m venv --without-pip --clear "$venv"
pip=("$venv/bin/python" -I "$TOOLS_DIR/pip.whl/pip" --isolated --disable-pip-version-check --no-input)
PIP_CONFIG_FILE=/dev/null "${pip[@]}" install --no-cache-dir --require-hashes --no-deps \
  --only-binary :all: --index-url https://pypi.org/simple -r "$lock"
"${pip[@]}" check
echo "locked install complete in $venv"
