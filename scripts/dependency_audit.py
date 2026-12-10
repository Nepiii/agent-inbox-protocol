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
import base64
import concurrent.futures
import datetime as dt
import email.parser
import hashlib
import io
import json
import os
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time
import tomllib
import urllib.error
import urllib.parse
import urllib.request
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
FEED_MIN_ENTRIES = {"crates.io": 500, "PyPI": 5000, "npm": 5000}  # sanity floor only, not a completeness proof
FEED_CLOCK_SKEW = dt.timedelta(minutes=10)
OSV_BUCKET = "osv-vulnerabilities"
VENV_NAME = ".venv-test"
VENV_MARKER = ".aip-locked-env"

PY_LOCK_RE = re.compile(r"(^|/)requirements[^/]*\.txt$")
# npm: exactly one supported pair. Any other npm manifest or lock is unsupported.
NPM_MANIFEST = "site/package.json"
NPM_LOCK = "site/package-lock.json"
NPM_REGISTRY = "https://registry.npmjs.org/"
NPM_MANIFEST_RE = re.compile(r"(^|/)(package(-lock)?\.json|npm-shrinkwrap\.json)$")
NPM_TARBALL_LIMIT = 96 * 1024 * 1024
NPM_PACKAGE_JSON_LIMIT = 1024 * 1024
NPM_MAX_ARCHIVE_MEMBERS = 50_000
UNSUPPORTED_RE = re.compile(
    r"(^|/)(pnpm-lock\.yaml|pnpm-workspace\.yaml|yarn\.lock|bun\.lockb?"
    r"|requirements[^/]*\.in|constraints[^/]*\.txt|pyproject\.toml|poetry\.lock|uv\.lock|pdm\.lock"
    r"|Pipfile(\.lock)?|setup\.(py|cfg)|go\.(mod|sum|work)|Gemfile(\.lock)?|composer\.(json|lock)"
    r"|pom\.xml|build\.gradle(\.kts)?|gradle\.lockfile|mix\.(exs|lock)|pubspec\.(yaml|lock)"
    r"|Package\.(swift|resolved)|packages\.config|[^/]*\.csproj|Dockerfile[^/]*)$"
)
# Files that could redirect sources or silence the scanner.
FORBIDDEN_CONFIG_RE = re.compile(
    r"(^|/)(osv-scanner[^/]*\.toml|\.cargo/config(\.toml)?|deny\.toml|pip\.conf|pip\.ini|\.pypirc|\.netrc"
    r"|\.npmrc|\.yarnrc(\.yml)?|\.pnpmfile\.cjs|\.yarn/[^/]+|\.nvmrc|\.node-version)$"
)


class Finding(Exception):
    """A policy violation or advisory match (exit 1)."""


class ToolFailure(Exception):
    """A scanner, feed, registry or toolchain failure (exit 2)."""


class Options:
    def __init__(self, root, tools_dir, osv_offline_db=None, allowed_licences=None, npm_registry=None,
                 advisory_exceptions=None, today=None):
        self.root = Path(root).resolve()
        self.tools_dir = Path(tools_dir).resolve()
        self.osv_offline_db = Path(osv_offline_db).resolve() if osv_offline_db else None
        self.allowed_licences = allowed_licences  # test override; None = read policy file
        self.advisory_exceptions = advisory_exceptions  # test override; None = read policy file
        self.today = today or dt.datetime.now(dt.timezone.utc).date()  # test override
        # Tests only: a local registry on 127.0.0.1 serving synthetic tarballs.
        self.npm_registry = npm_registry or NPM_REGISTRY
        self.npm_keep_dir = None  # set by install_npm: where verified tarball bytes are kept
        self.npm_not_installed = frozenset()  # set by install_npm: names whose bytes are not kept
        if self.npm_registry != NPM_REGISTRY and not re.fullmatch(r"http://127\.0\.0\.1:\d+/", self.npm_registry):
            raise ValueError("npm_registry override is for a local test registry only")


# ---------------------------------------------------------------- utilities

def run(cmd, cwd=None, env=None, timeout=900):
    try:
        return subprocess.run(cmd, cwd=cwd, env=env, text=True, capture_output=True, timeout=timeout)
    except (OSError, subprocess.TimeoutExpired) as exc:
        raise ToolFailure(f"could not run {cmd[0]}: {exc}") from exc


def tracked_files(root):
    """Tracked paths with their git file mode, e.g. {"Cargo.lock": "100644"}."""
    res = run(["git", "-C", str(root), "ls-files", "-s", "-z"])
    if res.returncode != 0:
        raise ToolFailure(f"git ls-files failed: {res.stderr.strip()}")
    files = {}
    for entry in res.stdout.split("\0"):
        if entry:
            meta, path = entry.split("\t", 1)
            files[path] = meta.split()[0]
    return files


def checked_input(root, files, rel):
    """A dependency input must be a regular tracked file that really lives inside the checkout."""
    path = root / rel
    if files.get(rel) not in ("100644", "100755") or path.is_symlink() or not path.is_file():
        raise Finding(f"{rel}: dependency inputs must be regular tracked files (no symlinks)")
    if os.path.realpath(path) != os.path.join(os.path.realpath(root), rel):
        raise Finding(f"{rel}: resolves outside the checkout through a symlinked directory")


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
        unmodified_only = policy["allowed_unmodified_crates_io_only"]
        recognised = policy["recognised_not_allowed"]
        exceptions = policy["recognised_exceptions"]
        overrides = policy["python_licence_overrides"]
        npm_build_only = policy["npm_build_only_packages"]
        npm_not_installed = policy["npm_not_installed"]
        advisory_exceptions = check_advisory_exceptions(
            policy["advisory_exceptions"] if opts.advisory_exceptions is None else opts.advisory_exceptions)
        for group in (allowed, unmodified_only, recognised, exceptions):
            assert isinstance(group, list) and all(isinstance(x, str) for x in group)
        assert allowed and isinstance(overrides, dict)
        groups = [set(allowed), set(unmodified_only), set(recognised), set(exceptions)]
        assert sum(len(g) for g in groups) == len(set().union(*groups)), "lists must not overlap"
        # Licences admitted for exactly named, build-only npm packages. Each licence must
        # already be known and not generally allowed; each name must be exact (no patterns)
        # and appear once.
        assert isinstance(npm_build_only, dict)
        seen = set()
        for licence, names in npm_build_only.items():
            assert licence in set(recognised) | set(unmodified_only), f"{licence} is not a known licence"
            assert isinstance(names, list) and names, f"{licence}: names must be a non-empty list"
            for name in names:
                assert isinstance(name, str) and NPM_NAME_RE.fullmatch(name), f"not an exact npm name: {name!r}"
                assert name not in seen, f"{name} listed twice"
                seen.add(name)
        # Exactly named packages that stay in the audited lock (npm always records an optional
        # dependency there) but are never installed: their verified bytes are not handed to npm,
        # and the installed tree is checked for their absence.
        assert isinstance(npm_not_installed, list)
        for name in npm_not_installed:
            assert isinstance(name, str) and NPM_NAME_RE.fullmatch(name), f"not an exact npm name: {name!r}"
        assert len(set(npm_not_installed)) == len(npm_not_installed), "npm_not_installed lists a name twice"
    except Exception as exc:  # noqa: BLE001 - any defect in the policy file fails closed
        raise ToolFailure(f"licence policy {POLICY_FILE} is missing or invalid: {exc}") from exc
    # "allowed" applies to every ecosystem. "crates_allowed" adds the licences accepted
    # for unmodified crates.io packages only: those are verified by checksum against the
    # lock, so they are unmodified by construction. Python wheels and this repository's
    # own workspace packages never get the extra list.
    general, crates_only, known = set(allowed), set(unmodified_only), set(recognised)
    npm_extra = {}
    for licence, names in npm_build_only.items():
        for name in names:
            npm_extra.setdefault(name, set()).add(licence)
    if opts.allowed_licences is not None:  # test override: one plain allow-list
        known = (general | crates_only | known) - set(opts.allowed_licences)
        general, crates_only = set(opts.allowed_licences), set()
    return {"allowed": general, "recognised": known | crates_only,
            "crates_allowed": general | crates_only, "crates_recognised": known,
            "unmodified_only": crates_only, "exceptions": set(exceptions), "overrides": overrides,
            "npm_build_only": npm_extra, "npm_not_installed": frozenset(npm_not_installed),
            "advisory_exceptions": advisory_exceptions}


