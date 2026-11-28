# Dependency audit gate

`scripts/dependency-audit.sh` runs in the required `ci` job on every pull request,
on `main`, daily and on manual dispatch. It exits `0` for a clean result, `1` for
findings (an advisory match or a policy violation) and `2` when a tool, registry
or advisory feed could not be trusted. Anything other than `0` blocks the merge.

This gate checks dependency inputs. It proves nothing about protocol behaviour.

## What is accepted

| Ecosystem | Accepted input | Everything else |
|-----------|----------------|-----------------|
| Rust | `Cargo.toml` with a tracked `Cargo.lock` that covers it | fails |
| Python | `requirements*.txt` containing only `name==version --hash=sha256:<digest>` entries | fails |
| Any other manifest or lockfile type | none | fails until an audit is added by a reviewed change |

With no manifests at all the gate says so explicitly and passes.

## Checks

- **Rust.** Every lock entry must come from crates.io with a SHA-256 checksum. Git
  dependencies, other registries, `[patch]`/`[replace]`, `.cargo/config` and path
  dependencies outside the workspace are refused. A pinned Cargo runs
  `cargo metadata --locked`, which refuses a stale lock and verifies checksums.
  Nothing is compiled and no build script runs.
- **Python.** Lock files are verified for Python 3.12. Includes, options, URLs,
  paths, editable installs, extras, markers and ranges are refused. A pinned pip
  runs a dry-run resolution with `--require-hashes --only-binary :all:` against
  public PyPI only, which fails if any transitive dependency is not pinned.
  Each selected artifact must be a wheel from `files.pythonhosted.org` whose hash
  is in the lock. Nothing is installed by the gate.
- **Advisories.** A pinned OSV-Scanner matches both graphs against OSV databases
  downloaded fresh on each run. Any matching advisory fails, at any severity. The
  scanner's package inventory must equal the lock contents, and a missing, partial
  or stale database is a failure, not a pass. Package lists are matched locally.
- **Licences.** Every registry package must carry an SPDX expression satisfied by
  the allow-list in `scripts/dependency-policy.json`. Unknown, ambiguous or
  exception-bearing terms fail. A Python distribution without SPDX metadata needs
  a reviewed exact-version entry in `python_licence_overrides`.

## Exceptions

There are none: no ignored advisories and no scanner configuration.
`scripts/osv-scanner-no-exceptions.toml` is deliberately empty and any other
scanner or source-override configuration in the tree fails the gate. An exception
needs its own reviewed policy change with an exact advisory, package and version
scope, a rationale, an owner and an expiry.

## Tools

All tools are pinned by version and SHA-256 in `scripts/tools.sh` and unpacked
into a temporary directory: OSV-Scanner, Cargo and rustc, and pip (run from its
wheel). No owner toolchain, cache or configuration is read or modified.

## Installing the Python test lock

`scripts/python-locked-install.sh LOCK [VENV]` creates an isolated virtual
environment inside the repository and installs exactly the hashed wheels, with no
dependency resolution, then runs `pip check`.

## Tests

`scripts/dependency_audit_test.py` builds throwaway repositories and covers the
clean tree, valid inputs for both ecosystems, an advisory match in each (from a
synthetic advisory database), missing, invalid and stale locks, unsupported
manifests, unpinned Python input, unexpected sources, denied and unknown
licences, and scanner or feed failures. It needs network access to crates.io,
PyPI and the OSV database bucket.

## Known limits

- Python locks with environment markers are refused, so one lock covers one
  Python version and platform family (Python 3.12, wheels selectable on Linux CI).
- Licences of crates are read from `cargo metadata --locked --all-features`. A
  lock entry Cargo does not resolve that way cannot be licence-checked and fails
  the gate rather than passing unverified.
- The tests print two expected `dependency audit FAILED` lines while checking the
  command's exit codes.
