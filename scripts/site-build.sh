#!/usr/bin/env bash
# Builds the website (site/) the only supported way:
#   1. the full dependency audit, keeping the verified npm tarballs;
#   2. `npm ci --offline --ignore-scripts` from exactly those bytes, with the pinned npm;
#   3. the installed tree checked against the audited lock;
#   4. the Astro build with the pinned Node, failing if sharp is loaded, then
#      site/scripts/check-build.mjs (third-party requests, links, drafts, copyleft files).
# Skips cleanly when the repository has no site/package.json.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$(git rev-parse --show-toplevel)"
"$here/disk-guard.sh"
if ! git ls-files --error-unmatch site/package.json >/dev/null 2>&1; then
  echo "site build: no site/package.json tracked; nothing to build"
  exit 0
fi
TOOLS_DIR="$(mktemp -d)"
export TOOLS_DIR
trap 'rm -rf "$TOOLS_DIR"' EXIT
python3 -I scripts/dependency_audit.py --root . --tools-dir "$TOOLS_DIR" --install-npm
cd site
env -i PATH="$TOOLS_DIR:/usr/bin:/bin" HOME="$TOOLS_DIR/home" LANG=C.UTF-8 \
  ASTRO_TELEMETRY_DISABLED=1 SITE_URL="${SITE_URL:-}" REQUIRE_SITE_URL="${REQUIRE_SITE_URL:-}" \
  "$TOOLS_DIR/node" --import ./scripts/forbid-sharp.mjs node_modules/astro/bin/astro.mjs build
env -i PATH="$TOOLS_DIR:/usr/bin:/bin" HOME="$TOOLS_DIR/home" LANG=C.UTF-8 \
  SITE_URL="${SITE_URL:-}" REQUIRE_SITE_URL="${REQUIRE_SITE_URL:-}" \
  "$TOOLS_DIR/node" scripts/check-build.mjs