ADVISORY_ID_RE = re.compile(r"GHSA(-[23456789cfghjmpqrvwx]{4}){3}")
EXCEPTION_KEYS = {"ecosystem", "name", "version", "ids", "granted", "expires", "reason", "tracking",
                  "upstream_unchanged"}
EXCEPTION_MAX_DAYS = 31


def check_advisory_exceptions(entries):
    """Reviewed, expiring advisory exceptions: each names one npm package at one exact
    version, exact advisory identifiers, a grant date and an expiry at most 31 days later,
    and the upstream dependency ranges whose change ends it. Anything else fails."""
    assert isinstance(entries, list), "advisory_exceptions must be a list"
    out, seen = [], set()
    for e in entries:
        assert isinstance(e, dict) and set(e) == EXCEPTION_KEYS, "an advisory exception has exactly its keys"
        assert e["ecosystem"] == "npm", "advisory exceptions are for npm packages only"
        assert isinstance(e["name"], str) and NPM_NAME_RE.fullmatch(e["name"]), "not an exact npm name"
        assert isinstance(e["version"], str) and re.fullmatch(r"\d+\.\d+\.\d+", e["version"]), "not an exact version"
        ids = e["ids"]
        assert isinstance(ids, list) and ids and len(set(ids)) == len(ids), "ids: a non-empty list, no repeats"
        assert all(isinstance(i, str) and ADVISORY_ID_RE.fullmatch(i) for i in ids), "ids must be GHSA identifiers"
        granted = dt.date.fromisoformat(e["granted"])
        expires = dt.date.fromisoformat(e["expires"])
        assert 0 < (expires - granted).days <= EXCEPTION_MAX_DAYS, f"an exception lasts at most {EXCEPTION_MAX_DAYS} days"
        assert isinstance(e["reason"], str) and e["reason"].strip(), "a reason is required"
        assert isinstance(e["tracking"], str) and e["tracking"].startswith(
            "https://github.com/Nepiii/agent-inbox-protocol/issues/"), "a tracking issue is required"
        watch = e["upstream_unchanged"]
        assert isinstance(watch, list) and watch, "upstream_unchanged: a non-empty list"
        for w in watch:
            assert isinstance(w, dict) and set(w) == {"package", "dependency", "range"}
            assert NPM_NAME_RE.fullmatch(w["package"]) and NPM_NAME_RE.fullmatch(w["dependency"])
            assert isinstance(w["range"], str) and w["range"]
        key = (e["ecosystem"], e["name"], e["version"])
        assert key not in seen, "one exception per package version"
        seen.add(key)
        out.append({**e, "ids": frozenset(ids), "granted": granted, "expires": expires})
    return out


def npm_licence_allowed(name, licence, policy):
    """General allow-list, plus the licences admitted for this exact build-only package name."""
    extra = policy["npm_build_only"].get(name, set())
    return licence_allowed(licence, policy["allowed"] | extra, policy["recognised"] - extra, policy["exceptions"])


def licence_allowed(expression, allowed, recognised=frozenset(), exceptions=frozenset()):
    """Evaluate an SPDX expression against the allow-list, failing closed.

    The whole expression is refused if any part of it is not understood: an
    identifier that is neither allowed nor on the reviewed recognised list, a
    '+' suffix, LicenseRef-*, lower-case operators or broken syntax. In a fully
    understood expression, OR needs one wholly allowed side and AND needs both.
    A "<licence> WITH <exception>" term whose exception is on the reviewed list
    of SPDX exception identifiers is never eligible itself, so it fails alone or
    under AND, but a different, wholly allowed OR alternative can still satisfy
    the expression. Any other exception refuses the whole expression. The legacy Cargo form "A/B" is "A OR B".
    """
    if not expression or not isinstance(expression, str):
        return False
    tokens = re.findall(r"\(|\)|[^\s()]+", expression.replace("/", " OR "))
    pos = 0

    def parse_or():
        nonlocal pos
        value = parse_and()
        while pos < len(tokens) and tokens[pos] == "OR":
            pos += 1
            rhs = parse_and()
            value = value or rhs
        return value

    def parse_and():
        nonlocal pos
        value = parse_atom()
        while pos < len(tokens) and tokens[pos] == "AND":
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
        if tok not in allowed and tok not in recognised:
            raise ValueError(f"unknown or unsupported term {tok!r}")  # includes '+', LicenseRef
        if pos < len(tokens) and tokens[pos] == "WITH":
            # "<licence> WITH <exception>": well formed, but never eligible itself.
            # The exception must be a reviewed, real SPDX exception identifier.
            if pos + 1 >= len(tokens) or tokens[pos + 1] not in exceptions:
                raise ValueError("malformed WITH clause or unrecognised exception")
            pos += 2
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
    npm_files = sorted(f for f in files if NPM_MANIFEST_RE.search(f))
    vendored = sorted(f for f in files if f.startswith("node_modules/") or "/node_modules/" in f)
    problems = []
    if npm_files and npm_files != sorted([NPM_MANIFEST, NPM_LOCK]):
        unsupported.extend(f for f in npm_files if f not in (NPM_MANIFEST, NPM_LOCK))
        if not unsupported:  # only one file of the supported pair
            problems.append(f"{NPM_MANIFEST} and {NPM_LOCK} must be tracked together")
    if vendored:
        problems.append("tracked node_modules content is not allowed: " + ", ".join(vendored[:5]))
    if forbidden:
        problems.append("source-override or scanner configuration files are not allowed: " + ", ".join(forbidden))
    if unsupported:
        problems.append("unsupported dependency manifests (no audit exists for them): " + ", ".join(unsupported))
    if problems:
        raise Finding("; ".join(problems))
    npm = bool(npm_files)
    for rel in cargo_tomls + cargo_locks + py_locks + ([NPM_MANIFEST, NPM_LOCK] if npm else []):
        checked_input(root, files, rel)
    return files, cargo_tomls, cargo_locks, py_locks, npm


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


DEP_TABLES = ("dependencies", "dev-dependencies", "build-dependencies")


