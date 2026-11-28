#!/usr/bin/env python3
"""Dependency security gate for Rust (Cargo.lock) and Python (hash-pinned requirements).

Standard library only. Exit codes:
  0  no findings (or verified: no dependency manifests tracked)
  1  findings: advisory match, policy violation, or invalid/stale/unsupported input
  2  tool or data failure: scanner, feed, registry or toolchain could not be trusted

Nothing here builds or installs a dependency. Rust inputs are verified with
`cargo metadata --locked`, Python inputs with `pip install --dry-run --require-hashes`,
and both graphs are matched against freshly downloaded OSV databases by a pinned
OSV-Scanner. See docs/dependency-audit.md.
"""
from __future__ import annotations

import argparse
import datetime as dt
import json
import os
import re
import subprocess
import sys
import tempfile
import tomllib
import zipfile
from pathlib import Path

SCRIPTS = Path(__file__).resolve().parent
CRATES_IO = "registry+https://github.com/rust-lang/crates.io-index"
PYPI_INDEX = "https://pypi.org/simple"
PYPI_ARTIFACT_HOST = "https://files.pythonhosted.org/"
SUPPORTED_PYTHON = (3, 12)
NO_EXCEPTIONS_CONFIG = "scripts/osv-scanner-no-exceptions.toml"
POLICY_FILE = "scripts/dependency-policy.json"
FEED_MAX_AGE_DAYS = 30
FEED_MIN_ENTRIES = {"crates.io": 500, "PyPI": 5000}

PY_LOCK_RE = re.compile(r"(^|/)requirements[^/]*\.txt$")
UNSUPPORTED_RE = re.compile(
    r"(^|/)(package(-lock)?\.json|npm-shrinkwrap\.json|pnpm-lock\.yaml|yarn\.lock|bun\.lockb?"
    r"|requirements[^/]*\.in|constraints[^/]*\.txt|pyproject\.toml|poetry\.lock|uv\.lock|pdm\.lock"
    r"|Pipfile(\.lock)?|setup\.(py|cfg)|go\.(mod|sum|work)|Gemfile(\.lock)?|composer\.(json|lock)"
    r"|pom\.xml|build\.gradle(\.kts)?|gradle\.lockfile|mix\.(exs|lock)|pubspec\.(yaml|lock)"
    r"|Package\.(swift|resolved)|packages\.config|[^/]*\.csproj|Dockerfile[^/]*)$"
)
# Files that could redirect sources or silence the scanner.
FORBIDDEN_CONFIG_RE = re.compile(
    r"(^|/)(osv-scanner[^/]*\.toml|\.cargo/config(\.toml)?|deny\.toml|pip\.conf|pip\.ini|\.pypirc|\.netrc)$"
)


class Finding(Exception):
    """A policy violation or advisory match (exit 1)."""


class ToolFailure(Exception):
    """A scanner, feed, registry or toolchain failure (exit 2)."""


class Options:
    def __init__(self, root, tools_dir, osv_offline_db=None, allowed_licences=None):
        self.root = Path(root).resolve()
        self.tools_dir = Path(tools_dir).resolve()
        self.osv_offline_db = Path(osv_offline_db).resolve() if osv_offline_db else None
        self.allowed_licences = allowed_licences  # test override; None = read policy file


# ---------------------------------------------------------------- utilities

def run(cmd, cwd=None, env=None, timeout=900):
    try:
        return subprocess.run(cmd, cwd=cwd, env=env, text=True, capture_output=True, timeout=timeout)
    except (OSError, subprocess.TimeoutExpired) as exc:
        raise ToolFailure(f"could not run {cmd[0]}: {exc}") from exc


def tracked_files(root):
    res = run(["git", "-C", str(root), "ls-files", "-z"])
    if res.returncode != 0:
        raise ToolFailure(f"git ls-files failed: {res.stderr.strip()}")
    return sorted(p for p in res.stdout.split("\0") if p)


def ensure_tool(opts, name):
    """Install a pinned, checksum-verified tool through scripts/tools.sh (once per tools dir)."""
    marker = opts.tools_dir / f".installed-{name}"
    if not marker.exists():
        env = dict(os.environ, TOOLS_DIR=str(opts.tools_dir))
        res = run(["bash", "-c", f'source "{SCRIPTS}/tools.sh" && install_{name}'], env=env)
        if res.returncode != 0:
            raise ToolFailure(f"could not install pinned {name}: {res.stderr.strip()[-400:]}")
        marker.touch()


