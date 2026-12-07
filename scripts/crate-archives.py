#!/usr/bin/env python3
"""The crate archives CI restores from its cache, checked against Cargo.lock before Cargo
sees them (CI speed, review-security's design).

    python3 -I scripts/crate-archives.py <registry-cache-dir> <Cargo.lock> [--discard]

<registry-cache-dir> is CARGO_HOME/registry/cache: one directory per registry index, each
holding `<name>-<version>.crate` files. Every file there must be the archive of a
crates.io package that Cargo.lock lists, and its SHA-256 must be the lock's checksum for
it. Anything else (an unlisted file, a wrong digest, a symlink, a nested directory, a
registry other than crates.io) is a mismatch.

Without --discard: exit 0 when everything matches (an empty or missing directory
matches), 1 on a mismatch. With --discard: on a mismatch, the whole directory is removed
(Cargo then downloads, and checks, everything again) and the exit is 0; the log says
which. It never adds to or repairs the cache. It does not replace `cargo --locked` or the
dependency audit.
"""
import hashlib
import shutil
import sys
from pathlib import Path

# The crates.io index directory names Cargo uses: index.crates.io-<hash> (sparse protocol)
# and github.com-<hash> (the older git index).
CRATES_IO_PREFIXES = ("index.crates.io-", "github.com-")
CRATES_IO_SOURCE = "registry+https://github.com/rust-lang/crates.io-index"


def lock_checksums(lock: Path) -> dict:
    """{"<name>-<version>.crate": sha256} for every crates.io package in the lock."""
    out = {}
    package = {}

    def done():
        if package.get("source") == CRATES_IO_SOURCE:
            if "checksum" not in package or "name" not in package or "version" not in package:
                raise ValueError(f"a crates.io package without name, version or checksum: {package}")
            out[f"{package['name']}-{package['version']}.crate"] = package["checksum"]

    for line in lock.read_text(encoding="utf-8").splitlines():
        line = line.strip()
        if line == "[[package]]":
            done()
            package = {}
        elif line.startswith("[") and line != "[[package]]":
            done()
            package = {}
        elif " = " in line and line.split(" = ", 1)[1].startswith('"'):
            key, value = line.split(" = ", 1)
            package[key] = value.strip('"')
    done()
    if not out:
        raise ValueError("no crates.io package with a checksum in the lock")
    return out


def check(cache: Path, lock: Path) -> list:
    """The mismatches, as text; empty when every archive is the locked one."""
    if not cache.exists():
        return []
    if cache.is_symlink() or not cache.is_dir():
        return [f"{cache} is not a plain directory"]
    expected = lock_checksums(lock)
    problems = []
    for index in sorted(cache.iterdir()):
        if index.is_symlink() or not index.is_dir():
            problems.append(f"{index.name}: not a plain directory")
            continue
        if not index.name.startswith(CRATES_IO_PREFIXES):
            problems.append(f"{index.name}: not the crates.io registry")
            continue
        for item in sorted(index.iterdir()):
            name = f"{index.name}/{item.name}"
            if item.is_symlink() or not item.is_file():
                problems.append(f"{name}: not a plain file")
            elif item.name not in expected:
                problems.append(f"{name}: not a package of Cargo.lock")
            else:
                digest = hashlib.sha256(item.read_bytes()).hexdigest()
                if digest != expected[item.name]:
                    problems.append(f"{name}: SHA-256 is not the lock's checksum")
    return problems


def main(argv):
    args = [a for a in argv if a != "--discard"]
    discard = len(args) != len(argv)
    if len(args) != 2:
        print(__doc__.split("\n\n")[1], file=sys.stderr)
        return 2
    cache, lock = Path(args[0]), Path(args[1])
    problems = check(cache, lock)
    count = sum(1 for _ in cache.glob("*/*")) if cache.is_dir() and not cache.is_symlink() else 0
    if not problems:
        print(f"crate archives: {count} archive(s), each the locked package with the lock's checksum")
        return 0
    for p in problems[:20]:
        print(f"crate archives: mismatch: {p}")
    if len(problems) > 20:
        print(f"crate archives: ... and {len(problems) - 20} more")
    if not discard:
        return 1
    if cache.is_symlink() or not cache.is_dir():
        cache.unlink()
    else:
        shutil.rmtree(cache)
    print(f"crate archives: discarded {cache}: Cargo downloads and checks every archive again")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
