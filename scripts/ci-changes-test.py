#!/usr/bin/env python3
"""Self-test for scripts/ci-changes.py: which jobs a pull request's files need.

    python3 -I scripts/ci-changes-test.py
"""
import subprocess
import sys
from pathlib import Path

SCRIPT = Path(__file__).resolve().parent / "ci-changes.py"

# (changed files, rust runs, website runs)
CASES = [
    ([], True, True),
    (["site/src/pages/index.astro"], False, True),
    (["site/dist-manifest.json", "docs/guide/start.md"], False, True),
    (["docs/guide/diagrams/pairing.svg", "README.md"], False, True),
    (["scripts/site-browser-check.py"], False, True),
    (["docs/spec/v0.1/protocol.md"], False, True),
    # The command-line check reads these: the Rust job runs.
    (["docs/cli.md"], True, True),
    (["docs/guide/quickstart.md"], True, True),
    (["docs/guide/agent-quickstart.md", "site/package.json"], True, True),
    # JSON under docs/ is read by the program's tests and by the site.
    (["docs/spec/v0.1/examples/invite.json"], True, True),
    (["docs/spec/v0.1/schemas/agent-tools.json"], True, True),
    # Program-only changes: the website is skipped.
    (["src/cli.rs"], True, False),
    (["src/cli.rs", "tests/cli_binary.rs", "tests/support/pty_prompt.py"], True, False),
    # Both kinds together: both run.
    (["src/cli.rs", "docs/guide/start.md"], True, True),
    # Anything else runs everything.
    (["Cargo.lock"], True, True),
    (["Cargo.toml"], True, True),
    ([".github/workflows/ci.yml"], True, True),
    (["scripts/ci-changes.py"], True, True),
    (["scripts/rust-check.sh"], True, True),
    (["rust-toolchain.toml"], True, True),
    (["THIRD-PARTY-NOTICES"], True, True),
    (["docs/guide/start.txt"], True, True),
    (["sitemap.md/x.rs"], True, True),
    (["srcx/a.rs"], True, True),
    (["site"], True, True),
]


def main():
    failures = []
    for files, rust, website in CASES:
        r = subprocess.run([sys.executable, "-I", str(SCRIPT)], input="\n".join(files) + "\n",
                           capture_output=True, text=True, check=True)
        got = dict(line.split("=", 1) for line in r.stdout.splitlines())
        want = {"rust": str(rust).lower(), "website": str(website).lower()}
        ok = got == want
        print(f"{'ok' if ok else 'FAIL'}: {files}: {got}")
        if not ok:
            failures.append(f"{files}: got {got}, want {want}")
    if failures:
        print("\n".join(failures), file=sys.stderr)
        return 1
    print(f"ci changes self-test: {len(CASES)} case(s) as expected")
    return 0


if __name__ == "__main__":
    sys.exit(main())
