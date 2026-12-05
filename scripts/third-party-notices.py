#!/usr/bin/env python3
"""THIRD-PARTY-NOTICES: the licence notices of everything built into the release programs.

The release tars carry the program and this file. It is generated, never edited:
- the Rust standard library's own notice (COPYRIGHT-library.html of the pinned toolchain,
  as text), since std is linked into every Rust program;
- musl libc's COPYRIGHT, for the static Linux build, which links the musl that the pinned
  toolchain ships (the version per toolchain is recorded in MUSL below);
- every crate the release programs are built from: the normal (not build or dev)
  dependencies of agent-inbox, proc-macros left out (they run in the compiler and are not
  in the program), resolved by `cargo metadata --locked` for each release target and
  joined. For each crate: its name, version and licence expression; its source, the
  crates.io archive of that exact version with the SHA-256 Cargo.lock pins (how a
  recipient obtains the source the build used, as MPL-2.0 section 3.2(a) asks), and its
  repository if it names one; and the licence files it publishes (LICENSE*, LICENCE*,
  COPYING*, COPYRIGHT*, NOTICE*, and its license-file), each text printed once and
  referred to after that. A package that is not from crates.io, or has no checksum in
  Cargo.lock, stops the generator;
- a crate that publishes no licence file gets its authors and repository, and the
  standard text of each licence its expression names, from scripts/notices/ (SPDX
  License List data; see its README). A licence with no text there stops the generator.

The header names the SHA-256 of the Cargo.lock it was made from and the release targets,
so that a release can check its notices belong to the exact lock.

Usage: third-party-notices.py --write   regenerate THIRD-PARTY-NOTICES
       third-party-notices.py --check [FILE]   exit 1 if THIRD-PARTY-NOTICES (or FILE) is
                                        not exactly what the generator makes from this
                                        checkout
       third-party-notices.py --print   write it to standard output
Exit 0 done or current, 1 not current, 2 could not run. Crates not yet in the local cargo
cache are downloaded by cargo, as a build would.
"""
import hashlib
import html
import json
import re
import subprocess
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OUTPUT = ROOT / "THIRD-PARTY-NOTICES"
TEXTS = ROOT / "scripts" / "notices"
# The targets the release programs are built for (.github/workflows/release.yml).
TARGETS = ("x86_64-unknown-linux-gnu", "x86_64-unknown-linux-musl", "aarch64-unknown-linux-gnu",
           "aarch64-unknown-linux-musl", "aarch64-apple-darwin")
# The static Linux builds (x86_64- and aarch64-unknown-linux-musl) link the musl C library that
# the Rust toolchain ships for those targets (their self-contained libc.a). Rust 1.100.1 builds
# both from musl 1.2.5 (rust-lang/rust at that tag: src/ci/docker/scripts/musl.sh for x86_64,
# musl-toolchain.sh for aarch64). Another toolchain stops the generator until its musl version
# is checked and its COPYRIGHT is added here.
MUSL = {"1.100.1": ("1.2.5", "musl-1.2.5-COPYRIGHT",
                    "f9bc4423732350eb0b3f7ed7e91d530298476f8fec0c6c427a1c04ade22655af")}
CRATES_IO = "registry+https://github.com/rust-lang/crates.io-index"
LICENCE_FILE = re.compile(r"^(LICEN[CS]E|COPYING|COPYRIGHT|NOTICE|UNLICENSE)", re.I)
RULE = "-" * 78


class Failure(Exception):
    pass


def metadata(target):
    run = subprocess.run(
        [str(ROOT / "scripts" / "cargo.sh"), "metadata", "--locked", "--format-version", "1",
         "--filter-platform", target],
        cwd=ROOT, capture_output=True, text=True)
    if run.returncode != 0:
        raise Failure(f"cargo metadata for {target} failed: {run.stderr.strip()[-400:]}")
    return json.loads(run.stdout)