def clean_env(opts, **extra):
    """Minimal environment: no inherited toolchain, proxy-index or pip/cargo configuration."""
    env = {"PATH": f"{opts.tools_dir}:/usr/bin:/bin", "HOME": str(opts.tools_dir / "home"),
           "LANG": "C.UTF-8"}
    for key in ("HTTPS_PROXY", "https_proxy", "SSL_CERT_FILE", "SSL_CERT_DIR"):
        if key in os.environ:
            env[key] = os.environ[key]
    env.update(extra)
    (opts.tools_dir / "home").mkdir(exist_ok=True)
    return env


def norm(name):
    return re.sub(r"[-_.]+", "-", name).lower()


# ----------------------------------------------------------------- licences

def load_policy(opts):
    path = SCRIPTS.parent / POLICY_FILE
    try:
        policy = json.loads(path.read_text())
        allowed = policy["allowed_licences"]
        overrides = policy["python_licence_overrides"]
        assert isinstance(allowed, list) and allowed and all(isinstance(x, str) for x in allowed)
        assert isinstance(overrides, dict)
    except Exception as exc:  # noqa: BLE001 - any defect in the policy file fails closed
        raise ToolFailure(f"licence policy {POLICY_FILE} is missing or invalid: {exc}") from exc
    if opts.allowed_licences is not None:
        allowed = opts.allowed_licences
    return set(allowed), overrides


def licence_allowed(expression, allowed):
    """Evaluate an SPDX expression against the allow-list. Anything unknown is refused.

    OR needs one allowed side, AND needs both. WITH exceptions, '+' suffixes,
    LicenseRef-* and unparseable text are refused (fail closed).
    """
    if not expression or not isinstance(expression, str):
        return False
    text = expression.replace("/", " OR ")  # legacy Cargo "MIT/Apache-2.0"
    tokens = re.findall(r"\(|\)|[^\s()]+", text)
    pos = 0

    def parse_or():
        nonlocal pos
        value = parse_and()
        while pos < len(tokens) and tokens[pos].upper() == "OR":
            pos += 1
            rhs = parse_and()
            value = value or rhs
        return value

    def parse_and():
        nonlocal pos
        value = parse_atom()
        while pos < len(tokens) and tokens[pos].upper() == "AND":
            pos += 1
            rhs = parse_atom()
            value = value and rhs
        return value

    def parse_atom():
        nonlocal pos
        if pos >= len(tokens):
            raise ValueError("unexpected end")
        tok = tokens[pos]
        pos += 1
        if tok == "(":
            value = parse_or()
            if pos >= len(tokens) or tokens[pos] != ")":
                raise ValueError("unbalanced parenthesis")
            pos += 1
            return value
        if tok == ")" or tok.upper() in ("OR", "AND", "WITH"):
            raise ValueError("unexpected token")
        if pos < len(tokens) and tokens[pos].upper() == "WITH":
            pos += 2  # licence WITH exception: never allowed
            return False
        return tok in allowed

    try:
        result = parse_or()
        return bool(result) and pos == len(tokens)
    except ValueError:
        return False


# --------------------------------------------------------------- enumeration

def enumerate_inputs(root):
    files = tracked_files(root)
    forbidden = [f for f in files if FORBIDDEN_CONFIG_RE.search(f) and f != NO_EXCEPTIONS_CONFIG]
    unsupported = [f for f in files if UNSUPPORTED_RE.search(f)]
    cargo_tomls = [f for f in files if os.path.basename(f) == "Cargo.toml"]
    cargo_locks = [f for f in files if os.path.basename(f) == "Cargo.lock"]
    py_locks = [f for f in files if PY_LOCK_RE.search(f)]
    problems = []
    if forbidden:
        problems.append("source-override or scanner configuration files are not allowed: " + ", ".join(forbidden))
    if unsupported:
        problems.append("unsupported dependency manifests (no audit exists for them): " + ", ".join(unsupported))
    if problems:
        raise Finding("; ".join(problems))
    return files, cargo_tomls, cargo_locks, py_locks


# ---------------------------------------------------------------------- Rust

