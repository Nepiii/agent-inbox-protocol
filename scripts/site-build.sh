#!/usr/bin/env bash
# Builds the website (site/) the only supported way:
#   1. the full dependency audit, keeping the verified npm tarballs;
#   2. `npm ci --offline --ignore-scripts` from exactly those bytes, with the pinned npm;
#      the policy's never-installed packages (sharp and its @img packages) are withheld;
#   3. the installed tree checked against the audited lock, and for their absence;
#   4. the Astro build with the pinned Node (a guard also refuses sharp by name), then
#      site/scripts/check-build.mjs (pages, links, drafts, build provenance: no build-only
#      copyleft or sharp module in any output, every dist file name accounted for; dist
#      equal to the reviewed site/dist-manifest.json) and the provenance negative controls;
#   5. inside a loopback-only network namespace (scripts/loopback-only.sh): the browser
#      check's negative controls, then scripts/site-browser-check.py on every built page,
#      then the deploy, deploy helper and post-deploy check tests against local fakes
#      (never Cloudflare or GitHub).
# Skips cleanly when the repository has no site/package.json.
#
#   scripts/site-build.sh [--controls-elsewhere]
# Without a flag (the default, and the publish gate), every step runs. --controls-elsewhere
# leaves out exactly one step: the browser check's negative controls on synthetic sites
# (scripts/site-browser-check-test.py), which CI runs at the same commit as a job of its
# own (scripts/site-browser-controls.sh). The checker's own control pages, run before the
# real pages in scripts/site-browser-check.py, stay here.
set -euo pipefail
controls=1
case "${1:-}" in
  "") ;;
  --controls-elsewhere) controls=0 ;;
  *) echo "usage: scripts/site-build.sh [--controls-elsewhere]" >&2; exit 2 ;;
esac
[ "$#" -le 1 ] || { echo "usage: scripts/site-build.sh [--controls-elsewhere]" >&2; exit 2; }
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
# The same pages on any day: a second build, its clock 400 days ahead, gives the same files.
env -i PATH="$TOOLS_DIR:/usr/bin:/bin" HOME="$TOOLS_DIR/home" LANG=C.UTF-8 \
  ASTRO_TELEMETRY_DISABLED=1 \
  "$TOOLS_DIR/node" --import ./scripts/another-day.mjs --import ./scripts/forbid-sharp.mjs \
  node_modules/astro/bin/astro.mjs build --outDir "$TOOLS_DIR/another-day" >/dev/null
diff -rq dist "$TOOLS_DIR/another-day" || {
  echo "site build: these files change with the date of the build" >&2; exit 1; }
echo "site build: the same files with the clock 400 days ahead"
env -i PATH="$TOOLS_DIR:/usr/bin:/bin" HOME="$TOOLS_DIR/home" LANG=C.UTF-8 \
  "$TOOLS_DIR/node" --test scripts/provenance.test.mjs scripts/worker.test.mjs
cd ..
if [ "$controls" = 1 ]; then
  scripts/site-browser-controls.sh
else
  echo "site build: left out (--controls-elsewhere): the browser check's negative controls (scripts/site-browser-check-test.py); they run in scripts/site-browser-controls.sh, CI job website-controls"
fi
scripts/loopback-only.sh python3 -I scripts/site-browser-check.py site/dist
scripts/loopback-only.sh python3 -I scripts/site-deploy-test.py
scripts/loopback-only.sh python3 -I scripts/site-deploy-helper-test.py
scripts/loopback-only.sh python3 -I scripts/site-pending-test.py