def release_crates():
    """{(name, version): package} for the normal dependencies of the release targets."""
    crates = {}
    for target in TARGETS:
        meta = metadata(target)
        packages = {p["id"]: p for p in meta["packages"]}
        nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
        root = meta["resolve"]["root"]
        seen, todo = set(), [root]
        while todo:
            node = todo.pop()
            if node in seen:
                continue
            seen.add(node)
            for dep in nodes[node]["deps"]:
                if not any(kind["kind"] is None for kind in dep["dep_kinds"]):
                    continue  # build or dev dependency only
                package = packages[dep["pkg"]]
                if any("proc-macro" in t["kind"] for t in package["targets"]):
                    continue
                todo.append(dep["pkg"])
        for node in seen - {root}:
            p = packages[node]
            crates[(p["name"], p["version"])] = p
    return crates


def lock_checksums():
    """{(name, version): sha256} of every crates.io package in Cargo.lock."""
    lock = tomllib.loads((ROOT / "Cargo.lock").read_text())
    return {(p["name"], p["version"]): p["checksum"] for p in lock.get("package", [])
            if p.get("source") == CRATES_IO and p.get("checksum")}


def text_of(path):
    text = path.read_bytes().decode("utf-8", errors="replace").replace("\r\n", "\n")
    return "\n".join(line.rstrip() for line in text.split("\n")).strip("\n") + "\n"


def licence_files(package):
    directory = Path(package["manifest_path"]).parent
    files = {f for f in directory.iterdir() if f.is_file() and LICENCE_FILE.match(f.name)}
    if package.get("license_file"):
        named = (directory / package["license_file"]).resolve()
        if named.is_file():
            files.add(named)
    return sorted(files, key=lambda f: str(f.relative_to(directory)) if f.is_relative_to(directory) else f.name)


def std_notice():
    channel = tomllib.loads((ROOT / "rust-toolchain.toml").read_text())["toolchain"]["channel"]
    found = sorted((ROOT / ".toolchain" / "rustup" / "toolchains").glob(
        f"{channel}-*/share/doc/rust/COPYRIGHT-library.html"))
    if not found:
        raise Failure(f"no COPYRIGHT-library.html in the pinned toolchain {channel}: run scripts/dev-toolchain.sh")
    page = found[0].read_text()
    page = re.sub(r"(?s)<(script|style)\b.*?</\1>", "", page)
    page = re.sub(r"<br\s*/?>|</p>|</h\d>|</li>|</pre>|</tr>", "\n", page)
    page = html.unescape(re.sub(r"<[^>]+>", "", page))
    page = "\n".join(line.rstrip() for line in page.split("\n"))
    return channel, re.sub(r"\n{3,}", "\n\n", page).strip() + "\n"