def check_cargo_manifest(root, manifest, files):
    """Refuse source and path overrides from the manifest text, before Cargo runs."""
    try:
        data = tomllib.loads((root / manifest).read_text())
    except (OSError, UnicodeDecodeError, tomllib.TOMLDecodeError) as exc:
        raise Finding(f"{manifest}: invalid manifest: {exc}") from exc
    for section in ("patch", "replace"):
        if section in data:
            raise Finding(f"{manifest}: [{section}] source overrides are not allowed")
    holders = [data, data.get("workspace", {})]
    target = data.get("target", {})
    holders += list(target.values()) if isinstance(target, dict) else []
    for holder in holders:
        for table_name in DEP_TABLES:
            table = holder.get(table_name, {}) if isinstance(holder, dict) else {}
            for name, spec in (table.items() if isinstance(table, dict) else []):
                if not isinstance(spec, dict):
                    continue
                for key in ("git", "registry", "registry-index"):
                    if key in spec:
                        raise Finding(f"{manifest}: dependency {name} uses `{key}`; only crates.io is allowed")
                if "path" in spec:
                    rel = os.path.normpath(os.path.join(os.path.dirname(manifest), str(spec["path"]), "Cargo.toml"))
                    if os.path.isabs(str(spec["path"])) or rel.startswith("..") or rel not in files:
                        raise Finding(f"{manifest}: dependency {name} points to a path that is not a tracked "
                                      "package inside the checkout")


def isolated_cargo_dir(opts):
    """Working directory for Cargo with no configuration anywhere on its lookup path."""
    cwd = opts.tools_dir / "cargo-cwd"
    home = opts.tools_dir / "cargo-home"
    cwd.mkdir(exist_ok=True)
    assert_no_cargo_config(cwd, home)
    return cwd, home


def assert_no_cargo_config(cwd, home):
    cwd = Path(os.path.realpath(cwd))
    candidates = [d / ".cargo" for d in (cwd, *cwd.parents)] + [Path(home)]
    for directory in candidates:
        for name in ("config", "config.toml"):
            if (directory / name).exists():
                raise ToolFailure(f"Cargo configuration {directory / name} is on the lookup path; "
                                  "the audit refuses to run with inherited Cargo configuration")


def audit_rust(opts, files, cargo_tomls, cargo_locks, policy):
    root = opts.root
    for manifest in cargo_tomls:
        check_cargo_manifest(root, manifest, files)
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
    cargo_cwd, cargo_home = isolated_cargo_dir(opts)
    env = clean_env(opts, CARGO_HOME=str(cargo_home), CARGO_TERM_COLOR="never")
    for lock, (registry, local) in locks.items():
        manifest = root / os.path.dirname(lock) / "Cargo.toml"
        res = run([str(opts.tools_dir / "cargo"), "metadata", "--locked", "--all-features",
                   "--format-version", "1", "--manifest-path", str(manifest)], cwd=cargo_cwd, env=env)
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
                if rel.startswith("..") or rel not in cargo_tomls or pkg["id"] not in members:
                    raise Finding(f"{lock}: local package {key[0]} is not a tracked workspace member "
                                  f"(path dependencies outside the workspace are not allowed)")
                declared = set(re.findall(r"[^\s()/]+", str(pkg.get("license") or "")))
                if declared & policy["unmodified_only"]:
                    raise Finding(f"{lock}: workspace package {key[0]} declares {sorted(declared & policy['unmodified_only'])}; "
                                  "that licence is accepted for unmodified crates.io dependencies only, "
                                  "not for code in this repository")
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
            if not licence_allowed(licence, policy["crates_allowed"], policy["crates_recognised"],
                                   policy["exceptions"]):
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


def http_get(url, limit=400 * 1024 * 1024):
    if not url.startswith("https://"):
        raise ToolFailure(f"refusing non-HTTPS download: {url}")
    try:
        with urllib.request.urlopen(url, timeout=120) as resp:  # noqa: S310 - https only, checked above
            data = resp.read(limit + 1)
            headers = {k.lower(): v for k, v in resp.headers.items()}
    except Exception as exc:  # noqa: BLE001
        raise ToolFailure(f"download failed: {url}: {exc}") from exc
    if len(data) > limit:
        raise ToolFailure(f"download too large: {url}")
    return data, headers


def wheel_metadata(data, key):
    """Read name, version and licence expression from the wheel's own METADATA file."""
    try:
        with zipfile.ZipFile(io.BytesIO(data)) as wheel:
            names = [n for n in wheel.namelist() if re.fullmatch(r"[^/]+\.dist-info/METADATA", n)]
            if len(names) != 1:
                raise ValueError("expected exactly one dist-info/METADATA")
            meta = email.parser.BytesParser().parsebytes(wheel.read(names[0]))
    except Exception as exc:  # noqa: BLE001
        raise Finding(f"{key[0]} {key[1]}: wheel metadata is unreadable: {exc}") from exc
    if (norm(meta.get("Name", "")), meta.get("Version", "")) != key:
        raise Finding(f"{key[0]} {key[1]}: wheel metadata names a different distribution")
    return meta.get("License-Expression")


def check_wheel_licence(lock, data, key, policy):
    """Licence of one exact wheel against the general allow-list.

    The licences accepted for unmodified crates.io packages only (MPL-2.0) are
    deliberately not applied here: a wheel under them is refused.
    """
    licence = wheel_metadata(data, key) or policy["overrides"].get(f"{key[0]}=={key[1]}")
    if not licence_allowed(licence, policy["allowed"], policy["recognised"], policy["exceptions"]):
        raise Finding(f"{lock}: {key[0]} {key[1]} licence is unknown or not on the allow-list: {licence!r} "
                      f"(SPDX metadata in the wheel or a reviewed exact-version override is required)")


def verify_python_lock(opts, lock, packages, policy, wheel_dir=None):
    """Resolve the lock with the pinned pip (dry run), then fetch and check the exact wheels.

    Returns {(name, version): (wheel filename, sha256)} for the wheels selected on
    this interpreter and platform. Wheels are kept in wheel_dir when given.
    """
    if sys.version_info[:2] != SUPPORTED_PYTHON or sys.platform != "linux":
        raise ToolFailure(f"Python locks are verified for Python {SUPPORTED_PYTHON[0]}.{SUPPORTED_PYTHON[1]} "
                          f"on Linux only; this is {sys.version.split()[0]} on {sys.platform}")
    ensure_tool(opts, "pip")
    pip = str(opts.tools_dir / "pip.whl" / "pip")
    with tempfile.TemporaryDirectory(dir=opts.tools_dir) as tmp:
        report = Path(tmp) / "report.json"
        res = run([sys.executable, "-I", pip, "--isolated", "--disable-pip-version-check", "--no-input",
                   "--no-cache-dir", "install", "--dry-run", "--ignore-installed", "--require-hashes",
                   "--only-binary", ":all:", "--index-url", PYPI_INDEX, "--quiet",
                   "--report", str(report), "-r", str(opts.root / lock)],
                  cwd=tmp, env=clean_env(opts, PIP_CONFIG_FILE=os.devnull))
        if res.returncode != 0:
            err = res.stderr.strip()
            if any(marker in err for marker in PIP_INPUT_ERRORS):
                raise Finding(f"{lock}: lock is incomplete, unpinned or does not match PyPI wheels: {err[-400:]}")
            raise ToolFailure(f"{lock}: pip dry-run resolution failed: {err[-400:]}")
        try:
            installs = json.loads(report.read_text())["install"]
        except (OSError, ValueError, KeyError) as exc:
            raise ToolFailure(f"{lock}: unreadable pip report: {exc}") from exc
    verified = {}
    for item in installs:
        meta, info = item.get("metadata", {}), item.get("download_info", {})
        key = (norm(meta.get("name", "")), meta.get("version", ""))
        url = info.get("url", "")
        if key not in packages:
            raise Finding(f"{lock}: resolution needs {key[0]} {key[1]}, which the lock does not pin")
        if not url.startswith(PYPI_ARTIFACT_HOST) or not url.endswith(".whl") or "#" in url or "?" in url:
            raise Finding(f"{lock}: {key[0]} {key[1]} is not a wheel from the approved PyPI artifact host")
        data, _ = http_get(url)
        digest = hashlib.sha256(data).hexdigest()
        if digest not in packages[key]:
            raise Finding(f"{lock}: {key[0]} {key[1]} wheel hash is not pinned in the lock")
        check_wheel_licence(lock, data, key, policy)
        filename = urllib.parse.unquote(url.rsplit("/", 1)[1])
        if not re.fullmatch(r"[A-Za-z0-9._+-]+\.whl", filename):
            raise Finding(f"{lock}: {key[0]} {key[1]} has an unexpected wheel filename")
        if wheel_dir:
            (Path(wheel_dir) / filename).write_bytes(data)
        verified[key] = (filename, digest)
    missing = sorted(set(packages) - set(verified))
    if missing:
        raise Finding(f"{lock}: pinned packages that the resolver did not select: {missing}")
    return verified


