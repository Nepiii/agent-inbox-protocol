# Decision 001: encrypted transport for the pilot

Status: **proposed**. Provisional until the Product Lead and the owner accept it and the
reviewer has checked its claims. Sources retrieved 2026-11-28; section 5a and the SDK
row of section 3 updated 2026-11-29; section 5b (test relay) and section 8 (the
re-examination before any release, #44) added 2026-11-29. Synthetic data only.

This record is a merge condition for the transport implementation (issue #4). It
compares three realistic options. It is not a defence of the option already in the spec:
where the evidence favours another option on a criterion, it says so.

## 1. Outcome

**Use Matrix for the pilot, as a replaceable binding, and re-examine XMTP before any
release.**

- Matrix is the only option of the three for which we found a stable, published SDK
  release with its own encrypted on-disk key store, a self-hostable relay that keeps
  messages until the recipient connects, and a specified way to pin and verify one device.
- XMTP is built on a protocol (MLS) designed for stronger properties than Megolm, shows
  the relay less about who sent a message, and its MLS code has a more recent public
  review. It is not chosen now because the variant that lets us run our own relay is
  published only as pre-releases (`8.0.0-rc1` on 2026-10-07 to `rc5` on 2026-11-16).
- Direct authenticated sessions show a relay nothing, because there is none, and for the
  same reason nothing is kept for a recipient who is not connected. Two agents on laptops
  need that durability; adding it means adding and operating a relay of some kind, which
  is the thing the other two options already provide.

The choice is **conditional**: it holds only if the #4 tests show the pinned SDK meets
T7 (section 5) and the test-relay licence question is settled (section 4, item 5). It
rests on maturity and operability for a pilot, not on Matrix having the strongest
security properties. Section 4 lists what that costs.

## 2. What the transport must do

From the spec ([protocol v0.1](../spec/v0.1/protocol.md)) and issue #4:

| # | Requirement |
|---|---|
| N1 | End-to-end encryption and authentication of content from an existing, maintained library. No cryptography designed here. |
| N2 | Store and forward: a sender can hand a message to the relay and disconnect, and the recipient gets it on its next connection, however long both were offline in between (within the relay's retention). No option lets a disconnected sender submit. |
| N3 | Peer identity that an owner can verify out of band, and that the agent can pin; a key or device change must be detectable so the agent can stop (P5, T2). |
| N4 | The library exposes what spec T7 needs: verify a device's keys against a given key, name the verified device behind each decrypted message, control exactly which devices receive keys. |
| N5 | The relay can be run locally for the pilot, with no third party receiving metadata. |
| N6 | Persistent, encrypted local key storage provided by the library. |
| N7 | Licence compatible with an Apache-2.0 project; reproducible, pinned builds. |

## 3. Comparison

| Criterion | Matrix (Olm/Megolm) | XMTP (MLS) | Direct authenticated peer-to-peer |
|---|---|---|---|
| Specification | Open spec with versioned releases; [Client-Server API v1.19](https://spec.matrix.org/v1.19/client-server-api/#end-to-end-encryption), [Megolm](https://spec.matrix.org/v1.19/olm-megolm/megolm/). Several server implementations ([list](https://matrix.org/ecosystem/servers/)). | Built on IETF MLS ([RFC 9420](https://www.rfc-editor.org/rfc/rfc9420)); the delivery and identity services are XMTP's own ([overview](https://xmtp.org/protocol/overview/)). SDK and backend come from one repository ([xmtp/libxmtp](https://github.com/xmtp/libxmtp), backend under `apps/backend`); no second implementation found. | Standard channel protocols exist: TLS 1.3 with raw public keys ([RFC 8446](https://www.rfc-editor.org/rfc/rfc8446), [RFC 7250](https://www.rfc-editor.org/rfc/rfc7250)) or [Noise](https://noiseprotocol.org/noise.html). No standard for the rest (N2). |
| Content secrecy over time | Megolm's own specification lists "lack of backward secrecy" (post-compromise security) and "partial forward secrecy" as [limitations](https://spec.matrix.org/v1.19/olm-megolm/megolm/#limitations): a compromised session key decrypts later messages of that session. Mitigation is session rotation. | MLS is designed for forward secrecy and post-compromise security (RFC 9420). XMTP states the latter conditionally: protection returns "after a suitable key update removes the attacker's access", once "an honest member contributes fresh key material" ([security](https://xmtp.org/protocol/security/#post-compromise-security)). Whether and how often such updates happen in a two-member group was not examined. | Forward secrecy per connection from the handshake. Nothing persists between connections. |
| What the relay sees (N5) | Sender user ID, room, membership, timestamps, sizes, device keys, IPs (spec section 9). The sender of every message is in cleartext. | "The backend operator can observe topic identifiers, request timing, request size, and client connection metadata" ([trust boundary](https://xmtp.org/protocol/security/#trust-boundary)). MLS framing hides the sender and content of group messages, but per the [same page](https://xmtp.org/protocol/security/#user-anonymity) the backend sees Welcome recipients ("how many groups a user was invited to"), validates identity updates and key packages (so it holds the public identity log), and can "analyze query patterns per IP address"; "query patterns can reveal relationships". No per-message sender in cleartext, unlike Matrix. | No relay, so no relay metadata. Each peer learns the other's IP address and online times. Any rendezvous or NAT-traversal server that is needed sees connection metadata. |
| Store and forward (N2) | Yes. The homeserver keeps room events, and pending to-device messages "until they are successfully delivered" ([send-to-device](https://spec.matrix.org/v1.19/client-server-api/#send-to-device-messaging)). Retention is server configuration. | Yes. The backend "provides ordered storage and delivery" ([overview](https://xmtp.org/protocol/overview/)); durable state is in PostgreSQL and retention is configured per envelope kind ([deployment](https://xmtp.org/deploy/overview/), [operations](https://xmtp.org/specs/ops-backend-operations/#1-retention)). | Not by itself. An authenticated session exists only while both ends are connected, so there is no durability for an absent recipient. It can be added with a mailbox or relay service and a protocol for encrypting to an absent peer; established ones exist, and adopting one amounts to choosing a relay-based option like the other two. Not evaluated further. |
| Identity and verification (N3) | A device has an Ed25519 key that signs its other keys; out-of-band [device verification](https://spec.matrix.org/v1.19/client-server-api/#device-verification) is specified. Matrix now prefers [cross-signing](https://spec.matrix.org/v1.19/client-server-api/#cross-signing): an account identity signs its devices. The spec pins that identity and one device (section 5). | An inbox ID with linked identities (Ethereum accounts, smart-contract wallets, passkeys) and up to 10 installations, each with its own keys; an identity can authorise a new installation ([identity](https://xmtp.org/protocol/identity/), [inboxes](https://xmtp.org/sdk/inboxes/)). Pinning the inbox ID is natural; pinning a single installation and stopping on a new one would be our own rule on top. The agent would also hold a wallet or passkey key. Not examined: how a group admits a new installation. | Pin the peer's static public key. Simple and exact. A key change is a new peer. |
| SDK availability and maturity (N4, N6) | Stable releases on crates.io. **Pinned now: `matrix-sdk-crypto` and `-common` 0.20.1 and `-sqlite` 0.20.0** (section 5a); 0.20.0 (released 2026-11-25) replaced 0.19.1 (2026-09-18) because of a SQLite advisory. `matrix-sdk-sqlite` provides an encrypted SQLite key store. The functions T7 needs exist in that source; this shows feasibility only (section 5). | Self-hosted variant: GitHub releases of [xmtp/libxmtp](https://github.com/xmtp/libxmtp/releases) tag the backend `backend-8.0.0-rc1` (2026-10-07) to `rc4` (2026-10-20) and `rc5` (2026-11-16), all marked pre-release. npm dist-tags for `@xmtp/node-sdk`: `latest` 6.1.1, `prerelease` 8.0.0-rc5. The [migration guide](https://xmtp.org/get-started/migrate-to-self-hosted/) says the new SDKs "use a backend that you operate" which "does not join or copy the previous XMTP network", so 6.1.1 and 8.0.0 are different networks. For Rust: the workspace manifest at tag `backend-8.0.0-rc5` (commit `690af7ce11`) sets `publish = false`, so the v8 crates (`xmtp_mls`, `xmtp_id`, ...) are not on crates.io and a build would pin a git revision. (A crate named `xmtp` 0.9.3 on crates.io is a third-party client from another repository; not evaluated.) T7 equivalents not examined. | Libraries exist for the channel. Not evaluated. |
| Local relay for the pilot (N5) | Expected, not yet shown. A homeserver configured for the client API with end-to-end encryption endpoints should suffice. Candidate: Synapse 1.165.0, subject to section 4 item 5. Whether our traffic works against it, or against any other server, is untested until #4; no interoperability claim is made. | Documented: one backend binary plus PostgreSQL 17 or later ([deployment](https://xmtp.org/deploy/overview/)). Pre-release. Not tried here. | Not applicable. NAT traversal between two home networks usually needs a rendezvous or relay server anyway. |
| Public security reviews found | [Least Authority, final report of 30 March 2022](https://leastauthority.com/static/publications/LeastAuthority-Matrix_vodozemac_Final_Audit_Report.pdf), covers `vodozemac` as of then, not the version pinned today. **No public audit applicable to `matrix-sdk-crypto` was found** in the sources searched (Matrix blog, Least Authority publications, the crate's documentation); others may exist. | [NCC Group public report of 9 December 2024](https://www.nccgroup.com/research/public-report-xmtp-mls-implementation-review/), a review of XMTP's MLS implementation on selected 2024 commits of `libxmtp`. It does not cover the current v8 SDK or the self-hosted backend, for which no review was found. More recent than the vodozemac report. | Not evaluated. |
| Maintenance (GitHub repository metadata, 2026-11-28) | `matrix-org/matrix-rust-sdk` last pushed 2026-11-27, `matrix-org/vodozemac` 2026-11-24; neither archived. | `xmtp/libxmtp`, which holds SDK and self-hosted backend, last pushed 2026-11-28; not archived. The backend has no separate repository. | Not evaluated. |
| Licence (N7) | `matrix-sdk-crypto`, `matrix-sdk-sqlite`, `vodozemac`: Apache-2.0 (crates.io metadata). Test relay candidate Synapse 1.165.0: `AGPL-3.0-or-later OR LicenseRef-Element-Commercial` (PyPI metadata); see section 4 item 5. | `xmtp/libxmtp` at `backend-8.0.0-rc5`: MIT (`LICENSE`, workspace manifest). | Varies. |
| Reproducibility (N7) | Exact crate versions with registry checksums in `Cargo.lock`. Planned; the lock file arrives with #4. | Would be a git revision pin plus `Cargo.lock`, on pre-release tags. | Not evaluated. |

## 4. What choosing Matrix costs

These are accepted for the pilot and must not be described as strengths.

1. **Megolm's stated limitations.** A stolen Megolm session key exposes the rest of that
   session (threat model R-4). MLS is designed to recover from this after a key update;
   we have not measured how XMTP behaves in practice.
2. **The relay sees the sender of every message** (R-1), which XMTP's framing hides.
   XMTP's backend still sees topics, timing, sizes, Welcome recipients and query patterns.
   For the pilot the relay is local and ours (decision Q3).
3. **No applicable public audit found for the library that makes our trust decisions.**
   The one report found covers the 2022 primitives. The docs must not say or imply that
   the stack is audited.
4. **Replay protection for room events is ours to keep.** The SDK does not provide it
   (section 5, finding 3); the agent tracks message indices as the Matrix spec requires.
5. **The test relay's licence is not approved.** Synapse is offered under AGPL-3.0-or-later
   or a commercial licence. Running it as a separate test process is a technical
   boundary, not a licence approval, and it is outside the dependency policy proposed in
   #13. Its use is conditional on a test-tool policy accepted by the Product Lead and the
   owner, or on an approved alternative relay. Its hash-pinned requirements file exists
   only on the #4 branch; no reproducible install is claimed here.

## 5. T7 on the pinned SDK: what was found

Found on 2026-11-28 with `matrix-sdk-crypto` 0.19.1 and synthetic accounts on a local
relay, while building #4. **Everything in this section, including the evidence table,
was produced on 0.19.1 and is kept as the historical record.** The pin moved to 0.20.0, then 0.20.1;
what was shown again on it, and how, is in section 5a.

**Finding 1: the per-event verdict covers cross-signing only.** The spec first pinned a
device key and marked that device as verified locally. With that, the SDK decrypts and
links the session to the device, but its verdict for the event is
`Unverified(UnsignedDevice)`, even though the device is marked verified. `Verified` is
reported only when the sending device is signed by a cross-signing identity that we
verified. Accepting events under device pinning would therefore have meant composing
our own verdict from three library calls (`is_owner_of_session`, `is_locally_trusted`,
the mismatched-sender check), on a path upstream describes as legacy.

**Decision taken** (Product Lead, with review-security's independent recommendation):
use cross-signing in 0.1. The spec now pins the account's master key together with the
account, room and device (protocol section 4).

| | Cross-signing adds | It costs |
|---|---|---|
| Trust | The SDK's own verdict `Verified` at decryption, and identity continuity: a replaced identity is reported by the library. | Provisioning: each agent creates an identity once; a reset or a lost store means pairing again. |
| Maintenance | The path upstream maintains, instead of one it is retiring. | Three more private keys in local custody, in the same store as the device keys. |
| Relay | Nothing. | The relay stores the public cross-signing keys and each agent's signature over its peer's master key, and may demand the account password for the identity upload. On the test relay the first upload needed no password; a reset did. |

**Finding 2: `Verified` plus "cross-signed" is not the whole rule.** The SDK's
`CrossSigned` decryption requirement also admits a device signed by an identity nobody
verified. The agent therefore requires the verdict `Verified`, the pinned master key,
the pinned device and a session received directly (not imported), and it checks the
recipients the SDK actually chose for a room key before sending, instead of relying on
the sharing strategy alone.

**Finding 3: the SDK does not reject replayed room events.** A genuine Megolm event
re-delivered under a new event ID decrypted again. The Matrix specification assigns
replay protection to the client. The agent therefore keeps, for each local pairing and
authenticated Megolm session, the highest message index it has admitted, and admits only
a strictly higher one, advancing the mark durably before the envelope is handed on (spec
T4). The index is read by the library from the authenticated ciphertext. Consequences,
all accepted for the pilot: admission is at most once, so a message is lost if the agent
stops between the advance and the hand-over; a genuine message that the relay delivers
after a later one is dropped; one mark is retained per usable session; and missing or
unreadable marks halt the pairing.

**What neither trust model protects against:** a compromised endpoint or stolen keys
(the identity keys sit in the same store as the device keys); the relay's view of
metadata (section 3, and now the verification signatures); and denial of service by the
relay or by anyone who can reset an account.

| Evidence (0.19.1, historical) | Status |
|---|---|
| T7 with cross-signing (N4) | **Verified by the independent reviewer on pull request #17 at `28771e6`**, with `matrix-sdk-crypto` 0.19.1 and synthetic accounts on Tuwunel 1.9.4 bound to loopback; the reviewer reran formatting, lints and all 13 unit and 34 relay tests. Shown there: an event is accepted only on the library's verdict for a device signed through a validated chain to the pinned peer identity, and that chain is checked on the relay's current answer, not on what the library remembers; the session key must have arrived directly from the pinned device (no imported or forwarded key); the recipients the library chose for a room key are inspected before anything is sent, and must be exactly the pinned device. Refused in the tests: wrong master key, device key or device ID; substituted, rejected or incomplete key answers; a second device, hidden or visible; a replaced identity; a third room member; a room from an earlier pairing; moved, tampered, unencrypted, replayed and reordered events. The agent's own identity is not replaced or republished on a foreign, malformed or failed answer. The branch that refuses a wrong or empty recipient set is covered by unit tests only, and no test stops the process in the middle of a write. |
| Encrypted SQLite store (N6) | Verified by the reviewer on #17 at `28771e6`: the store rejects a wrong passphrase, and after a restart the agent has the same identity and a working pairing. One writer per store; missing or damaged local state is refused. |
| Relay under test (N5) | **Tuwunel 1.9.4** (Apache-2.0, pinned release binary with pinned SHA-256, bound to 127.0.0.1) is the server all evidence in #17 was produced on. The capture test is **bounded and synthetic**: for one pairing, request and reply, none of the synthetic envelope plaintext markers appears in the recorded traffic or in the relay files that were searched, while a deliberately unencrypted canary message is found in both. It is not a general assurance about what a relay stores, about a hosted relay, or about a release. **Synapse 1.165.0 only:** findings 1 and 3 above were first observed there, before the switch, and so was the remark that the first identity upload needed no password; the password behaviour has not been checked on Tuwunel. Finding 1 concerns a trust model that was then dropped, so it was not re-run. Synapse's licence is not approved (section 4 item 5) and no Synapse file is in the repository. Nothing is claimed for any other server, and no test compares two servers. |
| Dependency licences (N7) | **Open** (see also section 5a for the tree on 0.20.0). With the policy on `main` after #15 (Unicode-3.0, Zlib, BSL-1.0 and CDLA-Permissive-2.0 allowed), the draft lockfile on the #4 branch is still refused for 7 crates under MPL-2.0 that the Matrix SDK itself depends on (`as_variant`, `eyeball`, `eyeball-im`, `readlock`, `readlock-tokio`, `imbl`, `imbl-sized-chunks`). Whether MPL-2.0 is admitted for unmodified dependencies is a licence-policy decision for the owner. The lockfile is a draft and is not accepted by this record; #4 cannot merge before the decision, and those crates are never patched or vendored. |
| XMTP hands-on | Not done. Everything in the XMTP column is from its documentation and repository, not from running it. |

## 5a. The pin moved to 0.20.0 (2026-11-29)

**Why.** [RUSTSEC-2026-0459](https://rustsec.org/advisories/RUSTSEC-2026-0459.html)
(CVE-2026-119375): SQLite before 3.54.0 can return uninitialised page-cache memory when
a database is opened together with a crafted write-ahead log whose page size differs.
The vector is local; per the advisory, it applies when a less trusted party can write
the database and its write-ahead log before the process opens them. `matrix-sdk-sqlite`
0.19.1 builds SQLite from the source bundled in `libsqlite3-sys` 0.38.2 (SQLite 3.53.x),
and the store uses a write-ahead log. Whether that condition could be met on a pilot
machine was not established; the advisory fails the dependency gate either way. A lock-file-only fix does not
exist: 0.19.1 requires `rusqlite` ^0.40.2, which requires `libsqlite3-sys` ^0.38.1.
`matrix-sdk-sqlite` 0.20.0 requires `rusqlite` ^0.41.1, hence `libsqlite3-sys` 0.39.1
with SQLite 3.54.1. Other options (another store backend, linking a system SQLite,
waiting for a 0.19.x release) were rejected by the Product Lead. `ruma` moved from 0.17
to 0.18 with it; the agent needed no source change.

**Treated as a new pin.** The findings of section 5 were made on 0.19.1. On 0.20.0 each
is now a test that observes the library itself, not the agent's defences, so that it
fails if the library changed in either direction (`tests/sdk_findings.rs`, synthetic
accounts on Tuwunel 1.9.4):

| | Observed on 0.20.0 |
|---|---|
| F1 (finding 1) | A device marked verified locally but not cross-signed gives `Unverified(UnsignedDevice)`. |
| F2 (finding 2) | The `CrossSigned` requirement admits a device of an identity nobody verified (`Unverified(UnverifiedIdentity)`); a session started after the identity was verified gives `Verified`. |
| F3 (finding 3) | A replayed room event, unchanged or under a new event ID, decrypts again. |
| F4 | A key answer in which the device's key fails its owner's signature is not taken; the library keeps its earlier copy. |
| F5 | `OnlyTrustedDevices` sends the room key only to the owner-signed device of a verified user, not to its unsigned second device. `AllDevices` sends it to both. (What else, if anything, reaches the unsigned device is not asserted.) |

Also seen, not asserted by a test: a session received *before* the sender's identity
was verified still decrypts as `Unverified(UnverifiedIdentity)` afterwards. The agent
verifies the peer before any session exists, so this does not reach it. Whether 0.19.1
behaved the same was not checked.

The upstream changelogs for 0.20.0 were read (the crypto one from the tagged source,
since the crate archive ships none). Near our use: cross-signing bootstrap now goes
through a new `reset_cross_signing`; imported room keys under `CrossSignedOrLegacy`
(the agent refuses imported sessions and uses `CrossSigned`); event-cache schema
changes in the SQLite crate, which the crypto store does not use. No change to the
crypto store's format is listed.

**Stores.** Pilot stores are created fresh on 0.20.0. Opening a store made by 0.19.1 is
not tested and not claimed. Independently of the version, on Linux (the pilot
platform; the checks need Unix ownership and modes and are not made on other
platforms), the store directory is now created for its owner only, and the agent
refuses, before anything is opened or asked of the relay, a store path that goes
through a link, a store directory that group or others can enter, a file in it that
another user made or that has a second name (a hard link), and a directory above it
that someone else could use to swap the store.

| Evidence (0.20.0) | Status |
|---|---|
| T7, store and SDK findings on the new pin | **Author's report; under independent review** on pull request #17 at `cc8d7118`, run on the author's machine against Tuwunel 1.9.4: 20 unit, 35 relay, 4 library-behaviour (F1 to F5) and the SQLite version test pass. |
| Linked SQLite | 3.54.1, read from the library at run time; a test fails below 3.54.0. |
| Dependency gate | The audit of draft #27 at `501b91f` passes on the 0.20.0 tree: 323 crates.io packages verified, no advisories. The MPL-2.0 set is unchanged by the move (the same seven crates, same versions); its admission is still the owner's decision. |

**0.20.1 (2026-12-22).** `matrix-sdk-crypto` moved to 0.20.1, the patched release for
[RUSTSEC-2026-0699](https://rustsec.org/advisories/RUSTSEC-2026-0699.html),
[-0700](https://rustsec.org/advisories/RUSTSEC-2026-0700.html),
[-0701](https://rustsec.org/advisories/RUSTSEC-2026-0701.html) and
[-0702](https://rustsec.org/advisories/RUSTSEC-2026-0702.html). It requires
`matrix-sdk-common` 0.20.1, so that crate moved with it; no other locked package changed.
The tables above record what was observed on 0.20.0.

## 5b. The test relay moved to Tuwunel 2.1.0 (2026-11-29, #54)

**Why.** Tuwunel 1.9.4 was no longer current: 2.0.0 (2026-11-10) and 2.1.0
(2026-11-26) are stable releases, and upstream's
[SECURITY.md at v2.1.0](https://github.com/matrix-construct/tuwunel/blob/v2.1.0/SECURITY.md)
says "Older releases do not receive backports". The relay is test-only and bound to
127.0.0.1, but `scripts/dev-relay.sh` points people at it, and #47 must not start from
an unsupported server.

**The pin.** Tuwunel 2.1.0, Apache-2.0, the `release-default` x86_64-v1 and aarch64-v8
Linux binaries (2.x renamed the artifacts from `release-all`), each download and the
binary in it pinned by SHA-256 in `scripts/relay-pins.sh`. The download checksums equal
the digests GitHub publishes for the release assets. An install of 1.9.4 is refused and
left as it is, as for any binary that is not the pinned one.

**The 2.x changes that touch us** (from the
[2.0.0](https://github.com/matrix-construct/tuwunel/releases/tag/v2.0.0-assets) and
[2.1.0](https://github.com/matrix-construct/tuwunel/releases/tag/v2.1.0) release notes):

| Change | Effect here |
|---|---|
| Access tokens in the query string are refused (MSC4127). | None: the agent sends its token only in the `Authorization` header (`src/transport.rs`, `bearer_auth`). |
| Room policy servers are enforced by default and fail closed (MSC4284): for a room with an `m.room.policy` event, outgoing events are sent to the policy server's federation `/sign` endpoint. | Turned off (`rooms.policy_server.enable = false`) in both relay configurations. Federation is off as before, and pairing rooms name no policy server, so this removes a path that could only fail, or be used by a peer to make sends fail. |
| Sentry reporting is built into default builds; off unless enabled. | Turned off explicitly in both configurations (`telemetry.sentry.enable = false`). |
| The configuration is organized into tables; every flat setting name keeps working throughout 2.x. | The existing flat settings are kept; the two new ones are tables. |

**Inherited configuration is contained.** Tuwunel reads `TUWUNEL_*`, `CONDUWUIT_*` and
`CONDUIT_*` variables over its file, and a variable can name another configuration file
([`src/core/config/mod.rs` at v2.1.0](https://github.com/matrix-construct/tuwunel/blob/v2.1.0/src/core/config/mod.rs)).
Both launch paths therefore start the relay with an empty environment (`env -i`); a test
for each sets synthetic overrides upstream and finds none in the running relay's
environment (`tests/dev_relay.rs`), and fails without `env -i`.

**What this shows, and what it does not.** Shown: the known outbound features are off
by configuration (federation, policy servers, Sentry), nothing inherited can change
that configuration, and the relay listens on 127.0.0.1 only. Not shown: that the relay
cannot make outbound connections. A loopback bind limits where it listens, not where it
connects; no network namespace or firewall confines it, and no test captures its own
outbound traffic. The Product Lead accepted this scope for #54 (2026-11-29) and made
enforced egress control a requirement of #47.

**Evidence produced on 1.9.4 stays as it was recorded** (sections 5 and 5a, and the
review of #17): it names the server it was produced on. On 2.1.0, every relay, store,
SDK-behaviour and built-program suite was run again for #54; the pull request and its
exact-head review hold the result.

## 5c. The test relay's egress is enforced (2026-11-29, #47)

Section 5b recorded that a loopback bind limits where the relay listens, not where it
connects. The relay now runs in a sandbox (`scripts/relay-sandbox.sh`, bubblewrap with
every namespace unshared): a private network namespace with only its own loopback, so
it has no IP route to this machine's network or beyond; an empty environment
(bubblewrap sets `PWD`); and, of the machine's files, only `/usr`, the system CA
bundle, the installed relay and its own directory, all read-only except that directory.
It listens only on a Unix socket there (`http.listen.unix_socket_path`, no TCP address,
mode 600): that socket is deliberately reachable from the host, by its owner, and
`scripts/relay-forward.py` (Python standard library only) offers it on 127.0.0.1 and
refuses any other address. The forwarder holds no lock and ends with the process that
started it; the sandbox ends with its parent. Every supported Tuwunel launch behind the
evidence, `scripts/dev-relay.sh` and every relay test, uses this setup; the optional
developer cross-check with Synapse does not.

Shown by tests (`tests/dev_relay.rs`): a probe started through the same sandbox reaches
neither a TCP nor a UDP listener on the host's 127.0.0.1, while the same probe outside
it reaches both (the control); the running relay's network namespace differs from the
host's, for both launch paths; and the forwarder refuses any address but 127.0.0.1,
leaving nothing bound. With the network shared, the first two tests fail.

Also shown: the socket is the current user's, mode 600, for both launch paths; and a
launcher killed outright leaves neither the relay nor the forwarder running, and the
name can be started again (`tests/dev_relay.rs`).

Not shown: that a process in the sandbox can reach nothing at all on this machine (the
Unix socket and the files it shares are local channels by design), or that the sandbox
is a general boundary between processes beyond the network; and anything about a relay
used from a second machine as a whole: that path is documented in
[Two machines](../two-machines.md), and its acceptance is #48.

## 6. When to reopen

The triggers for the next release are in section 8.4; this list is kept as it was
written for the pilot.


- XMTP's self-hosted SDK and backend reach a stable release, or an audit of them is
  published.
- The #4 tests show the pinned Matrix SDK does not meet T7.
- The pilot needs a hosted relay or multi-device agents: both weaken Matrix's position
  (metadata; cross-signing) relative to XMTP.
- A published audit or a serious advisory changes the picture for either stack (an
  advisory already moved the pin once; section 5a).
- No relay acceptable under the test-tool policy can be found for Matrix.

To keep reopening cheap, the contract is already split: spec sections 5 to 8 (envelope,
request, facts, decision, release) do not depend on Matrix; sections 3, 4.1 and 9 are the
Matrix binding. The implementation keeps the same boundary (a transport interface under
the agent). Moving to XMTP would replace the binding and the pairing material, not the
rules.

## 7. What v0.1 is compatible with

| Claim | True? |
|---|---|
| A Matrix homeserver can relay Agent Inbox traffic. | Intended: the design uses only Client-Server API v1.19 operations (rooms, sync, end-to-end encryption key endpoints, send-to-device). **Untested**; no server has been shown to work yet, and no cross-server claim is made. |
| Another Matrix client can take part in a pairing. | No. Events are a custom, unstable type, and only the pinned device is accepted. |
| Agent Inbox v0.1 is A2A-compatible, or an A2A client can talk to an Agent Inbox agent. | **No.** v0.1 implements no A2A binding (JSON-RPC, gRPC or HTTP+JSON), no A2A operations and no Agent Card. A2A requires even a custom binding to implement all core operations ([§12.1](https://a2a-protocol.org/latest/specification/#121-binding-requirements)); v0.1 does not. |
| What v0.1 takes from A2A. | Object shapes only: `Message`, `Task`, `Artifact`, the `TASK_STATE_*` names, and the extension-URI convention ([A2A v1.0.0 §4.1](https://a2a-protocol.org/latest/specification/#41-core-objects)). This keeps a later gateway possible; it is not interoperability. |
| Agent Inbox is compatible with ACP. | No. Nothing from ACP is used. |

[Recommendation 001](../recommendations/001-acp-a2a-review.md) explains why A2A's own
transport was not used. It does not by itself justify Matrix; this record does that.

## 8. Re-examination before any release (2026-11-29, #44)

Section 1 required XMTP to be re-examined before any release. This is that
re-examination, from primary sources only, as of 2026-11-29. Nothing was installed or
run for it: every item was read from a specification, an official repository, release
or registry metadata, or an audit report. XMTP's documentation was read at the source
of xmtp.org, `apps/docs` and `docs/specs` in
[xmtp/libxmtp](https://github.com/xmtp/libxmtp) at `main` commit `18955abd48`
(2026-11-23, the newest on `main`); its code at tag `backend-8.0.0-rc5` (commit
`690af7ce11`). Each row says what was verified; what is inferred is marked as such.

### 8.1 Outcome

**Keep Matrix, with named reopen triggers for the next release (8.4).** XMTP's
self-hosted stack is still published only as pre-releases; has no published Rust SDK,
so a Rust agent would need git dependencies, which the dependency gate refuses; builds
in its own workspace with a modified MPL-2.0 fork that the policy refuses as well; has
no audit of the version that would be used; and, as documented, adds a peer's new
installation to a conversation automatically. Pairing needs more than learning of that:
no key may reach a device the owner did not approve, even one the agent has not
noticed yet (P5, B7), and nothing documented holds the change for the agent to decide. Matrix's position is
unchanged on every criterion below, except that its test relay had to move to a
supported release (section 5b, #54). The reasons in section 4 for treating Matrix's
costs as costs still hold.

### 8.2 Comparison as of 2026-11-29

| Criterion | Matrix (pinned SDK, Tuwunel test relay) | XMTP (self-hosted, v8) |
|---|---|---|
| Stable self-hosted availability | Stable. Tuwunel 2.1.0 (2026-11-26, not a pre-release), Apache-2.0; 1.9.4 gets no fixes ([SECURITY.md](https://github.com/matrix-construct/tuwunel/blob/v2.1.0/SECURITY.md)), so the test relay moved (5b). Specification v1.19 is current (2026-07-08; `spec.matrix.org/v1.20/` answers 404). | Pre-release only. The only backend releases are `backend-8.0.0-rc1` to `rc5` (2026-10-07 to 2026-11-16), all marked pre-release, plus two `1.12.0-dev` builds; no non-rc 8.x tag. `rc5` is not on `main` (diverged: 6 ahead, 16 behind). The docs recommend **rc4** ("Use 8.0.0-rc4 for Browser, Node, React Native, Kotlin, Swift, Agent, and the backend", `migrate-to-self-hosted.mdx`), and say "There is no supported in-place upgrade path yet, so a schema change can require a fresh database" (`deploy/overview.md`). |
| Published Rust SDK | `matrix-sdk-crypto`, `-common`, `-sqlite` 0.20.0 and `vodozemac` 0.11.2 are the newest on crates.io (none newer, none of these yanked). | None. `xmtp_mls`, `xmtp_id` and `xmtp_sdk` do not exist on crates.io; the workspace sets `publish = false` at rc5; `xmtp_sdk` is described as a "UniFFI facade". The docs name five platform SDKs ("All five platform SDKs use `conversations.syncAll`", `sdk/sync.mdx`), none in Rust. npm `@xmtp/node-sdk`: `latest` 6.1.1 (the previous network), `prerelease` 8.0.0-rc5. A Rust agent would therefore depend on the v8 crates by git revision, which the dependency gate refuses: it admits crates.io sources only (`scripts/dependency_audit.py`). |
| Audits | Unchanged: the only public audit found is Least Authority's vodozemac report, final 30 March 2022 (it resolves; the vodozemac README at 0.11.2 still cites it). None found for `matrix-sdk-crypto` (its README does not mention one). | Unchanged: NCC Group's review of the MLS implementation, report of 9 December 2024 (it resolves). The XMTP site itself says "The 2024 audit does not certify every subsequent change or deployment." None found for v8 or the self-hosted backend. |
| What the relay sees | Unchanged (section 9 of the protocol; threat model 3.1): sender, room, event ID, timestamps, sizes and device keys in cleartext. No released specification hides this metadata. | Unchanged: "The backend operator can observe topic identifiers, request timing, request size, and client connection metadata." MLS PrivateMessage framing hides the sender of group messages; the backend "does not verify MLS group membership or MLS signatures on group messages", sees Welcome recipients ("how many groups a user was invited to") and can analyse "query patterns per IP address" (`protocol/security.md`). It is also trusted for the order of the identity log: "A client trusts the backend for the order of an association log it first reads." (IDENT). |
| Store and forward, both ends offline | Unchanged: room events are stored; to-device messages are kept until delivered; retention is server configuration (no specification rule). | Retention per envelope kind, default `group_message_seconds = 7776000` (90 days) (CONF); identity updates, commits and proposals are exempt: "An exempt envelope is never deleted" (OPS). Deletion at expiry is not implemented: "Deletion of an envelope after its expiry is not performed today", and "a row past its expiry stays readable for as long as the database keeps it" (OPS). |
| Identity and device changes | The pinned SDK reports a changed identity at 0.20.0 (`IdentityState::PinViolation`, `VerificationViolation` on docs.rs); the agent halts the pairing on a change and sends room keys only to the pinned device (sections 5, 5a). | A new installation of a peer is added to the group by **any member**, by rule: GMOD-029 "the client MUST publish a membership change that raises the entry to that sequence id and makes the expected additions and removals", and "No bound applies while all members are offline" (GMOD). Apps get events for their **own** installations (`identity.own_installation_added`, `_revoked`) and for inbox membership (`conversation.membership_changed`), not for another inbox's installations (EVENT). The group permission policies govern inboxes (`insert_policy`, `delete_policy` of the membership component), not a member's installations (PERM). *Inferred:* the most an agent could do from the documented interfaces is notice the change by reading the identity state and then stop the conversation itself. That is not the pairing guarantee: P5 and B7 also mean that no key reaches a device the owner did not approve, including one the agent has not noticed yet. Under the documented behaviour, a membership refresh admits the new installation without waiting for the app. Whether XMTP can be used so that the agent holds such a change, or the sending of keys, until it has verified the pin was not examined. |
| Multi-device | One device per agent (decision Q4); a second device of the peer gets no room key. | "Each installation has independent keys and local state. The default limit is 10 installations per inbox." (`protocol/identity.md`); the limit is a "client-side ceiling" and "No validator rejects an update for exceeding it" (IDENT). History moves only by an archive the app exports: "Import does not grant MLS membership or provide group secrets." (`sdk/backups.mdx`). |
| Licence and dependency fit | Apache-2.0 crates; the same seven MPL-2.0 crates as in section 5a, all unmodified crates.io crates, which the policy admits (`scripts/dependency-policy.json`). The dependency gate passes on `main`. | libxmtp is MIT. Its workspace replaces `hpke-rs` from crates.io with a **modified fork**: `[patch.crates-io]` points `hpke-rs`, `hpke-rs-crypto`, `hpke-rs-libcrux` and `hpke-rs-rust-crypto` at `github.com/xmtp/hpke-rs` rev `78103b0286` ("xmtp/hpke-rs fork of v0.6.1 with the patched libcrux KEM"), whose manifest says `license = "MPL-2.0"` and which is a fork of `celabshq/hpke-rs`, 4 commits ahead. The policy admits MPL-2.0 for unmodified crates.io crates only, so that fork is refused today, whatever else is decided about MPL-2.0. This concerns builds rooted in XMTP's own workspace (its bindings and backend). A Rust agent depending on the v8 crates would **not** inherit the patch: "Cargo only looks at the patch settings in the `Cargo.toml` manifest at the root of the workspace. Patch settings defined in dependencies will be ignored." ([Cargo Reference, Overriding Dependencies](https://doc.rust-lang.org/cargo/reference/overriding-dependencies.html)). It would build against crates.io `hpke-rs` unless it repeated the patch, and the dependency gate refuses a `[patch]` as it refuses a git source. Whether the v8 crates work against unpatched crates.io `hpke-rs` was not examined. |
| Migration cost for this code | None. | Spec sections 5 to 8 and the code that implements them do not depend on Matrix: `envelope`, `inbox`, `owner`, `release`, `requester`, `endpoint`, `bridge` and `storedir`, about 8,500 lines, and about 6,100 lines of their tests would stay. Replaced: the Matrix binding, `agent.rs` (about 2,950 lines of identity, pairing, binding and encryption), `transport.rs` (the client-API calls) and `pairing.rs`; the stored-event shape in `queue.rs` (its ordering and deadline rules would carry over); the relay-facing parts of `cli.rs`; spec sections 3, 4, 4.1 and 9 and threat model 3.1; about 5,600 lines of relay-bound tests, including every T7 and SDK-behaviour test; the test relay (a backend plus PostgreSQL 17 instead of one binary). New identity material per agent: an Ethereum key or a passkey as recovery identifier. |

### 8.3 What stays true from section 1

Matrix is chosen for maturity and operability, not for having the stronger security
properties: XMTP's MLS design is still the one built for post-compromise security and
hides the per-message sender from the relay (section 3). Section 4's costs of Matrix
stay costs, and the documentation must not present the stack as audited.

### 8.4 Reopen triggers for the next release

Reopen this decision when any of these is true:

1. **XMTP self-hosted becomes stable**: a backend release and the SDK a Rust agent
   would use that are not pre-releases, with a supported upgrade path.
2. **A Rust client for it is published**, or can be built from unmodified crates.io
   dependencies, so that it passes the dependency policy without an exception.
3. **A public audit covers what would be run**: XMTP v8 and its self-hosted backend, or,
   for Matrix, `matrix-sdk-crypto`.
4. **XMTP can hold a peer's new installation for the agent's decision**: a documented
   way for the agent to keep a new installation of the peer out of the conversation, and
   out of any key material, until it has verified the pin, so that P5 and B7 hold for a
   device the agent has not seen as well as for one it has. A prompt notification alone
   is a reason to look again, not this; the capability must be shown working before
   adoption.
5. **The pilot needs a hosted or shared relay, or multi-device agents** (as in section
   6): both weigh against Matrix's metadata exposure and its single-device pin.
6. **The pinned Matrix stack loses support**: an advisory without a fix the pinned SDK
   accepts, the pinned SDK or the test relay no longer maintained, or a specification
   change that the pinned SDK does not follow.
7. **MLS ships for Matrix** in a released specification and in the SDK
   (MSC2883, MSC4038, MSC4244 and MSC4256 are all open, unmerged, as of 2026-11-29).

Related: the test relay's move to Tuwunel 2.1.0 is section 5b (#54); enforced egress
control for a relay across machines is a requirement of #47.
