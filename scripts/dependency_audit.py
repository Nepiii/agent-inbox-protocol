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
import tempfile
import tomllib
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
FEED_MIN_ENTRIES = {"crates.io": 500, "PyPI": 5000}  # sanity floor only, not a completeness proof
FEED_CLOCK_SKEW = dt.timedelta(minutes=10)
OSV_BUCKET = "osv-vulnerabilities"
VENV_NAME = ".venv-test"
VENV_MARKER = ".aip-locked-env"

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
        for group in (allowed, unmodified_only, recognised, exceptions):
            assert isinstance(group, list) and all(isinstance(x, str) for x in group)
        assert allowed and isinstance(overrides, dict)
        groups = [set(allowed), set(unmodified_only), set(recognised), set(exceptions)]
        assert sum(len(g) for g in groups) == len(set().union(*groups)), "lists must not overlap"
    except Exception as exc:  # noqa: BLE001 - any defect in the policy file fails closed
        raise ToolFailure(f"licence policy {POLICY_FILE} is missing or invalid: {exc}") from exc
    # "allowed" applies to every ecosystem. "crates_allowed" adds the licences accepted
    # for unmodified crates.io packages only: those are verified by checksum against the
    # lock, so they are unmodified by construction. Python wheels and this repository's
    # own workspace packages never get the extra list.
    general, crates_only, known = set(allowed), set(unmodified_only), set(recognised)
    if opts.allowed_licences is not None:  # test override: one plain allow-list
        known = (general | crates_only | known) - set(opts.allowed_licences)
        general, crates_only = set(opts.allowed_licences), set()
    return {"allowed": general, "recognised": known | crates_only,
            "crates_allowed": general | crates_only, "crates_recognised": known,
            "unmodified_only": crates_only, "exceptions": set(exceptions), "overrides": overrides}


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
    problems = []
    if forbidden:
        problems.append("source-override or scanner configuration files are not allowed: " + ", ".join(forbidden))
    if unsupported:
        problems.append("unsupported dependency manifests (no audit exists for them): " + ", ".join(unsupported))
    if problems:
        raise Finding("; ".join(problems))
    for rel in cargo_tomls + cargo_locks + py_locks:
        checked_input(root, files, rel)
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
        raise ToolFailure(f"{name}: archive generation does not match upstream metadata (changed mid-run; rerun)")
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
    """Download one ecosystem archive from the official OSV bucket and verify it."""
    obj = urllib.parse.quote(f"{ecosystem}/all.zip", safe="")
    meta_raw, _ = http_get(f"https://storage.googleapis.com/storage/v1/b/{OSV_BUCKET}/o/{obj}", limit=1 << 20)
    data, headers = http_get(f"https://{OSV_BUCKET}.storage.googleapis.com/{ecosystem}/all.zip")
    try:
        meta = json.loads(meta_raw)
    except ValueError as exc:
        raise ToolFailure(f"{ecosystem} advisory feed: unreadable upstream metadata") from exc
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
    policy = load_policy(opts)
    rust = audit_rust(opts, files, cargo_tomls, cargo_locks, policy) if (cargo_tomls or cargo_locks) else {}
    python = audit_python(opts, py_locks, policy) if py_locks else {}
    osv_scan(opts, rust, python)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--root", default=".")
    parser.add_argument("--tools-dir", required=True)
    parser.add_argument("--install-lock", metavar="LOCK",
                        help="verify LOCK and install it into the dedicated .venv-test environment")
    args = parser.parse_args(argv)
    try:
        opts = Options(args.root, args.tools_dir)
        if args.install_lock:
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