def parse_cargo_lock(root, lock):
    """Strict structural check of a Cargo.lock. Returns (registry {(name, version)}, local {(name, version)})."""
    try:
        data = tomllib.loads((root / lock).read_text())
    except (OSError, UnicodeDecodeError, tomllib.TOMLDecodeError) as exc:
        raise Finding(f"{lock}: invalid lockfile: {exc}") from exc
    extra = set(data) - {"version", "package", "metadata"}
    if extra or "metadata" in data or not isinstance(data.get("package", []), list):
        raise Finding(f"{lock}: unexpected lockfile sections ({', '.join(sorted(extra)) or 'metadata'}); "
                      "regenerate with the pinned Cargo")
    registry, local = set(), set()
    for pkg in data.get("package", []):
        name, version, source = pkg.get("name"), pkg.get("version"), pkg.get("source")
        if not isinstance(name, str) or not isinstance(version, str):
            raise Finding(f"{lock}: package entry without name/version")
        if source is None:
            if "checksum" in pkg:
                raise Finding(f"{lock}: {name} {version} has a checksum but no source")
            local.add((name, version))
            continue
        if source != CRATES_IO:
            raise Finding(f"{lock}: {name} {version} comes from a source that is not crates.io: {source}")
        if not re.fullmatch(r"[0-9a-f]{64}", str(pkg.get("checksum", ""))):
            raise Finding(f"{lock}: {name} {version} has no valid sha256 checksum")
        if (name, version) in registry:
            raise Finding(f"{lock}: duplicate entry {name} {version}")
        registry.add((name, version))
    return registry, local


def check_cargo_manifest(root, manifest):
    try:
        data = tomllib.loads((root / manifest).read_text())
    except (OSError, UnicodeDecodeError, tomllib.TOMLDecodeError) as exc:
        raise Finding(f"{manifest}: invalid manifest: {exc}") from exc
    for section in ("patch", "replace"):
        if section in data:
            raise Finding(f"{manifest}: [{section}] source overrides are not allowed")


def audit_rust(opts, files, cargo_tomls, cargo_locks, allowed):
    root = opts.root
    for manifest in cargo_tomls:
        check_cargo_manifest(root, manifest)
    if cargo_tomls and not cargo_locks:
        raise Finding("Cargo.toml is tracked but no Cargo.lock is tracked: " + ", ".join(cargo_tomls))
    locks, covered = {}, set()
    for lock in cargo_locks:
        manifest = os.path.join(os.path.dirname(lock), "Cargo.toml")
        if manifest not in cargo_tomls:
            raise Finding(f"{lock}: no tracked Cargo.toml beside it")
        covered.add(manifest)  # the (possibly virtual) workspace root
        locks[lock] = parse_cargo_lock(root, lock)

    ensure_tool(opts, "rust")
    env = clean_env(opts, CARGO_HOME=str(opts.tools_dir / "cargo-home"), CARGO_TERM_COLOR="never",
                    CARGO_NET_GIT_FETCH_WITH_CLI="false")
    for lock, (registry, local) in locks.items():
        manifest = root / os.path.dirname(lock) / "Cargo.toml"
        res = run([str(opts.tools_dir / "cargo"), "metadata", "--locked", "--all-features",
                   "--format-version", "1", "--manifest-path", str(manifest)], env=env)
        if res.returncode != 0:
            err = res.stderr.strip()
            if "--locked was passed" in err or "needs to be updated" in err:
                raise Finding(f"{lock}: lockfile is stale or incomplete for its manifests (cargo --locked refused it)")
            if "failed to parse manifest" in err or "failed to parse lock" in err:
                raise Finding(f"{lock}: cargo could not parse the manifest or lockfile: {err[-300:]}")
            raise ToolFailure(f"{lock}: cargo metadata --locked failed: {err[-400:]}")
        try:
            meta = json.loads(res.stdout)
            members = set(meta["workspace_members"])
            packages = meta["packages"]
        except (ValueError, KeyError) as exc:
            raise ToolFailure(f"{lock}: unreadable cargo metadata: {exc}") from exc

        seen_registry, seen_local = {}, set()
        for pkg in packages:
            key = (pkg["name"], pkg["version"])
            if pkg.get("source") is None:
                rel = os.path.relpath(pkg["manifest_path"], root)
                if rel.startswith("..") or rel not in files or pkg["id"] not in members:
                    raise Finding(f"{lock}: local package {key[0]} is not a tracked workspace member "
                                  f"(path dependencies outside the workspace are not allowed)")
                covered.add(rel)
                seen_local.add(key)
            elif pkg["source"] != CRATES_IO:
                raise Finding(f"{lock}: {key[0]} {key[1]} resolves from a source that is not crates.io")
            else:
                seen_registry[key] = pkg.get("license")
        if seen_local != local:
            raise Finding(f"{lock}: local packages in the lock do not match the workspace members: "
                          f"{sorted(local ^ seen_local)}")
        unverified = registry - set(seen_registry)
        if unverified or set(seen_registry) - registry:
            raise Finding(f"{lock}: registry packages could not all be verified against cargo metadata: "
                          f"{sorted(registry ^ set(seen_registry))}")
        for key, licence in sorted(seen_registry.items()):
            if not licence_allowed(licence, allowed):
                raise Finding(f"{lock}: {key[0]} {key[1]} licence is not on the allow-list: {licence!r}")
        print(f"dependency audit: {lock}: {len(registry)} crates.io package(s) verified "
              f"(locked, checksummed, licence allowed), {len(local)} workspace package(s)")
    uncovered = sorted(set(cargo_tomls) - covered)
    if uncovered:
        raise Finding("Cargo.toml not covered by a tracked Cargo.lock: " + ", ".join(uncovered))
    return {lock: registry | local for lock, (registry, local) in locks.items()}