def generate():
    lock = hashlib.sha256((ROOT / "Cargo.lock").read_bytes()).hexdigest()
    channel, std = std_notice()
    if channel not in MUSL:
        raise Failure(f"the musl version of toolchain {channel} is not recorded in MUSL: check it and add its COPYRIGHT")
    musl_version, musl_file, musl_sha256 = MUSL[channel]
    if hashlib.sha256((TEXTS / musl_file).read_bytes()).hexdigest() != musl_sha256:
        raise Failure(f"scripts/notices/{musl_file} is not the pinned musl {musl_version} COPYRIGHT")
    crates = release_crates()
    checksums = lock_checksums()
    out = [
        "Third-party notices for agent-inbox",
        "",
        "agent-inbox is licensed under the Apache License, Version 2.0 (LICENSE). Its release",
        "programs include the software listed here, under the licences shown. This file is",
        "generated by scripts/third-party-notices.py; do not edit it.",
        "",
        f"Cargo.lock sha256: {lock}",
        f"Release targets: {', '.join(TARGETS)}",
        f"Rust toolchain: {channel}",
        f"Crates: {len(crates)}",
        "",
        RULE,
        f"The Rust standard library ({channel})",
        RULE,
        "",
        std,
        RULE,
        f"musl libc {musl_version} (in the static Linux builds, x86_64- and aarch64-unknown-linux-musl, only)",
        RULE,
        "",
        "Source: https://musl.libc.org/releases/musl-" + musl_version + ".tar.gz",
        "",
        text_of(TEXTS / musl_file),
    ]
    first_seen = {}  # text sha256 -> "crate version, file"
    standard = set()
    for (name, version), p in sorted(crates.items()):
        # The exact source the build used: the crates.io archive of this version, whose
        # SHA-256 is the one Cargo.lock pins and Cargo verifies.
        if p.get("source") != CRATES_IO or (name, version) not in checksums:
            raise Failure(f"{name} {version} is not a crates.io package with a checksum in Cargo.lock")
        out += [RULE, f"{name} {version}", RULE,
                f"Licence: {p.get('license') or '(none declared)'}",
                f"Source: https://static.crates.io/crates/{name}/{name}-{version}.crate "
                f"(sha256 {checksums[(name, version)]}, as pinned in Cargo.lock)"]
        if p.get("repository"):
            out.append(f"Repository: {p['repository']}")
        files = licence_files(p)
        if not files:
            ids = sorted(set(re.findall(r"[A-Za-z0-9.+-]+", p.get("license") or "")) - {"OR", "AND", "WITH"})
            missing = [i for i in ids if not (TEXTS / f"{i}.txt").is_file()]
            if not ids or missing:
                raise Failure(f"{name} {version} publishes no licence file, and scripts/notices/ has no text "
                              f"for {missing or 'its undeclared licence'}")
            authors = ", ".join(p.get("authors") or []) or f"the {name} authors"
            out += [f"Copyright: {authors}",
                    "This crate publishes no licence file. The standard text of "
                    + " and ".join(ids) + " is under \"Standard licence texts\" at the end.", ""]
            standard.update(ids)
            continue
        out.append("")
        directory = Path(p["manifest_path"]).parent
        for f in files:
            label = str(f.relative_to(directory)) if f.is_relative_to(directory) else f.name
            text = text_of(f)
            digest = hashlib.sha256(text.encode()).hexdigest()
            if digest in first_seen:
                out += [f"{label}: the same text as {first_seen[digest]}, above.", ""]
            else:
                first_seen[digest] = f"{name} {version}, {label}"
                out += [f"--- {label} ---", "", text]
    if standard:
        out += [RULE, "Standard licence texts", RULE, ""]
        for i in sorted(standard):
            out += [f"--- {i} ---", "", text_of(TEXTS / f"{i}.txt")]
    return "\n".join(out).rstrip("\n") + "\n"


def main(argv):
    if not (len(argv) == 2 and argv[1] in ("--write", "--check", "--print")
            or len(argv) == 3 and argv[1] == "--check"):
        print(__doc__.strip().split("\n\n")[-1], file=sys.stderr)
        return 2
    try:
        text = generate()
    except (Failure, OSError, ValueError, KeyError) as exc:
        print(f"third-party notices: {exc}", file=sys.stderr)
        return 2
    # The generated bytes, encoded once: what is written, compared and hashed.
    data = text.encode("utf-8")
    digest = hashlib.sha256(data).hexdigest()
    if argv[1] == "--print":
        sys.stdout.buffer.write(data)
        return 0
    if argv[1] == "--write":
        OUTPUT.write_bytes(data)
        print(f"third-party notices: wrote {OUTPUT.name} ({len(data)} bytes, sha256 {digest})")
        return 0
    target = Path(argv[2]) if len(argv) == 3 else OUTPUT
    current = target.read_bytes() if target.is_file() and not target.is_symlink() else None
    if current != data:
        print(f"third-party notices: {target.name} is {'missing' if current is None else 'not current'} "
              "(byte for byte); run scripts/third-party-notices.py --write and commit it", file=sys.stderr)
        return 1
    print(f"third-party notices: {target.name} is current (sha256 {digest})")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