def audit_python(opts, py_locks, policy):
    parsed = {lock: parse_python_lock(opts.root, lock) for lock in py_locks}
    for lock, packages in parsed.items():
        verify_python_lock(opts, lock, packages, policy)
        print(f"dependency audit: {lock}: {len(packages)} PyPI wheel(s) verified "
              f"(exact, hashed, closed set, licence read from the wheel and allowed)")
    return {lock: set(pkgs) for lock, pkgs in parsed.items()}


def locked_install(opts, lock):
    """Install one audited lock into the dedicated environment <checkout>/.venv-test.

    Everything is validated before the filesystem is touched. Only the exact
    wheels that passed verification are installed, from a local directory, with
    hash checking and no index access.
    """
    root = opts.root
    files = tracked_files(root)
    lock = os.path.normpath(lock)
    if os.path.isabs(lock) or lock.startswith("..") or not PY_LOCK_RE.search(lock) or lock not in files:
        raise Finding(f"{lock}: not a tracked requirements*.txt lock inside the checkout")
    checked_input(root, files, lock)
    packages = parse_python_lock(root, lock)
    policy = load_policy(opts)
    dest = root / VENV_NAME
    if VENV_NAME in files or any(f.startswith(VENV_NAME + "/") for f in files):
        raise Finding(f"{VENV_NAME} is tracked; refusing to use it as a disposable environment")
    if dest.is_symlink() or (dest.exists() and not (dest.is_dir() and (dest / VENV_MARKER).is_file()
                                                    and not (dest / VENV_MARKER).is_symlink())):
        raise Finding(f"{VENV_NAME} exists but was not created by this installer; remove it yourself first")
    wheels = Path(tempfile.mkdtemp(dir=opts.tools_dir))
    verified = verify_python_lock(opts, lock, packages, policy, wheel_dir=wheels)
    exact = wheels / "verified-lock.txt"
    exact.write_text("".join(f"{name}=={version} --hash=sha256:{digest}\n"
                             for (name, version), (_, digest) in sorted(verified.items())))
    if dest.exists():
        shutil.rmtree(dest)
    env = clean_env(opts, PIP_CONFIG_FILE=os.devnull)
    res = run([sys.executable, "-I", "-m", "venv", "--without-pip", str(dest)], cwd=wheels, env=env)
    if res.returncode != 0:
        raise ToolFailure(f"could not create {VENV_NAME}: {res.stderr.strip()[-300:]}")
    (dest / VENV_MARKER).write_text("created by scripts/python-locked-install.sh; safe to delete\n")
    pip = [str(dest / "bin" / "python"), "-I", str(opts.tools_dir / "pip.whl" / "pip"), "--isolated",
           "--disable-pip-version-check", "--no-input"]
    for step in (["install", "--no-cache-dir", "--no-index", "--find-links", str(wheels), "--require-hashes",
                  "--no-deps", "--only-binary", ":all:", "--quiet", "-r", str(exact)], ["check"]):
        res = run(pip + step, cwd=wheels, env=env)
        if res.returncode != 0:
            raise ToolFailure(f"locked install failed at `pip {step[0]}`: {(res.stderr or res.stdout).strip()[-400:]}")
    print(f"locked install: {len(verified)} verified wheel(s) installed into {VENV_NAME}")


# ----------------------------------------------------------------------- npm

SEMVER_RE = re.compile(r"(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(-[0-9A-Za-z.-]+)?(\+[0-9A-Za-z.-]+)?")
NPM_NAME_RE = re.compile(r"(@[a-z0-9~][a-z0-9._~-]*/)?[a-z0-9~][a-z0-9._~-]*")
NPM_KEY_RE = re.compile(r"node_modules/((@[a-z0-9~][a-z0-9._~-]*/)?[a-z0-9~][a-z0-9._~-]*)"
                        r"(/node_modules/(@[a-z0-9~][a-z0-9._~-]*/)?[a-z0-9~][a-z0-9._~-]*)*")
# Version ranges in transitive declarations. Anything that names a source instead
# (alias, file, link, git, URL, GitHub shorthand, workspace) is refused.
NPM_RANGE_RE = re.compile(r"[0-9A-Za-z.*^~<>=|+ -]*")
INTEGRITY_RE = re.compile(r"sha512-([A-Za-z0-9+/]{86}==)")
DEP_FIELDS = ("dependencies", "devDependencies", "optionalDependencies")
MANIFEST_FORBIDDEN = ("workspaces", "overrides", "resolutions", "bundleDependencies", "bundledDependencies", "pnpm")


class NpmEntry:
    def __init__(self, key, name, version, resolved, integrity, raw=None):
        self.key, self.name, self.version, self.resolved, self.integrity = key, name, version, resolved, integrity
        self.raw = raw or {}


# Graph-relevant fields that npm copies from each package's own package.json into
# the lock. They are bound to the verified tarball, so the lock cannot omit or
# change an edge that the published package declares.
GRAPH_FIELDS = ("dependencies", "optionalDependencies", "peerDependencies", "peerDependenciesMeta", "os", "cpu")


def graph_fields(record):
    return {field: record.get(field) or None for field in GRAPH_FIELDS}


def npm_tarball_url(registry, name, version):
    return f"{registry}{name}/-/{name.split('/')[-1]}-{version}.tgz"


