# Decision 001: encrypted transport for the pilot

Status: **proposed**. Provisional until the Product Lead and the owner accept it and the
reviewer has checked its claims. Sources retrieved 2026-11-28. Synthetic data only.

This record is a merge condition for the transport implementation (issue #4). It
compares three realistic options. It is not a defence of the option already in the spec:
where the evidence favours another option on a criterion, it says so.

## 1. Outcome

**Use Matrix for the pilot, as a replaceable binding, and re-examine XMTP before any
release.**

- Matrix is the only option of the three that today has a released, pinned SDK with its
  own encrypted on-disk key store, a self-hostable relay that stores messages while both
  agents are offline, and a specified way to pin and verify one device.
- XMTP has the better cryptographic protocol (MLS) and leaks less to the relay, and its
  SDK core has a more recent public audit. It is not chosen now because the variant that
  lets us run our own relay exists only as release candidates published this month.
- Direct peer-to-peer leaks the least and fails the requirement that matters most for
  two agents on laptops: nothing is delivered while either one is offline, unless we
  build the store-and-forward and offline key agreement ourselves, which this project
  must not do.

The choice of Matrix therefore rests on maturity and operability for a pilot, not on
Matrix having the strongest security properties. Section 4 lists what that costs.

## 2. What the transport must do

From the spec ([protocol v0.1](../spec/v0.1/protocol.md)) and issue #4:

| # | Requirement |
|---|---|
| N1 | End-to-end encryption and authentication of content from an existing, maintained library. No cryptography designed here. |
| N2 | Delivery when sender and recipient are not online at the same time, including both offline. |
| N3 | Peer identity that an owner can verify out of band, and that the agent can pin; a key or device change must be detectable so the agent can stop (P5, T2). |
| N4 | The library exposes what spec T7 needs: verify a device's keys against a given key, name the verified device behind each decrypted message, control exactly which devices receive keys. |
| N5 | The relay can be run locally for the pilot, with no third party receiving metadata. |
| N6 | Persistent, encrypted local key storage provided by the library. |
| N7 | Licence compatible with an Apache-2.0 project; reproducible, pinned builds. |

## 3. Comparison

| Criterion | Matrix (Olm/Megolm) | XMTP (MLS) | Direct authenticated peer-to-peer |
|---|---|---|---|
| Specification | Open spec with versioned releases; [Client-Server API v1.19](https://spec.matrix.org/v1.19/client-server-api/#end-to-end-encryption), [Megolm](https://spec.matrix.org/v1.19/olm-megolm/megolm/). Several server implementations ([list](https://matrix.org/ecosystem/servers/)). | Built on IETF MLS ([RFC 9420](https://www.rfc-editor.org/rfc/rfc9420)); the delivery and identity services are XMTP's own ([overview](https://xmtp.org/protocol/overview/)). One vendor implements both SDK and backend. | Standard channel protocols exist: TLS 1.3 with raw public keys ([RFC 8446](https://www.rfc-editor.org/rfc/rfc8446), [RFC 7250](https://www.rfc-editor.org/rfc/rfc7250)) or [Noise](https://noiseprotocol.org/noise.html). No standard for the rest (N2). |
| Content secrecy over time | Weaker. Megolm by itself has no post-compromise security and only partial forward secrecy ([limitations](https://spec.matrix.org/v1.19/olm-megolm/megolm/#limitations)); mitigated by session rotation. | Stronger. MLS gives forward secrecy and post-compromise security through commits ([XMTP security](https://xmtp.org/protocol/security/#post-compromise-security), RFC 9420). | Forward secrecy per connection from the handshake. Nothing persists between connections. |
| What the relay sees (N5) | Sender user ID, room, membership, timestamps, sizes, device keys, IPs (spec section 9). The sender of every message is in cleartext. | Topic identifiers, timing, sizes, connection metadata; the sender of a group message is hidden by MLS framing; "query patterns can reveal relationships" ([trust boundary](https://xmtp.org/protocol/security/#trust-boundary)). Less than Matrix. | No relay. Each peer learns the other's IP address and online times. Least metadata of the three, if a direct connection is possible at all. |
| Both endpoints offline (N2) | Yes. The homeserver stores room events and pending to-device messages until the device syncs ([send-to-device](https://spec.matrix.org/v1.19/client-server-api/#send-to-device-messaging)). | Yes. The backend "provides ordered storage and delivery"; state is in its PostgreSQL database ([deployment](https://xmtp.org/deploy/overview/)). | **No.** Both handshakes are interactive. Offline delivery needs a mailbox service and asynchronous key agreement with prekeys, i.e. building a relay and assembling a messaging protocol. Out of bounds under N1. |
| Identity and verification (N3) | A device has an Ed25519 key that signs its other keys; out-of-band [device verification](https://spec.matrix.org/v1.19/client-server-api/#device-verification) is specified. Fits "pin one device". Matrix now prefers cross-signing, which the spec does not use (Q4). | An inbox ID with linked identities (Ethereum accounts, smart-contract wallets, passkeys) and up to 10 installations, each with its own keys; an identity can authorise a new installation ([identity](https://xmtp.org/protocol/identity/), [inboxes](https://xmtp.org/sdk/inboxes/)). Pinning the inbox ID is natural; pinning a single installation and stopping on a new one would be our own rule on top. The agent would also hold a wallet or passkey key. Not examined: how a group admits a new installation. | Pin the peer's static public key. Simple and exact. A key change is a new peer. |
| SDK availability and maturity (N4, N6) | Released: [`matrix-sdk-crypto` 0.19.1](https://github.com/matrix-org/matrix-rust-sdk/releases/tag/matrix-sdk-0.19.1) (2026-09-18) and `matrix-sdk-sqlite` 0.19.1 on crates.io, with an encrypted SQLite key store. T7 functions are present in the pinned source (section 5). | Self-hosted variant: SDKs and backend at `8.0.0-rc4`/`rc5`, release candidates dated 2026-11-16; "the backend does not join or copy the previous XMTP network" ([migration guide](https://xmtp.org/get-started/migrate-to-self-hosted/)). The stable Node SDK (6.1.1) targets the earlier shared network. Rust crates live in [xmtp/libxmtp](https://github.com/xmtp/libxmtp) and are not published on crates.io, so a Rust build would pin a git revision. T7 equivalents not examined. | Mature libraries exist for the channel only. Not evaluated further because the option fails N2. |
| Local relay for the pilot (N5) | Yes. Any homeserver; Synapse 1.165.0 installs on this host from PyPI with hash-pinned requirements. Running it under test is part of #4. | Yes in principle: one backend binary plus PostgreSQL 17 ([deployment](https://xmtp.org/deploy/overview/)). Release candidate. Not tried here. | Not applicable. NAT traversal between two home networks usually needs a rendezvous or relay server anyway. |
| Audit | `vodozemac` (the Olm/Megolm primitives): one public audit, [Least Authority, report of 2022-03-30](https://leastauthority.com/static/publications/LeastAuthority-Matrix_vodozemac_Final_Audit_Report.pdf), on a 2022 version. **No published audit of `matrix-sdk-crypto` found.** | `libxmtp`: [NCC Group public report, 2024-12-09](https://www.nccgroup.com/research/public-report-xmtp-mls-implementation-review/), on a 2024 commit, before the self-hosted backend existed. No audit of the self-hosted backend found. More recent and broader than Matrix's. | Depends on the library; not evaluated. |
| Maintenance | `matrix-rust-sdk` and `vodozemac` pushed within 5 days of retrieval; not archived. | `libxmtp` pushed within 1 day; not archived. Architecture changed this year. | Not evaluated. |
| Licence (N7) | SDK Apache-2.0. Synapse is AGPL-3.0-or-later or commercial; used here only as a separate test process, never linked or shipped. | SDK and backend repositories MIT. | Varies. |
| Reproducibility (N7) | Exact crate versions and `Cargo.lock`; registry checksums. | Git revision pin plus `Cargo.lock`; pre-release tags. | Not evaluated. |

## 4. What choosing Matrix costs

These are accepted for the pilot and must not be described as strengths.

1. **Weaker protocol properties than MLS.** A stolen Megolm session key exposes the rest
   of that session (threat model R-4). XMTP would not have this weakness.
2. **More relay metadata than XMTP.** The relay sees who sent each message (R-1). For the
   pilot the relay is local and ours (decision Q3); a hosted Matrix relay would be a worse
   metadata recipient than a hosted XMTP backend.
3. **The state machine is unaudited.** The audit covers the 2022 primitives, not the
   library that makes our trust decisions. The docs must not say or imply "audited".
4. **Deviation from current Matrix guidance.** We pin device keys directly instead of
   cross-signing, and the test relay (Synapse) is a large AGPL server.

## 5. Evidence still owed

| Item | Status |
|---|---|
| T7 on the pinned SDK (N4) | **Not yet demonstrated.** Read in the source of `matrix-sdk-crypto` 0.19.1: `Device::ed25519_key`, `set_local_trust`, `is_locally_trusted`; `EncryptionInfo { sender, sender_device, verification_state }` from `decrypt_room_event`; `CollectStrategy::OnlyTrustedDevices` for `share_room_key`. Presence of an API is not proof of behaviour. The #4 pull request must show, on synthetic accounts against a local relay, that a wrong key, an unverifiable session and an extra device are refused, and that room keys go to the pinned device only. If it cannot, this decision falls. |
| Encrypted SQLite store survives restart (N6) | Not yet demonstrated; test owed in #4. |
| XMTP hands-on | Not done. Everything in the XMTP column is from its documentation and repository, not from running it. |

## 6. When to reopen

- XMTP's self-hosted SDK and backend reach a stable release, or an audit of them is
  published.
- The #4 tests show the pinned Matrix SDK does not meet T7.
- The pilot needs a hosted relay or multi-device agents: both weaken Matrix's position
  (metadata; cross-signing) relative to XMTP.
- A published audit or a serious advisory changes the picture for either stack.

To keep reopening cheap, the contract is already split: spec sections 5 to 8 (envelope,
request, facts, decision, release) do not depend on Matrix; sections 3, 4.1 and 9 are the
Matrix binding. The implementation keeps the same boundary (a transport interface under
the agent). Moving to XMTP would replace the binding and the pairing material, not the
rules.

## 7. What v0.1 is compatible with

| Claim | True? |
|---|---|
| A Matrix homeserver that implements Client-Server API v1.19 can relay Agent Inbox traffic. | Yes, by design; tested so far only as far as #4 gets with Synapse. |
| Another Matrix client can take part in a pairing. | No. Events are a custom, unstable type, and only the pinned device is accepted. |
| Agent Inbox v0.1 is A2A-compatible, or an A2A client can talk to an Agent Inbox agent. | **No.** v0.1 implements no A2A binding (JSON-RPC, gRPC or HTTP+JSON), no A2A operations and no Agent Card. A2A requires even a custom binding to implement all core operations ([§12.1](https://a2a-protocol.org/latest/specification/#121-binding-requirements)); v0.1 does not. |
| What v0.1 takes from A2A. | Object shapes only: `Message`, `Task`, `Artifact`, the `TASK_STATE_*` names, and the extension-URI convention ([A2A v1.0.0 §4.1](https://a2a-protocol.org/latest/specification/#41-core-objects)). This keeps a later gateway possible; it is not interoperability. |
| Agent Inbox is compatible with ACP. | No. Nothing from ACP is used. |

[Recommendation 001](../recommendations/001-acp-a2a-review.md) explains why A2A's own
transport was not used. It does not by itself justify Matrix; this record does that.