# -------------------------------------------------------------------- Python

REQ_RE = re.compile(r"^([A-Za-z0-9][A-Za-z0-9._-]*)==([A-Za-z0-9][A-Za-z0-9.!+_-]*)((?: --hash=sha256:[0-9a-f]{64})+)$")


def parse_python_lock(root, lock):
    """Strict parser: only `name==version --hash=sha256:...` lines and comments are accepted."""
    try:
        text = (root / lock).read_text()
    except (OSError, UnicodeDecodeError) as exc:
        raise Finding(f"{lock}: unreadable lockfile: {exc}") from exc
    logical, buf = [], ""
    for raw in text.splitlines():
        line = raw.rstrip()
        if not buf and (not line.strip() or line.lstrip().startswith("#")):
            continue
        if line.endswith("\\"):
            buf += line[:-1] + " "
            continue
        logical.append(" ".join((buf + line).split()))
        buf = ""
    if buf:
        raise Finding(f"{lock}: dangling line continuation")
    packages = {}
    for entry in logical:
        match = REQ_RE.fullmatch(entry)
        if not match:
            raise Finding(f"{lock}: only exact `name==version --hash=sha256:<digest>` entries are allowed "
                          f"(no options, includes, URLs, paths, extras, markers or ranges): {entry[:80]!r}")
        key = (norm(match.group(1)), match.group(2))
        if any(k[0] == key[0] for k in packages):
            raise Finding(f"{lock}: {key[0]} is listed more than once")
        packages[key] = set(re.findall(r"sha256:([0-9a-f]{64})", match.group(3)))
    if not packages:
        raise Finding(f"{lock}: lockfile lists no packages; remove it or lock the test dependencies")
    return packages


PIP_INPUT_ERRORS = ("--require-hashes mode", "DO NOT MATCH", "No matching distribution",
                    "ResolutionImpossible", "conflicting dependencies", "Could not find a version")