def parse_npm_lock(opts):
    """Structural checks of the supported manifest/lock pair. Returns the locked entries."""
    root = opts.root
    try:
        manifest = json.loads((root / NPM_MANIFEST).read_text())
        lock = json.loads((root / NPM_LOCK).read_text())
    except (OSError, UnicodeDecodeError, ValueError) as exc:
        raise Finding(f"{NPM_MANIFEST} or {NPM_LOCK} is not valid JSON: {exc}") from exc
    if not isinstance(manifest, dict) or manifest.get("private") is not True:
        raise Finding(f"{NPM_MANIFEST} must declare \"private\": true")
    bad = [k for k in MANIFEST_FORBIDDEN if k in manifest]
    if bad or "peerDependencies" in manifest:
        raise Finding(f"{NPM_MANIFEST} uses unsupported fields: {', '.join(bad or ['peerDependencies'])}")
    for field in DEP_FIELDS:
        deps = manifest.get(field, {})
        if not isinstance(deps, dict):
            raise Finding(f"{NPM_MANIFEST}: {field} must be an object")
        for name, spec in deps.items():
            if not NPM_NAME_RE.fullmatch(name):
                raise Finding(f"{NPM_MANIFEST}: {field} has an entry whose name is not a plain registry name")
            if not isinstance(spec, str) or not SEMVER_RE.fullmatch(spec):
                raise Finding(f"{NPM_MANIFEST}: {field} {name} must be pinned to an exact version")
    if not isinstance(lock, dict) or lock.get("lockfileVersion") != 3 or not isinstance(lock.get("packages"), dict):
        raise Finding(f"{NPM_LOCK} must be lockfileVersion 3 with a packages map")
    if "dependencies" in lock:
        raise Finding(f"{NPM_LOCK}: legacy top-level dependencies section is not allowed")
    packages = lock["packages"]
    root_entry = packages.get("")
    if not isinstance(root_entry, dict) or root_entry.get("name") != manifest.get("name"):
        raise Finding(f"{NPM_LOCK}: root entry is missing or names another package")
    if any(k in root_entry for k in MANIFEST_FORBIDDEN + ("peerDependencies",)):
        raise Finding(f"{NPM_LOCK}: root entry uses unsupported fields")
    for field in DEP_FIELDS:
        if root_entry.get(field, {}) != manifest.get(field, {}):
            raise Finding(f"{NPM_LOCK} is out of sync with {NPM_MANIFEST} ({field} differ)")
    entries = []
    for key, entry in packages.items():
        if key == "":
            continue
        if not isinstance(entry, dict) or not NPM_KEY_RE.fullmatch(key):
            raise Finding(f"{NPM_LOCK}: an entry whose path is not a node_modules chain is unsupported "
                          "(workspace, link or path entries are refused)")
        name = key.rsplit("node_modules/", 1)[1]
        version = entry.get("version")
        if entry.get("link") or entry.get("inBundle") or entry.get("bundled") or "bundleDependencies" in entry:
            raise Finding(f"{NPM_LOCK}: {key} is a link or bundled entry")
        if entry.get("name", name) != name:
            raise Finding(f"{NPM_LOCK}: {key} is an alias for another package")
        if not isinstance(version, str) or not SEMVER_RE.fullmatch(version):
            raise Finding(f"{NPM_LOCK}: {key} has no exact version")
        expected = npm_tarball_url(opts.npm_registry, name, version)
        if entry.get("resolved") != expected:
            raise Finding(f"{NPM_LOCK}: {key} does not resolve to the canonical registry tarball")
        integrity = entry.get("integrity")
        if not isinstance(integrity, str) or not INTEGRITY_RE.fullmatch(integrity):
            raise Finding(f"{NPM_LOCK}: {key} needs exactly one sha512 integrity digest")
        for field in DEP_FIELDS + ("peerDependencies",):
            declared = entry.get(field, {})
            if not isinstance(declared, dict):
                raise Finding(f"{NPM_LOCK}: {key} {field} must be an object")
            for dep, spec in declared.items():
                if not NPM_NAME_RE.fullmatch(dep):
                    raise Finding(f"{NPM_LOCK}: {key} {field} has an entry whose name is not a plain registry name")
                if not isinstance(spec, str) or not NPM_RANGE_RE.fullmatch(spec):
                    raise Finding(f"{NPM_LOCK}: {key} declares {dep} from a non-registry source")
        entries.append(NpmEntry(key, name, version, expected, integrity, entry))
    if not entries and any(manifest.get(f) for f in DEP_FIELDS):
        raise Finding(f"{NPM_LOCK} lists no packages although {NPM_MANIFEST} declares dependencies")
    return entries


def npm_env(opts, workdir):
    """Isolated npm configuration: no user/global npmrc, offline, no scripts, cache in the temp dir."""
    user, glob_ = workdir / "user.npmrc", workdir / "global.npmrc"
    user.write_text(""); glob_.write_text("")
    return clean_env(opts, npm_config_userconfig=str(user), npm_config_globalconfig=str(glob_),
                     npm_config_cache=str(workdir / "cache"), npm_config_offline="true",
                     npm_config_ignore_scripts="true", npm_config_update_notifier="false",
                     npm_config_audit="false", npm_config_fund="false", npm_config_registry=opts.npm_registry)


def check_npm_closure(opts):
    """The pinned npm proves the locked graph is complete and consistent, offline and without scripts."""
    ensure_tool(opts, "node")
    with tempfile.TemporaryDirectory(dir=opts.tools_dir) as tmp:
        work = Path(tmp)
        project = work / "project"
        project.mkdir()
        shutil.copyfile(opts.root / NPM_MANIFEST, project / "package.json")
        shutil.copyfile(opts.root / NPM_LOCK, project / "package-lock.json")
        res = run([str(opts.tools_dir / "npm"), "ls", "--all", "--package-lock-only", "--json"],
                  cwd=project, env=npm_env(opts, work), timeout=300)
        try:
            report = json.loads(res.stdout)
        except ValueError as exc:
            # npm's own diagnostics are not repeated in public logs.
            raise ToolFailure(f"npm ls failed (exit {res.returncode}); its output is withheld") from exc
        problems = report.get("problems") or []
        if problems:
            # npm's problem strings are not repeated in public logs: a static reason and a count.
            raise Finding(f"{NPM_LOCK} is not a complete, consistent graph: npm reports "
                          f"{len(problems)} missing or invalid dependency problem(s); run "
                          "`npm ls --all --package-lock-only` locally for details")
        if res.returncode != 0:
            raise ToolFailure(f"npm ls exited {res.returncode} without listing problems")


class _NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        # The destination is attacker-controllable text: never repeat it.
        raise urllib.error.HTTPError(req.full_url, code, "redirect refused", headers, fp)


# A registry download is tried at most NPM_ATTEMPTS times, waiting NPM_RETRY_DELAYS seconds
# before each further try, and only after a transient network error: a timeout (the TLS
# handshake, the response or the body) or a connection reset or aborted by the other end.
# Anything else (an HTTP status, a redirect, a size limit) fails at once, and the bytes
# of the try that succeeds get the same checks as before (the locked sha512 first).
NPM_TIMEOUT = 120
NPM_ATTEMPTS = 3
NPM_RETRY_DELAYS = (2, 4)


def transient_network_error(exc):
    """A timeout or a reset/aborted connection, raised directly or wrapped by urllib."""
    if isinstance(exc, urllib.error.HTTPError):
        return False
    if isinstance(exc, urllib.error.URLError):
        exc = exc.reason
    return isinstance(exc, (TimeoutError, ConnectionResetError, ConnectionAbortedError))


def npm_get(opts, url):
    if not url.startswith(opts.npm_registry):
        raise Finding(f"refusing a tarball outside the registry: {url}")
    opener = urllib.request.build_opener(_NoRedirect)
    for attempt in range(1, NPM_ATTEMPTS + 1):
        try:
            with opener.open(url, timeout=NPM_TIMEOUT) as resp:
                data = resp.read(NPM_TARBALL_LIMIT + 1)
            break
        except urllib.error.HTTPError as exc:
            raise ToolFailure(f"download failed or redirected: {url}: HTTP {exc.code}"
                              + (" (redirect refused)" if 300 <= exc.code < 400 else "")) from exc
        except Exception as exc:  # noqa: BLE001
            if not transient_network_error(exc):
                raise ToolFailure(f"download failed: {url}: {exc}") from exc
            if attempt == NPM_ATTEMPTS:
                raise ToolFailure(f"download failed after {NPM_ATTEMPTS} tries: {url}: {exc}") from exc
            print(f"dependency audit: {url}: {exc}; trying again ({attempt + 1} of {NPM_ATTEMPTS})",
                  file=sys.stderr)
            time.sleep(NPM_RETRY_DELAYS[attempt - 1])
    if len(data) > NPM_TARBALL_LIMIT:
        raise ToolFailure(f"tarball too large: {url}")
    return data


