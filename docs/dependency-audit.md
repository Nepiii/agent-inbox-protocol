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
| npm | exactly `site/package.json` with `site/package-lock.json` (lockfile version 3), tracked together | any other `package.json`, npm lock, `.npmrc` or tracked `node_modules` fails |
| Any other manifest or lockfile type | none | fails until an audit is added by a reviewed change |

With no manifests at all the gate says so explicitly and passes.

## Checks

- **Inputs.** Manifests and locks must be regular tracked files inside the
  checkout. Symlinked inputs are refused.
- **Rust.** Every lock entry must come from crates.io with a SHA-256 checksum.
  Git dependencies, other registries, `registry`/`git` keys, `[patch]`/`[replace]`,
  tracked `.cargo/config` and path dependencies that are not tracked packages in
  the checkout are refused from the file contents, before Cargo runs. A pinned
  Cargo then runs `cargo metadata --locked` from an empty working directory with
  its own `CARGO_HOME`; the gate refuses to run if any Cargo configuration is on
  that lookup path, so configuration in the checkout or the owner's home is never
  read. Cargo refuses a stale lock and verifies checksums. Nothing is compiled
  and no build script runs.
- **Python.** Lock files are verified for Python 3.12 on Linux. Includes,
  options, URLs, paths, editable installs, extras, markers and ranges are
  refused. A pinned pip runs a dry-run resolution with
  `--require-hashes --only-binary :all:` against public PyPI only, which fails if
  any transitive dependency is not pinned. The gate then downloads each selected
  wheel from `files.pythonhosted.org`, checks its SHA-256 against the lock and
  reads name, version and licence from the wheel's own metadata. Nothing is
  installed by the gate.
- **npm.** The manifest must be `private`, pin every direct dependency to an
  exact version and use no workspaces, overrides, resolutions or bundled
  dependencies; the lock's root entry must match it. Every lock entry must be
  an exact version whose `resolved` is the canonical `registry.npmjs.org`
  tarball URL for that name and version, with exactly one SHA-512 integrity
  digest. Links, aliases, bundled entries and dependency declarations that name
  a file, link, git, URL, GitHub or `npm:` source are refused. The gate
  downloads each tarball without following redirects (a download that times
  out or whose connection is reset is tried again, at most three times in all,
  2 and 4 seconds apart; any other download error ends the gate at once, and
  after the third such error it ends as a tool failure), checks its SHA-512, and
  reads name, version, bundled dependencies, licence and dependency
  declarations from the tarball's own top-level `package.json`, without
  extracting or running anything. Each lock entry's `dependencies`,
  `optionalDependencies`, `peerDependencies`, `peerDependenciesMeta`, `os` and
  `cpu` must equal the verified tarball's, so the lock cannot drop or change an
  edge the published package declares; the lock's `license` field is never
  used. Every declared dependency, including optional and other-platform ones
  and required peers, must resolve to a lock entry by Node's lookup. The pinned
  npm (from the pinned Node.js) then runs `npm ls --all --package-lock-only`
  offline, with empty user and global configuration and scripts disabled, to
  check every locked version against the ranges declared for it. Dev, optional
  and other-platform packages get exactly the same checks as runtime packages.
  `dependency_audit.py --install-npm` is the site's install path: it runs the
  audit and keeps the verified tarball bytes, seeds an empty npm cache from
  exactly those bytes, then runs the pinned npm's
  `npm ci --offline --ignore-scripts` with isolated configuration and an
  unroutable registry, so the install makes no network request and uses no
  artifact the audit did not verify. Any npm configuration file in `site/` is
  refused. `--check-installed` then confirms that `site/node_modules` holds only
  audited lock entries at their locked paths and versions. Failure messages
  name the validated package or path, never a rejected URL, source
  specification or redirect destination, and npm's own output is withheld.
- **Advisories.** The gate downloads the OSV archive for each ecosystem from the
  official bucket on every run, by the exact generation the bucket's object
  metadata reports (the plain object URL is edge-cached for up to an hour and can
  serve the previous archive after upstream republishes). It checks the archive
  against that metadata (size, MD5, generation), then a pinned OSV-Scanner matches every graph
  against it offline, so package names never leave the runner. Any matching
  advisory fails, at any severity. The scanner's package inventory must equal the
  lock contents, compared by source file, ecosystem, name and version. An archive that is altered, truncated, older than 30 days,
  dated in the future or unreadable is a failure, not a pass.