def audit_python(opts, py_locks, allowed, overrides):
    parsed = {lock: parse_python_lock(opts.root, lock) for lock in py_locks}
    if sys.version_info[:2] != SUPPORTED_PYTHON:
        raise ToolFailure(f"Python locks are verified for Python {SUPPORTED_PYTHON[0]}.{SUPPORTED_PYTHON[1]} "
                          f"only; this interpreter is {sys.version.split()[0]}")
    ensure_tool(opts, "pip")
    pip = str(opts.tools_dir / "pip.whl" / "pip")
    for lock, packages in parsed.items():
        with tempfile.TemporaryDirectory(dir=opts.tools_dir) as tmp:
            report = Path(tmp) / "report.json"
            res = run([sys.executable, "-I", pip, "--isolated", "--disable-pip-version-check", "--no-input",
                       "--no-cache-dir", "install", "--dry-run", "--ignore-installed", "--require-hashes",
                       "--only-binary", ":all:", "--index-url", PYPI_INDEX, "--quiet",
                       "--report", str(report), "-r", str(opts.root / lock)],
                      env=clean_env(opts, PIP_CONFIG_FILE=os.devnull))
            if res.returncode != 0:
                err = res.stderr.strip()
                if any(marker in err for marker in PIP_INPUT_ERRORS):
                    raise Finding(f"{lock}: lock is incomplete, unpinned or does not match PyPI wheels: {err[-400:]}")
                raise ToolFailure(f"{lock}: pip dry-run resolution failed: {err[-400:]}")
            try:
                installs = json.loads(report.read_text())["install"]
            except (OSError, ValueError, KeyError) as exc:
                raise ToolFailure(f"{lock}: unreadable pip report: {exc}") from exc
        resolved = {}
        for item in installs:
            meta, info = item.get("metadata", {}), item.get("download_info", {})
            key = (norm(meta.get("name", "")), meta.get("version", ""))
            url = info.get("url", "")
            digest = info.get("archive_info", {}).get("hashes", {}).get("sha256")
            if key not in packages:
                raise Finding(f"{lock}: resolution needs {key[0]} {key[1]}, which the lock does not pin")
            if not url.startswith(PYPI_ARTIFACT_HOST) or not url.endswith(".whl"):
                raise Finding(f"{lock}: {key[0]} {key[1]} is not a wheel from the approved PyPI artifact host")
            if digest not in packages[key]:
                raise Finding(f"{lock}: {key[0]} {key[1]} wheel hash is not pinned in the lock")
            licence = meta.get("license_expression") or overrides.get(f"{key[0]}=={key[1]}")
            if not licence_allowed(licence, allowed):
                raise Finding(f"{lock}: {key[0]} {key[1]} licence is unknown or not on the allow-list: {licence!r} "
                              f"(SPDX metadata or a reviewed exact-version override is required)")
            resolved[key] = True
        missing = sorted(set(packages) - set(resolved))
        if missing:
            raise Finding(f"{lock}: pinned packages that the resolver did not select: {missing}")
        print(f"dependency audit: {lock}: {len(packages)} PyPI wheel(s) verified "
              f"(exact, hashed, closed set, licence allowed)")
    return {lock: set(pkgs) for lock, pkgs in parsed.items()}


# ----------------------------------------------------------------------- OSV

def check_feed(db_dir, ecosystem, now=None):
    """The advisory database must be present, complete enough and recently modified."""
    path = Path(db_dir) / "osv-scalibr" / ecosystem / "all.zip"
    now = now or dt.datetime.now(dt.timezone.utc)
    try:
        with zipfile.ZipFile(path) as archive:
            names = [n for n in archive.namelist() if n.endswith(".json")]
            if len(names) < FEED_MIN_ENTRIES[ecosystem]:
                raise ToolFailure(f"{ecosystem} advisory feed is partial: {len(names)} entries")
            newest = max(json.loads(archive.read(n)).get("modified", "") for n in names)
    except ToolFailure:
        raise
    except Exception as exc:  # noqa: BLE001 - missing, truncated or corrupt feed
        raise ToolFailure(f"{ecosystem} advisory feed is missing or unreadable: {exc}") from exc
    try:
        stamp = dt.datetime.fromisoformat(newest[:19]).replace(tzinfo=dt.timezone.utc)
    except ValueError as exc:
        raise ToolFailure(f"{ecosystem} advisory feed has no usable modification time") from exc
    if now - stamp > dt.timedelta(days=FEED_MAX_AGE_DAYS):
        raise ToolFailure(f"{ecosystem} advisory feed is stale: newest advisory change {newest[:10]}")


def verify_scan(output, expected, returncode):
    """Compare the scanner's inventory with ours and collect advisory identifiers."""
    scanned, advisories = {}, []
    for result in output.get("results", []):
        path = os.path.realpath(result.get("source", {}).get("path", ""))
        inventory = scanned.setdefault(path, set())
        for entry in result.get("packages", []):
            pkg = entry.get("package", {})
            name = pkg.get("name", "")
            if pkg.get("ecosystem") == "PyPI":
                name = norm(name)
            inventory.add((name, pkg.get("version", "")))
            ids = sorted({v.get("id", "?") for v in entry.get("vulnerabilities", [])})
            if ids:
                advisories.append(f"{name} {pkg.get('version', '')}: {', '.join(ids)}")
    for path, packages in expected.items():
        if scanned.get(os.path.realpath(path), set()) != packages:
            raise ToolFailure(f"scanner inventory for {os.path.basename(path)} does not match the lockfile "
                              f"({len(scanned.get(os.path.realpath(path), set()))} scanned, {len(packages)} expected)")
    if set(scanned) - {os.path.realpath(p) for p in expected}:
        raise ToolFailure("scanner reported sources that were not requested")
    if returncode not in (0, 1) or (returncode == 1) != bool(advisories):
        raise ToolFailure(f"scanner exit status {returncode} is inconsistent with its report")
    return advisories


