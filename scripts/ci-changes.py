#!/usr/bin/env python3
"""Which CI jobs a pull request's changed files need (CI speed). Pull requests only:
pushes to main, the daily run and manual runs always run everything.

    git diff --name-only <base>...<head> | python3 -I scripts/ci-changes.py

Prints `rust=true|false` and `website=true|false`, one per line (for $GITHUB_OUTPUT).
A job is skipped only when EVERY changed file is in a list of files it cannot read; any
other file, an empty list, or a file this script does not know, runs both. The lists are
of files that cannot matter, never of files that do, so a new file runs everything until
it is added here on purpose.

- The Rust job (build, tests, clippy, the documented command line, third-party notices)
  is skipped when only website-only files changed: site/ (its manifest included), the
  site's own scripts, and Markdown that neither the program nor its tests read. The
  Markdown the command-line check reads (docs/cli.md and the two quickstarts) always
  runs it. The program and its tests read only JSON under docs/ (examples, schemas), and
  scripts other than the site's.
- The website job (npm install, build, browser checks, deploy tests) is skipped when
  only the program's sources and tests changed (src/, tests/). The site reads docs/, the
  root Markdown, Cargo.lock (its dependency audit) and scripts, never src/ or tests/.

The repository checks, the secret scan, the dependency audit and acceptance always run.
"""
import re
import sys

CLI_DOCS = {"docs/cli.md", "docs/guide/quickstart.md", "docs/guide/agent-quickstart.md"}

WEBSITE_ONLY = (
    re.compile(r"site/.+"),
    re.compile(r"scripts/site-[^/]+"),
    re.compile(r"docs/(?:.+/)?[^/]+\.md"),
    re.compile(r"docs/guide/diagrams/[^/]+"),
    re.compile(r"[^/]+\.md"),
)

PROGRAM_ONLY = (
    re.compile(r"src/.+"),
    re.compile(r"tests/.+"),
)


def website_only(path):
    return path not in CLI_DOCS and any(p.fullmatch(path) for p in WEBSITE_ONLY)


def program_only(path):
    return any(p.fullmatch(path) for p in PROGRAM_ONLY)


def decide(paths):
    paths = [p for p in paths if p]
    if not paths:
        return {"rust": True, "website": True}
    return {
        "rust": not all(website_only(p) for p in paths),
        "website": not all(program_only(p) for p in paths),
    }


def main():
    paths = sys.stdin.read().splitlines()
    result = decide(paths)
    for job in ("rust", "website"):
        print(f"{job}={'true' if result[job] else 'false'}")
    print(f"ci changes: {len([p for p in paths if p])} changed file(s); "
          f"rust {'runs' if result['rust'] else 'skipped'}, "
          f"website {'runs' if result['website'] else 'skipped'}", file=sys.stderr)
    return 0


if __name__ == "__main__":
    sys.exit(main())