- **Licences.** Every registry package must carry an SPDX expression that the
  policy in `scripts/dependency-policy.json` fully understands and allows. `OR`
  needs one alternative that is wholly on the allow-list, `AND` needs both sides.
  A `<licence> WITH <exception>` term is never eligible itself: it fails alone
  and under `AND`, but `Apache-2.0 WITH LLVM-exception OR MIT` passes as MIT.
  The exception must be one of the real SPDX exception identifiers on the
  reviewed `recognised_exceptions` list; any other exception refuses the whole
  expression. Listing an exception there never makes it allowed.
  An expression is refused as a whole if it contains an identifier that is
  neither allowed nor on the reviewed `recognised_not_allowed` list, a `+`
  suffix, `LicenseRef-*` or broken syntax. A Python wheel without SPDX metadata
  needs a reviewed exact-version entry in `python_licence_overrides`.

## Licence allow-list

| SPDX identifier | Why it is allowed |
|-----------------|-------------------|
| Apache-2.0, MIT, BSD-2-Clause, BSD-3-Clause, ISC | Baseline permissive licences |
| Unicode-3.0 | Unicode data tables in the ICU crates (reached through `url` and `idna`), `unicode-ident` and `unicode-normalization` |
| Zlib | `const_panic`, `konst`, `typewit`, `foldhash` |
| BSL-1.0 | Boost Software License 1.0, used by `xxhash-rust` |
| CDLA-Permissive-2.0 | Root certificate data in `webpki-root-certs`. A permissive data licence |
| BlueOak-1.0.0 | `lru-cache`, `sax`, `common-ancestor-path` in the website's build tooling |
| CC0-1.0 | `mdn-data` in the website's build tooling (a public-domain dedication) |
| 0BSD | `tslib` in the website's build tooling |

All of these are current SPDX identifiers for permissive terms without copyleft
conditions. Adding a licence is a reviewed change to
`scripts/dependency-policy.json`, this table and the tests.

### MPL-2.0: unmodified crates.io dependencies only

`MPL-2.0` and `MPL-2.0+` are accepted for **unmodified Rust crates from crates.io
only**. They are listed separately in the policy file, under
`allowed_unmodified_crates_io_only`, and this is the only copyleft licence accepted.

- **Why.** Seven crates that the Matrix Rust SDK depends on are under it: `as_variant`,
  `eyeball`, `eyeball-im`, `readlock`, `readlock-tokio` (`MPL-2.0`), and `imbl`,
  `imbl-sized-chunks` (`MPL-2.0+`).
- **The rule.** MPL-licensed files are never patched, vendored or copied into this
  repository. They are used only as published by their authors.
- **How the gate holds it.** A crate reaches a build only as a crates.io package whose
  checksum matches the lock; source overrides, git and path sources are refused. Such a
  package is therefore unmodified by construction. A package of this repository's own
  workspace that declares one of these licences is refused. `scripts/no-vendored-copyleft.sh`
  is a notice check: it refuses any tracked file that carries an MPL notice, and prints
  paths and a count only, never file content.
- **Two licence-notice files are exempt, by exact path.** A binary release must tell its
  recipients each MPL crate's licence and where its source is (MPL-2.0, section 3.2), and
  these crates publish no licence file. So `THIRD-PARTY-NOTICES`, generated by
  `scripts/third-party-notices.py` and checked current in CI, reproduces the MPL-2.0 text
  from `scripts/notices/MPL-2.0.txt`, which the check also pins to its SHA-256 (SPDX
  License List v3.29.0). Both are licence notices, not MPL-licensed code; the rule is
  unchanged. The same names at any other path, and any other file with a marker, are
  still refused (`scripts/no-vendored-copyleft-test.sh`).
