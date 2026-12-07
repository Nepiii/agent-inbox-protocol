#!/usr/bin/env python3
"""Self-test for scripts/crate-archives.py, on synthetic archives and a synthetic lock.

    python3 -I scripts/crate-archives-test.py
"""
import hashlib
import os
import subprocess
import sys
import tempfile
from pathlib import Path

SCRIPT = Path(__file__).resolve().parent / "crate-archives.py"
SOURCE = "registry+https://github.com/rust-lang/crates.io-index"


def lock_for(packages):
    parts = ["# synthetic\nversion = 4\n"]
    for name, version, data in packages:
        parts.append(
            f'\n[[package]]\nname = "{name}"\nversion = "{version}"\nsource = "{SOURCE}"\n'
            f'checksum = "{hashlib.sha256(data).hexdigest()}"\n'
        )
    parts.append('\n[[package]]\nname = "local"\nversion = "0.1.0"\n')
    return "".join(parts)


def run(cache, lock, *extra):
    r = subprocess.run([sys.executable, "-I", str(SCRIPT), str(cache), str(lock), *extra],
                       capture_output=True, text=True)
    return r.returncode, r.stdout + r.stderr


def main():
    failures = []

    def expect(label, got, want_code, want_text=None, gone=None):
        code, text = got
        ok = code == want_code and (want_text is None or want_text in text)
        if gone is not None:
            ok = ok and (not gone.exists())
        print(f"{'ok' if ok else 'FAIL'}: {label}: exit {code}")
        if not ok:
            failures.append(f"{label}: exit {code}: {text}")

    with tempfile.TemporaryDirectory() as tmp:
        tmp = Path(tmp)
        a, b = b"synthetic crate a", b"synthetic crate b"
        lock = tmp / "Cargo.lock"
        lock.write_text(lock_for([("alpha", "1.0.0", a), ("beta", "2.0.0", b)]))

        def fresh():
            cache = tmp / "cache"
            if cache.exists():
                subprocess.run(["rm", "-rf", str(cache)], check=True)
            index = cache / "index.crates.io-0000000000000000"
            index.mkdir(parents=True)
            (index / "alpha-1.0.0.crate").write_bytes(a)
            (index / "beta-2.0.0.crate").write_bytes(b)
            return cache, index

        expect("missing directory", run(tmp / "nothing", lock), 0, "0 archive(s)")
        cache, index = fresh()
        expect("locked archives", run(cache, lock), 0, "2 archive(s)")

        cache, index = fresh()
        (index / "beta-2.0.0.crate").write_bytes(b"changed")
        expect("changed archive", run(cache, lock), 1, "not the lock's checksum")
        expect("changed archive, discarded", run(cache, lock, "--discard"), 0, "discarded", gone=cache)

        cache, index = fresh()
        (index / "gamma-3.0.0.crate").write_bytes(b"extra")
        expect("unlisted archive", run(cache, lock), 1, "not a package of Cargo.lock")

        cache, index = fresh()
        (index / "nested").mkdir()
        expect("nested directory", run(cache, lock), 1, "not a plain file")

        cache, index = fresh()
        os.symlink(index / "alpha-1.0.0.crate", index / "beta-2.0.0.crate.tmp")
        expect("symlink", run(cache, lock), 1, "not a plain file")

        cache, index = fresh()
        other = cache / "my-registry-0000"
        other.mkdir()
        expect("another registry", run(cache, lock), 1, "not the crates.io registry")

        cache, index = fresh()
        target = tmp / "elsewhere"
        target.mkdir(exist_ok=True)
        link = tmp / "linked-cache"
        if link.exists() or link.is_symlink():
            link.unlink()
        os.symlink(target, link)
        expect("cache directory is a symlink", run(link, lock), 1, "not a plain directory")
        expect("symlinked cache, discarded", run(link, lock, "--discard"), 0, "discarded", gone=link)
        if not target.exists():
            failures.append("discarding a symlinked cache removed its target")

        empty_lock = tmp / "empty.lock"
        empty_lock.write_text('version = 4\n\n[[package]]\nname = "local"\nversion = "0.1.0"\n')
        cache, index = fresh()
        code, text = run(cache, empty_lock)
        if code == 0:
            failures.append("a lock without crates.io checksums was accepted")
        print(f"{'ok' if code != 0 else 'FAIL'}: lock without checksums refused: exit {code}")

    if failures:
        print("\n".join(failures), file=sys.stderr)
        return 1
    print("crate archives self-test: all cases behave as expected")
    return 0


if __name__ == "__main__":
    sys.exit(main())