def read_npm_tarball(opts, entry):
    """Verify one tarball and return the licence from its own package/package.json. Nothing is extracted."""
    data = npm_get(opts, entry.resolved)
    digest = base64.b64encode(hashlib.sha512(data).digest()).decode()
    if f"sha512-{digest}" != entry.integrity:
        raise Finding(f"{entry.key}: tarball does not match the locked sha512 integrity")
    if opts.npm_keep_dir is not None and entry.name not in opts.npm_not_installed:
        # install_npm installs from exactly these verified bytes; never-installed packages are left out
        (Path(opts.npm_keep_dir) / f"{hashlib.sha512(data).hexdigest()}.tgz").write_bytes(data)
    # npm strips the single top-level directory of a tarball: usually "package/",
    # but e.g. @types packages use their own name. Every member must share it.
    manifest_bytes, top = None, None
    try:
        with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as archive:
            for count, member in enumerate(archive):
                if count >= NPM_MAX_ARCHIVE_MEMBERS:
                    raise Finding(f"{entry.key}: tarball has too many members")
                parts = [p for p in member.name.split("/") if p not in ("", ".")]
                if not parts or ".." in parts:
                    raise Finding(f"{entry.key}: tarball has an unsafe member path")
                if top is None:
                    top = parts[0]
                elif parts[0] != top:
                    raise Finding(f"{entry.key}: tarball has more than one top-level directory")
                if len(parts) >= 2 and parts[1] == "node_modules":
                    raise Finding(f"{entry.key}: tarball bundles dependencies ({top}/node_modules)")
                if parts[1:] == ["package.json"]:
                    if manifest_bytes is not None:
                        raise Finding(f"{entry.key}: tarball has more than one {top}/package.json")
                    if not member.isreg() or member.size > NPM_PACKAGE_JSON_LIMIT:
                        raise Finding(f"{entry.key}: {top}/package.json is not a bounded regular file")
                    manifest_bytes = archive.extractfile(member).read(NPM_PACKAGE_JSON_LIMIT + 1)
    except (tarfile.TarError, EOFError, OSError) as exc:
        raise Finding(f"{entry.key}: unreadable tarball: {exc}") from exc
    if manifest_bytes is None:
        raise Finding(f"{entry.key}: tarball has no top-level package.json")
    try:
        manifest = json.loads(manifest_bytes)
    except ValueError as exc:
        raise Finding(f"{entry.key}: package/package.json is not valid JSON") from exc
    if manifest.get("name") != entry.name or manifest.get("version") != entry.version:
        raise Finding(f"{entry.key}: tarball manifest is {manifest.get('name')}@{manifest.get('version')}, "
                      f"lock says {entry.name}@{entry.version}")
    if manifest.get("bundleDependencies") or manifest.get("bundledDependencies"):
        raise Finding(f"{entry.key}: package declares bundled dependencies")
    licence = manifest.get("license")
    if "licenses" in manifest or not isinstance(licence, str):
        licence = None  # missing or legacy licence metadata: refused by the caller
    return licence, graph_fields(manifest)


def check_npm_presence(manifest, entries):
    """Every declared edge (runtime, optional, required peer) must resolve to a lock entry
    by Node's lookup: the nearest node_modules/<name> from the declaring package upwards.
    Optional and platform-specific packages are not exempt: the lock must hold them all."""
    keys = {e.key for e in entries}

    def resolves(owner, dep):
        base = owner
        while True:
            if f"{base}/node_modules/{dep}".lstrip("/") in keys:
                return True
            if "/node_modules/" not in base:
                return f"node_modules/{dep}" in keys
            base = base.rsplit("/node_modules/", 1)[0]

    missing = []
    roots = [("", {f: manifest.get(f) or {} for f in DEP_FIELDS})]
    roots += [(e.key, e.declared) for e in entries]
    for owner, declared in roots:
        meta = declared.get("peerDependenciesMeta") or {}
        wanted = set(declared.get("dependencies") or {}) | set(declared.get("optionalDependencies") or {})
        wanted |= set(declared.get("devDependencies") or {})  # root only
        wanted |= {d for d in (declared.get("peerDependencies") or {}) if not (meta.get(d) or {}).get("optional")}
        for dep in sorted(wanted):
            if not resolves(owner, dep):
                missing.append(f"{dep} (needed by {owner or 'the site'})")
    if missing:
        raise Finding(f"{NPM_LOCK} omits declared dependencies: " + ", ".join(missing[:10]))


def check_not_installed_optional(entries, not_installed):
    """A never-installed package must be optional wherever it appears in the lock, so npm skips it
    when its bytes are withheld; a required package cannot be left out this way."""
    required = sorted(e.key for e in entries if e.name in not_installed and e.raw.get("optional") is not True)
    if required:
        raise Finding(f"{NPM_LOCK}: never-installed package(s) are not optional: " + ", ".join(required[:10]))


def audit_npm(opts, policy):
    entries = parse_npm_lock(opts)
    manifest = json.loads((opts.root / NPM_MANIFEST).read_text())
    unique = {(e.name, e.version, e.integrity): e for e in entries}
    verified = {}
    with concurrent.futures.ThreadPoolExecutor(max_workers=8) as pool:
        futures = {pool.submit(read_npm_tarball, opts, e): k for k, e in unique.items()}
        for future in concurrent.futures.as_completed(futures):
            verified[futures[future]] = future.result()  # Finding / ToolFailure propagate
    refused, unbound = [], []
    for entry in entries:
        licence, declared = verified[(entry.name, entry.version, entry.integrity)]
        if graph_fields(entry.raw) != declared:
            unbound.append(entry.key)
        entry.declared = declared  # from the verified artifact, not the lock
    if unbound:
        raise Finding(f"{NPM_LOCK}: dependency declarations differ from the verified tarball for "
                      + ", ".join(sorted(unbound)[:10]))
    check_npm_presence(manifest, entries)
    check_not_installed_optional(entries, policy["npm_not_installed"])
    check_npm_closure(opts)  # version ranges, now over declarations bound to the artifacts
    for (name, version, _), (licence, _) in verified.items():
        if not npm_licence_allowed(name, licence, policy):
            refused.append(f"{name}@{version} ({licence!r})")
    if refused:
        raise Finding(f"{NPM_LOCK}: licence not on the allow-list for {len(refused)} package(s): "
                      + ", ".join(sorted(refused)))
    print(f"dependency audit: {NPM_LOCK}: {len(unique)} npm tarball(s) verified "
          f"(canonical registry, sha512, declarations bound to the tarball, closed graph, "
          f"licence read from the tarball and allowed)")
    return {NPM_LOCK: {("npm", e.name, e.version) for e in entries}}


UNROUTABLE_REGISTRY = "https://registry.invalid/"


