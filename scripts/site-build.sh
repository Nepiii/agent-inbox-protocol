#!/usr/bin/env bash
# Builds the website (site/) the only supported way:
#   1. the full dependency audit, keeping the verified npm tarballs;
#   2. `npm ci --offline --ignore-scripts` from exactly those bytes, with the pinned npm;
#   3. the installed tree checked against the audited lock;
#   4. the Astro build with the pinned Node, failing if sharp is loaded, then
#      site/scripts/check-build.mjs (pages, links, drafts, build provenance: no build-only
#      copyleft or sharp module in any output, every dist file accounted for) and the
#      provenance negative controls;
#   5. scripts/site-browser-check.py: every page loaded in headless Chrome from a loopback
#      server; any request a page makes to another origin, or any cookie, fails.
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
  ASTRO_TELEMETRY_DISABLED=1 \
  "$TOOLS_DIR/node" --import ./scripts/forbid-sharp.mjs node_modules/astro/bin/astro.mjs build
env -i PATH="$TOOLS_DIR:/usr/bin:/bin" HOME="$TOOLS_DIR/home" LANG=C.UTF-8 \
  "$TOOLS_DIR/node" scripts/check-build.mjs
env -i PATH="$TOOLS_DIR:/usr/bin:/bin" HOME="$TOOLS_DIR/home" LANG=C.UTF-8 \
  "$TOOLS_DIR/node" --test scripts/provenance.test.mjs
cd ..
python3 -I scripts/site-browser-check.py site/dist