def osv_scan(opts, rust_inventory, python_inventory):
    ensure_tool(opts, "osv_scanner")
    config = SCRIPTS.parent / NO_EXCEPTIONS_CONFIG
    try:
        if any(l.strip() and not l.lstrip().startswith("#") for l in config.read_text().splitlines()):
            raise ToolFailure(f"{NO_EXCEPTIONS_CONFIG} must contain no settings")
    except OSError as exc:
        raise ToolFailure(f"{NO_EXCEPTIONS_CONFIG} is missing") from exc
    expected, args, ecosystems = {}, [], set()
    for lock, packages in rust_inventory.items():
        expected[str(opts.root / lock)] = packages
        args += ["-L", f"Cargo.lock:{opts.root / lock}"]
        ecosystems.add("crates.io")
    for lock, packages in python_inventory.items():
        expected[str(opts.root / lock)] = packages
        args += ["-L", f"requirements.txt:{opts.root / lock}"]
        ecosystems.add("PyPI")
    with tempfile.TemporaryDirectory(dir=opts.tools_dir) as tmp:
        out = Path(tmp) / "osv.json"
        if opts.osv_offline_db:  # tests only: archived advisory data, no network
            db_dir, mode = opts.osv_offline_db, ["--offline", "--offline-vulnerabilities"]
        else:  # fresh databases on every run; package names never leave the runner
            db_dir, mode = Path(tmp) / "db", ["--offline-vulnerabilities", "--download-offline-databases"]
        res = run([str(opts.tools_dir / "osv-scanner"), "scan", "source", "--config", str(config), *mode,
                   "--all-packages", "--format", "json", "--output-file", str(out), *args],
                  env=clean_env(opts, OSV_SCANNER_LOCAL_DB_CACHE_DIRECTORY=str(db_dir)))
        if res.returncode not in (0, 1):
            raise ToolFailure(f"OSV-Scanner failed (exit {res.returncode}): {res.stderr.strip()[-400:]}")
        if not opts.osv_offline_db:
            for ecosystem in sorted(ecosystems):
                check_feed(db_dir, ecosystem)
        try:
            output = json.loads(out.read_text())
        except (OSError, ValueError) as exc:
            raise ToolFailure(f"unreadable OSV-Scanner report: {exc}") from exc
    advisories = verify_scan(output, expected, res.returncode)
    if advisories:
        raise Finding("known advisories match locked dependencies: " + "; ".join(advisories))
    total = sum(len(p) for p in expected.values())
    print(f"dependency audit: OSV scan of {total} package(s) in {len(expected)} lockfile(s): no advisories")


# ---------------------------------------------------------------------- main

def audit(opts):
    files, cargo_tomls, cargo_locks, py_locks = enumerate_inputs(opts.root)
    if not (cargo_tomls or cargo_locks or py_locks):
        print("dependency audit: verified no dependency manifests or lockfiles are tracked; nothing to audit")
        return
    print("dependency audit: tracked inputs: " + ", ".join(cargo_tomls + cargo_locks + py_locks))
    allowed, overrides = load_policy(opts)
    rust = audit_rust(opts, set(files), cargo_tomls, cargo_locks, allowed) if (cargo_tomls or cargo_locks) else {}
    python = audit_python(opts, py_locks, allowed, overrides) if py_locks else {}
    osv_scan(opts, rust, python)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--root", default=".")
    parser.add_argument("--tools-dir", required=True)
    args = parser.parse_args(argv)
    try:
        audit(Options(args.root, args.tools_dir))
    except Finding as exc:
        print(f"dependency audit FAILED (findings): {exc}", file=sys.stderr)
        return 1
    except ToolFailure as exc:
        print(f"dependency audit FAILED (tool or data failure, not a clean result): {exc}", file=sys.stderr)
        return 2
    except Exception as exc:  # noqa: BLE001 - an unexpected defect must never pass the gate
        print(f"dependency audit FAILED (internal error): {type(exc).__name__}: {exc}", file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main())