def install_npm(opts):
    """The site's install path. Audit first, keeping the verified tarball bytes; seed an empty npm
    cache from those bytes; then the pinned npm's `npm ci --offline --ignore-scripts` with isolated
    configuration and an unroutable registry, so the install makes no network request and uses no
    artifact the audit did not verify. Finally the installed tree is checked against the lock."""
    site = opts.root / Path(NPM_MANIFEST).parent
    if any((site / name).exists() for name in (".npmrc", ".yarnrc", ".yarnrc.yml", ".pnpmfile.cjs")):
        raise Finding("npm configuration files in the site directory are not allowed")
    with tempfile.TemporaryDirectory(dir=opts.tools_dir) as tmp:
        work = Path(tmp)
        keep = work / "verified"
        keep.mkdir()
        opts.npm_keep_dir = keep
        opts.npm_not_installed = load_policy(opts)["npm_not_installed"]
        try:
            audit(opts)
        finally:
            opts.npm_keep_dir = None
        ensure_tool(opts, "node")
        env = npm_env(opts, work)
        env.update(npm_config_offline="true", npm_config_registry=UNROUTABLE_REGISTRY)
        tarballs = sorted(str(p) for p in keep.glob("*.tgz"))
        npm = str(opts.tools_dir / "npm")
        # npm's own diagnostics are not repeated in public logs: only the step and exit status.
        if tarballs:
            res = run([npm, "cache", "add", "--offline", *tarballs], cwd=work, env=env, timeout=1800)
            if res.returncode != 0:
                raise ToolFailure(f"npm could not cache the verified tarballs (exit {res.returncode}); output withheld")
        res = run([npm, "ci", "--offline", "--ignore-scripts", "--no-audit", "--no-fund"],
                  cwd=site, env=env, timeout=1800)
        if res.returncode != 0:
            raise ToolFailure(f"npm ci failed (exit {res.returncode}); output withheld")
    check_installed(opts)


def check_installed(opts):
    """After `npm ci`, every installed package must be an audited lock entry, at the same path and
    version, and no never-installed package may be present."""
    entries = {e.key: e for e in parse_npm_lock(opts)}
    not_installed = load_policy(opts)["npm_not_installed"]
    site = opts.root / Path(NPM_MANIFEST).parent
    installed = []

    def walk(directory, prefix):
        if not directory.is_dir():
            return
        for child in sorted(directory.iterdir()):
            if child.name.startswith("."):
                continue  # .bin, .package-lock.json, .cache
            if child.name.startswith("@") and child.is_dir() and not child.is_symlink():
                for scoped in sorted(child.iterdir()):
                    visit(scoped, f"{prefix}{child.name}/{scoped.name}")
            else:
                visit(child, f"{prefix}{child.name}")

    def visit(path, key):
        if path.is_symlink() or not path.is_dir():
            raise Finding(f"installed tree: {key} is not a regular package directory")
        installed.append(key)
        if key.rsplit("node_modules/", 1)[1] in not_installed:
            raise Finding(f"installed tree: {key} is installed although the policy says it never is")
        entry = entries.get(key)
        try:
            manifest = json.loads((path / "package.json").read_text())
        except (OSError, ValueError):
            raise Finding(f"installed tree: {key} has no readable package.json") from None
        if entry is None or (manifest.get("name"), manifest.get("version")) != (entry.name, entry.version):
            raise Finding(f"installed tree: {key} ({manifest.get('name')}@{manifest.get('version')}) "
                          "is not in the audited lock")
        walk(path / "node_modules", f"{key}/node_modules/")

    walk(site / "node_modules", "node_modules/")
    withheld = sum(1 for e in entries.values() if e.name in not_installed)
    left_out = f"; {withheld} never-installed package(s) of the lock absent" if withheld else ""
    print(f"dependency audit: installed tree: {len(installed)} package(s), all in the audited lock{left_out}")


# ----------------------------------------------------------------------- OSV

def parse_time(value, what):
    try:
        if not isinstance(value, str) or not value.endswith("Z"):
            raise ValueError(value)
        return dt.datetime.fromisoformat(value[:19]).replace(tzinfo=dt.timezone.utc)
    except ValueError as exc:
        raise ToolFailure(f"{what} has an invalid timestamp: {value!r}") from exc


def verify_feed_archive(data, meta, generation, ecosystem, now=None):
    """Check a downloaded OSV archive against the bucket's own object metadata.

    Proves: the bytes are the object the official bucket currently serves (size,
    MD5 and generation from the storage API), the object is recent, no timestamp
    lies in the future, and the archive is a readable set of advisory records.
    It cannot prove that upstream published every advisory it should have.
    """
    now = now or dt.datetime.now(dt.timezone.utc)
    name = f"{ecosystem} advisory feed"
    try:
        size, md5, meta_generation, updated = int(meta["size"]), meta["md5Hash"], str(meta["generation"]), meta["updated"]
    except (KeyError, TypeError, ValueError) as exc:
        raise ToolFailure(f"{name}: upstream object metadata is unusable: {exc}") from exc
    if generation != meta_generation:
        raise ToolFailure(f"{name}: the downloaded archive is generation {generation}, but the upstream metadata "
                          f"reports generation {meta_generation} (a cached or replaced copy was served)")
    if len(data) != size or base64.b64encode(hashlib.md5(data, usedforsecurity=False).digest()).decode() != md5:
        raise ToolFailure(f"{name}: archive does not match upstream size/MD5 (truncated or altered download)")
    stamp = parse_time(updated, name)
    if stamp > now + FEED_CLOCK_SKEW:
        raise ToolFailure(f"{name}: upstream object time {updated} is in the future")
    if now - stamp > dt.timedelta(days=FEED_MAX_AGE_DAYS):
        raise ToolFailure(f"{name} is stale: upstream object last updated {updated[:10]}")
    try:
        with zipfile.ZipFile(io.BytesIO(data)) as archive:
            if archive.testzip() is not None:
                raise ValueError("corrupt member")
            names = [n for n in archive.namelist() if n.endswith(".json")]
            records = [json.loads(archive.read(n)) for n in names]
    except Exception as exc:  # noqa: BLE001 - truncated or corrupt archive
        raise ToolFailure(f"{name} is unreadable: {exc}") from exc
    if len(records) < FEED_MIN_ENTRIES[ecosystem]:
        raise ToolFailure(f"{name} is implausibly small: {len(records)} records")
    for record in records:
        if not isinstance(record, dict) or not record.get("id"):
            raise ToolFailure(f"{name} contains a record without an id")
        if parse_time(record.get("modified"), f"{name} record {record['id']}") > now + FEED_CLOCK_SKEW:
            raise ToolFailure(f"{name} record {record['id']} is modified in the future")


def fetch_feed(db_dir, ecosystem):
    """Download one ecosystem archive from the official OSV bucket and verify it.

    The archive is fetched by the exact generation that the storage API's metadata reports,
    not by its plain object URL: the plain URL is edge-cached for up to an hour, so after
    upstream republishes it can serve the previous generation while the metadata already
    names the new one. A generation-qualified URL can only ever return that object (or fail
    once upstream has replaced it)."""
    meta_url = f"https://storage.googleapis.com/storage/v1/b/{OSV_BUCKET}/o/" + urllib.parse.quote(f"{ecosystem}/all.zip", safe="")
    meta_raw, _ = http_get(meta_url, limit=1 << 20)
    try:
        meta = json.loads(meta_raw)
        generation = str(meta["generation"])
    except (ValueError, KeyError, TypeError) as exc:
        raise ToolFailure(f"{ecosystem} advisory feed: unreadable upstream metadata") from exc
    if not generation.isdigit():
        raise ToolFailure(f"{ecosystem} advisory feed: upstream metadata has no usable generation")
    try:
        data, headers = http_get(f"{meta_url}?alt=media&generation={generation}")
    except ToolFailure as exc:
        raise ToolFailure(f"{ecosystem} advisory feed: generation {generation}, which the upstream metadata "
                          f"reports, could not be downloaded (replaced upstream since, or unavailable; rerun): {exc}") from exc
    verify_feed_archive(data, meta, headers.get("x-goog-generation"), ecosystem)
    target = Path(db_dir) / "osv-scalibr" / ecosystem
    target.mkdir(parents=True)
    (target / "all.zip").write_bytes(data)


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
            inventory.add((pkg.get("ecosystem", ""), name, pkg.get("version", "")))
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