- **What is not accepted.** MPL-2.0 for Python wheels, which stay refused until there
  is a named reason and a decision. Any other copyleft licence, any other `+` ("or
  later") form, and MPL-2.0 for code in this repository. Adding any copyleft licence is
  the project owner's decision, not a routine policy change.

Limits: the notice check looks for the licence's standard notices, so it cannot detect
copied code whose notice was removed. Redistributing an artifact that contains these
crates carries its own notice and source-availability duties; those belong to release
packaging and are not covered by this gate.

### MPL-2.0 and LGPL-3.0-or-later: exactly named, build-only npm packages

Decided by the project owner (option A, 2026-11-29). `npm_build_only_packages` in
the policy file lists **exact package names**, never patterns, that may carry one
additional licence. Any other npm package under these licences, any new platform
variant and any look-alike name is refused until a reviewed policy change adds
it. No other ecosystem gets this admission.

| Licence | Packages | Why |
|---------|----------|-----|
| MPL-2.0 | `lightningcss` and its 11 platform binaries | CSS tooling that Vite 8, and so Astro 7, requires at build time |
| LGPL-3.0-or-later | `@img/sharp-libvips-*` (10 platforms), `@img/sharp-wasm32`, `@img/sharp-win32-{arm64,ia32,x64}` | Native image library of `sharp`, an optional Astro dependency that npm always records in the lock |

Conditions:

- **Build-only (MPL).** Nothing under a copyleft licence is shipped to visitors.
  The website build records which source modules and asset sources went into each
  output of the browser bundle and of the page-rendering build, and fails if any
  comes from these packages. It also fails on a file in the output whose name is
  not an output of the bundler, a copy of a file in `site/public/` or a rendered
  route. Those two checks cover what the bundler emitted; build tooling that runs
  without contributing to an output is not observed by them.
- **Never installed (LGPL).** `sharp` and every `@img/*` package are listed in
  `npm_not_installed`. They stay in the lock, because npm records every optional
  dependency there, and the audit verifies their tarballs and licences like any
  other. The audited install does not hand their bytes to npm, so npm skips them
  as unavailable optional packages. A listed package must be optional wherever it
  appears in the lock, and the install fails if one is present afterwards. Nothing
  in the build can execute a package that is not on disk. The site uses Astro's
  passthrough image service, which does not need `sharp`, and a guard on the build
  also refuses `sharp` by name.
- **Exact output.** The build fails unless the output matches
  `site/dist-manifest.json` byte for byte: the SHA-256 of every file, reviewed with
  the change that produced it. A deploy uses that reviewed output.

### Recognised but not allowed

`recognised_not_allowed` lists identifiers the policy understands and does not accept. A
recognised identifier does not make an expression fail by being present; it simply never
satisfies it. For example `BSD-1-Clause` is recognised so that
`MIT OR Apache-2.0 OR BSD-1-Clause` (the licence of `fiat-crypto`) is decided by MIT or
Apache-2.0. `BSD-1-Clause` on its own is refused.

## Exceptions

The scanner has no configuration: `scripts/osv-scanner-no-exceptions.toml` is
deliberately empty and any other scanner or source-override configuration in the
tree fails the gate, so the scanner always reports every match. An exception is a
reviewed entry in `advisory_exceptions` in `scripts/dependency-policy.json`, applied
by the audit to the scanner's report. Each entry has:
- one npm package at one exact version, and exact GHSA identifiers;
- a grant date, and an expiry at most 31 days later (it applies from the one to the other,
  both days included);
- a reason and a tracking issue;
- the upstream dependency ranges whose change ends it (`upstream_unchanged`).

Only those identifiers for that package version are accepted; every other match
still fails. The audit fails again:
- once the expiry has passed;
- once the package is locked at another version (the entry must then be removed);
- once the latest release of a watched upstream package declares another range,
  read from the registry while the exception is in use (a failed read fails the
  gate). A fix can then be locked.

The run names each accepted advisory, its expiry and its tracking issue.

### css-what 7.0.0 (until 2027-01-21, renewed 2026-12-22)

GHSA-2xp8-p559-r942, GHSA-4x64-245j-54h4 and GHSA-9j36-46c5-8qff match css-what
7.0.0, fixed in 8.1.0. It is locked only through astro → svgo 4.1.0 (svgo's
newest release), which requires css-what ^7.0.0 and css-select ^6.0.0, so the lock
cannot move. The site's build never loads it: astro imports svgo only for its
opt-in SVG optimiser, which the site does not configure, and the site's SVGs are
read raw. `site/scripts/forbid-sharp.mjs` fails the build before any module of svgo,
css-select, css-what or domutils runs, through `require` or `import`: one asked for by that name, or
one whose resolved file belongs to them (by its real path's `node_modules` folders, or its
nearest `package.json`'s name), so a link or an alias is refused too. Its tests use inert
fixture packages. Tracking:
[#185](https://github.com/Nepiii/agent-inbox-protocol/issues/185).

### domutils 3.2.2 (until 2027-01-21)

GHSA-42h4-gpjh-8xhf, GHSA-5pwf-qwq7-cwxj, GHSA-67qx-9g9r-35qr, GHSA-f3vc-4w2g-4762,
GHSA-pvqx-4ghw-x6gp and GHSA-qx47-vpjg-465w match domutils 3.2.2, all fixed in 4.1.0. It is on the same chain: only
css-select 6.0.0 needs it (^3.2.2), and css-select is locked only through astro → svgo
4.1.0. The same reason holds, and the same guard refuses it by name and by resolved file.
Neither the built site nor the program holds any of it. The exception ends when svgo's
newest release asks for another css-select, or astro's for another svgo (css-select's own
range is not watched: its newest release, 7.0.0, already asks for another domutils).

## Tools

All tools are pinned by version and SHA-256 in `scripts/tools.sh` and unpacked
into a temporary directory: OSV-Scanner, Cargo and rustc, pip (run from its
wheel) and Node.js with its bundled npm. No owner toolchain, cache or
configuration is read or modified.

## Installing the Python test lock

`scripts/python-locked-install.sh LOCK` installs one tracked lock into the
dedicated environment `.venv-test` at the repository root. The lock passes the
same parser and wheel verification as the gate before anything on disk changes.
Only the verified wheels are installed, from a local directory, with hash
checking and no index access, followed by `pip check`. An existing `.venv-test`
is replaced only if this installer created it; anything else is left untouched
and the install is refused. The installer does not run the advisory scan; the
gate does.

## Tests

`scripts/dependency_audit_test.py` builds throwaway repositories and covers the
clean tree, valid inputs for both ecosystems, an advisory match in each (from a
synthetic advisory database), missing, invalid and stale locks, unsupported
manifests, unpinned Python input, unexpected sources, denied and unknown
licences, and scanner or feed failures. The npm cases use synthetic packages
served by a local registry on 127.0.0.1: a scoped dev dependency, an optional
platform package and a shared transitive dependency, plus omitted children,
erased edges, a dropped optional platform entry, a missing required peer,
unsatisfied ranges, alternative sources, a refused redirect, digest and tarball
mismatches, bundled dependencies, missing, unknown and forged licences, an
advisory match, a wrong-ecosystem scanner report, a missing feed, rejected
values that must not be echoed, a real pinned `npm ci --ignore-scripts` of the
fixture in which no package or root lifecycle script runs, and the
installed-tree check. The tests need network access to crates.io, PyPI, nodejs.org and the OSV
database bucket.

## Known limits

- Python locks with environment markers are refused, so one lock covers Python
  3.12 on Linux only.
- Licences of crates are read from `cargo metadata --locked --all-features`. A
  lock entry Cargo does not resolve that way cannot be licence-checked and fails
  the gate rather than passing unverified.
- A licence that is only available under a `WITH` exception, or under an
  identifier the policy does not list, is refused until a reviewed policy change.
- Feed checks prove the archive is the one the official OSV bucket serves and
  that it is recent and well formed. They cannot prove upstream published every
  advisory; the minimum record count is a sanity floor, not a completeness proof.
  MD5 is the only content hash the bucket publishes.
- npm tarballs are read whole into memory, up to 96 MiB each.
- The tests print two expected `dependency audit FAILED` lines while checking the
  command's exit codes.
