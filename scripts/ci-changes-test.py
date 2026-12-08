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


# Through git (--git, what CI runs): a disposable repository, a base commit, and one branch
# per change. A move counts at both of its paths, so moving a file out of a category is
# never seen only as an addition to another. (branch name, change, rust runs, website runs)
GIT_CASES = [
    ("move-cli-docs-into-src", ("mv", "docs/cli.md", "src/cli.md"), True, True),
    ("move-src-into-docs", ("mv", "src/lib.rs", "docs/lib.md"), True, True),
    ("move-site-into-tests", ("mv", "site/page.astro", "tests/page.astro"), True, True),
    ("add-src-file", ("add", "src/new.rs"), True, False),
    ("modify-src-file", ("edit", "src/lib.rs"), True, False),
    ("add-site-file", ("add", "site/new.astro"), False, True),
    ("modify-guide", ("edit", "docs/guide/start.md"), False, True),
    # Read as one path (NUL-delimited), and a name with a control character is unknown to
    # every list: both run.
    ("name-with-newline", ("add", "site/odd\nname.astro"), True, True),
]


def git_cases(failures):
    import tempfile
    with tempfile.TemporaryDirectory() as tmp:
        def git(*args):
            subprocess.run(["git", "-C", tmp, "-c", "user.name=synthetic", "-c",
                            "user.email=synthetic@example.invalid", *args],
                           check=True, capture_output=True)
        git("init", "-q", "-b", "base")
        root = Path(tmp)
        for name, text in [("docs/cli.md", "cli\n"), ("docs/guide/start.md", "start\n"),
                           ("src/lib.rs", "// lib\n" * 20), ("site/page.astro", "page\n" * 20)]:
            (root / name).parent.mkdir(parents=True, exist_ok=True)
            (root / name).write_text(text)
        git("add", "-A")
        git("commit", "-q", "-m", "base")
        for branch, change, rust, website in GIT_CASES:
            git("checkout", "-q", "-b", branch, "base")
            kind, *paths = change
            if kind == "mv":
                (root / paths[1]).parent.mkdir(parents=True, exist_ok=True)
                git("mv", paths[0], paths[1])
            elif kind == "add":
                (root / paths[0]).parent.mkdir(parents=True, exist_ok=True)
                (root / paths[0]).write_text("new\n")
                git("add", "-A")
            else:
                with open(root / paths[0], "a") as f:
                    f.write("more\n")
                git("add", "-A")
            git("commit", "-q", "-m", branch)
            r = subprocess.run([sys.executable, "-I", str(SCRIPT), "--git", "base", branch],
                               cwd=tmp, capture_output=True, text=True)
            got = dict(line.split("=", 1) for line in r.stdout.splitlines()) if r.returncode == 0 else {}
            want = {"rust": str(rust).lower(), "website": str(website).lower()}
            # A move is two changed paths (its old and its new one); anything else is one.
            count = 2 if kind == "mv" else 1
            ok = got == want and f"{count} changed file(s)" in r.stderr
            print(f"{'ok' if ok else 'FAIL'}: git {branch}: {got}")
            if not ok:
                failures.append(f"git {branch}: got {got}, want {want}: {r.stderr}")


def main():
    failures = []
    git_cases(failures)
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
    print(f"ci changes self-test: {len(CASES)} path case(s) and {len(GIT_CASES)} git case(s) as expected")
    return 0


if __name__ == "__main__":
    sys.exit(main())