def scan_matches(output):
    """The scanner's matches, as (ecosystem, name, version, advisory ids), after verify_scan."""
    found = []
    for result in output.get("results", []):
        for entry in result.get("packages", []):
            pkg = entry.get("package", {})
            ids = {v.get("id", "?") for v in entry.get("vulnerabilities", [])}
            if ids:
                found.append((pkg.get("ecosystem", ""), pkg.get("name", ""), pkg.get("version", ""), ids))
    return found


def upstream_moved(opts, watch):
    """True if any watched package's latest release now declares another range for the
    dependency (read from the registry; a failed read is a tool failure, never a pass)."""
    for w in watch:
        url = f"{opts.npm_registry}{urllib.parse.quote(w['package'], safe='@')}/latest"
        try:
            meta = json.loads(npm_get(opts, url))
            declared = meta.get("dependencies", {}).get(w["dependency"])
        except (ValueError, AttributeError) as exc:
            raise ToolFailure(f"unreadable registry metadata for {w['package']}") from exc
        if declared != w["range"]:
            return w
    return None


def apply_exceptions(opts, matches, inventory):
    """Advisories left after the policy's exceptions. An exception covers only its exact
    package version and identifiers. It fails once expired, once its package is locked at
    another version (the lock moved: remove it), and once a watched upstream range changes
    (a fix can now be locked: do that and remove it)."""
    policy = load_policy(opts)
    remaining = []
    for e in policy["advisory_exceptions"]:
        locked = {v for eco, n, v in inventory if eco == e["ecosystem"] and n == e["name"]}
        if locked and e["version"] not in locked:
            raise Finding(f"the advisory exception for {e['name']} {e['version']} no longer matches the lock: remove it")
    for eco, name, version, ids in matches:
        e = next((x for x in policy["advisory_exceptions"]
                  if (x["ecosystem"], x["name"], x["version"]) == (eco, name, version)), None)
        covered = ids & e["ids"] if e else set()
        if covered:
            if opts.today < e["granted"]:
                raise Finding(f"the advisory exception for {name} {version} applies only from {e['granted']}")
            if opts.today > e["expires"]:
                raise Finding(f"the advisory exception for {name} {version} expired on {e['expires']}: "
                              f"{', '.join(sorted(ids))}")
            moved = upstream_moved(opts, e["upstream_unchanged"])
            if moved:
                raise Finding(f"the advisory exception for {name} {version} has ended: {moved['package']}'s latest "
                              f"release changed its {moved['dependency']} range; lock the fix and remove the exception")
            print(f"dependency audit: {name} {version}: {', '.join(sorted(covered))} accepted by the reviewed "
                  f"exception until {e['expires']} ({e['tracking']})")
        left = sorted(ids - covered)
        if left:
            remaining.append(f"{name} {version}: {', '.join(left)}")
    return remaining


def osv_scan(opts, rust_inventory, python_inventory, npm_inventory=None):
    ensure_tool(opts, "osv_scanner")
    config = SCRIPTS.parent / NO_EXCEPTIONS_CONFIG
    try:
        if any(l.strip() and not l.lstrip().startswith("#") for l in config.read_text().splitlines()):
            raise ToolFailure(f"{NO_EXCEPTIONS_CONFIG} must contain no settings")
    except OSError as exc:
        raise ToolFailure(f"{NO_EXCEPTIONS_CONFIG} is missing") from exc
    expected, args, ecosystems = {}, [], set()
    for lock, packages in rust_inventory.items():
        expected[str(opts.root / lock)] = {("crates.io", n, v) for n, v in packages}
        args += ["-L", f"Cargo.lock:{opts.root / lock}"]
        ecosystems.add("crates.io")
    for lock, packages in python_inventory.items():
        expected[str(opts.root / lock)] = {("PyPI", n, v) for n, v in packages}
        args += ["-L", f"requirements.txt:{opts.root / lock}"]
        ecosystems.add("PyPI")
    for lock, packages in (npm_inventory or {}).items():
        expected[str(opts.root / lock)] = packages
        args += ["-L", f"package-lock.json:{opts.root / lock}"]
        ecosystems.add("npm")
    with tempfile.TemporaryDirectory(dir=opts.tools_dir) as tmp:
        out = Path(tmp) / "osv.json"
        if opts.osv_offline_db:  # tests only: archived advisory data, no network
            db_dir = opts.osv_offline_db
        else:  # fresh, verified databases on every run; package names never leave the runner
            db_dir = Path(tmp) / "db"
            for ecosystem in sorted(ecosystems):
                fetch_feed(db_dir, ecosystem)
        res = run([str(opts.tools_dir / "osv-scanner"), "scan", "source", "--config", str(config),
                   "--offline", "--offline-vulnerabilities",
                   "--all-packages", "--format", "json", "--output-file", str(out), *args],
                  cwd=tmp, env=clean_env(opts, OSV_SCANNER_LOCAL_DB_CACHE_DIRECTORY=str(db_dir)))
        if res.returncode not in (0, 1):
            raise ToolFailure(f"OSV-Scanner failed (exit {res.returncode}): {res.stderr.strip()[-400:]}")
        try:
            output = json.loads(out.read_text())
        except (OSError, ValueError) as exc:
            raise ToolFailure(f"unreadable OSV-Scanner report: {exc}") from exc
    advisories = verify_scan(output, expected, res.returncode)
    remaining = apply_exceptions(opts, scan_matches(output) if advisories else [], set().union(*expected.values()))
    if remaining:
        raise Finding("known advisories match locked dependencies: " + "; ".join(remaining))
    total = sum(len(p) for p in expected.values())
    print(f"dependency audit: OSV scan of {total} package(s) in {len(expected)} lockfile(s): "
          + ("no advisories outside the reviewed exceptions" if advisories else "no advisories"))


# ---------------------------------------------------------------------- main

def audit(opts):
    files, cargo_tomls, cargo_locks, py_locks, npm = enumerate_inputs(opts.root)
    if not (cargo_tomls or cargo_locks or py_locks or npm):
        print("dependency audit: verified no dependency manifests or lockfiles are tracked; nothing to audit")
        return
    npm_files = [NPM_MANIFEST, NPM_LOCK] if npm else []
    print("dependency audit: tracked inputs: " + ", ".join(cargo_tomls + cargo_locks + py_locks + npm_files))
    policy = load_policy(opts)
    rust = audit_rust(opts, files, cargo_tomls, cargo_locks, policy) if (cargo_tomls or cargo_locks) else {}
    python = audit_python(opts, py_locks, policy) if py_locks else {}
    node = audit_npm(opts, policy) if npm else {}
    osv_scan(opts, rust, python, node)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--root", default=".")
    parser.add_argument("--tools-dir", required=True)
    parser.add_argument("--install-lock", metavar="LOCK",
                        help="verify LOCK and install it into the dedicated .venv-test environment")
    parser.add_argument("--check-installed", action="store_true",
                        help=f"after npm ci, check that {Path(NPM_MANIFEST).parent}/node_modules holds only audited lock entries")
    parser.add_argument("--install-npm", action="store_true",
                        help="audit, then npm ci --ignore-scripts with the pinned npm, then --check-installed")
    args = parser.parse_args(argv)
    try:
        opts = Options(args.root, args.tools_dir)
        if args.install_npm:
            install_npm(opts)
        elif args.check_installed:
            check_installed(opts)
        elif args.install_lock:
            locked_install(opts, args.install_lock)
        else:
            audit(opts)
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
