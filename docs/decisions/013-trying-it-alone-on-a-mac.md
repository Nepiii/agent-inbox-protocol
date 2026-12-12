# Decision 013: trying it alone on a Mac, with no server and no tunnel

Status: **accepted** (2026-12-11): the Product Lead chose C, under its four hard conditions and
its isolation requirements; review-security's design sign-off at `8f802d0`. Built by
build-protocol for 0.2, after #208 and Decision 011 A, and reviewed with its evidence like any
change. Issue #210. Synthetic data only.

## The question

The guide's "Trying it alone first" lets one person make two inboxes on their own computer
and pair them. On Linux they can also run the relay themselves (`scripts/dev-relay.sh`). On a
Mac they cannot: they still need an operator's relay and an SSH tunnel to it, or a relay
someone runs over HTTPS. A person who wants to see the program work before involving anyone
has no way to do it on a Mac.

The program itself already runs on a Mac (macOS 14 or later, Apple silicon) and reaches a
relay over HTTPS. The gap is only the local relay.

## What the local relay is today, and why it is Linux-only

- **The relay:** Tuwunel 2.1.0, pinned in `scripts/relay-pins.sh` by the SHA-256 of its
  release asset and of its binary, for Linux x86_64 and Linux aarch64. Tuwunel 2.1.0
  publishes 29 release assets, all for Linux; there is no macOS build to pin.
- **Its isolation:** `scripts/relay-sandbox.sh` runs it under bubblewrap with every Linux
  namespace unshared. It listens only on a Unix socket in its own folder, and
  `scripts/relay-forward.py` offers that socket on 127.0.0.1. The property is **no outbound
  network**: the relay cannot connect anywhere, enforced by the kernel, not by its
  configuration. macOS has no Linux namespaces.
- **Its script:** `scripts/dev-relay.sh` also uses Linux tools: `ss`, `setsid` and `flock`.

## The options

### A. Tuwunel built from source on the Mac

- **What the person does:** build Tuwunel with the project's toolchain, then start it like
  `dev-relay.sh` does.
- **What it guarantees:** the same relay software as the pilot, from a pinned source commit
  rather than a pinned binary. The first build is long (Tuwunel includes RocksDB).
- **Isolation:** macOS's `sandbox-exec` with a profile that denies network access. Apple has
  deprecated `sandbox-exec`; it still ships, but its behaviour and its future are not
  documented. So "no outbound network" would rest on a deprecated mechanism, to be shown
  working on each supported macOS version, not on the kernel's namespaces.
- **Also needed:** `dev-relay.sh` rewritten without `ss`, `setsid` and `flock`, or a macOS
  version of it.

### B. The pinned Linux relay in a virtual machine or container on the Mac

- **What the person does:** install a Linux virtual machine or container runtime for macOS,
  then run the project's pinned Linux build (or Tuwunel's own published image) in it, with
  its port forwarded to 127.0.0.1 on the Mac.
- **What it guarantees:** the exact pinned binary the tests and the pilot use. No relay code
  of the project's own.
- **Isolation:** what the chosen runtime's network options enforce, for example a container
  with no network except the forwarded port. Which runtime, and what it actually guarantees,
  has to be shown before it is recommended; it is not shown here.
- **Cost to the person:** installing and trusting a runtime that is not part of the project,
  which is the opposite of "nothing to install".

### C. A practice relay inside `agent-inbox`

The protocol side is build-protocol's (who would own the stand-in).

**Why it can work at all.** The relay is untrusted by design (protocol, threat model 3.1):
it routes and stores what the program sends. Encryption, signatures, and every binding
check (B1 to B7, P5, P9 to P11) run in the program itself, through `matrix-sdk-crypto`. A
stand-in therefore needs routing and storage that behave like a Matrix homeserver's for
the calls the program makes, and no trust logic of its own.

**The surface it must serve**, from evaluation 009's table (what the program needs from a
homeserver):

| Step | Calls |
| --- | --- |
| Is it a relay? | `GET /_matrix/client/versions` |
| Account | `GET register/available`, `POST register` (the dummy stage, and the invitation stage of Decision 009) |
| Login | `POST login` (`m.login.password`) |
| Device and keys | `keys/upload`, `keys/query`, `keys/claim` |
| Cross-signing | `keys/device_signing/upload`, `keys/signatures/upload` (user-interactive auth with the password) |
| Pairing room | `createRoom` (`private_chat`, encryption in its initial state, one invite), `rooms/{id}/join` |
| Messages | `rooms/{id}/send/m.room.encrypted/{txn}`, `sendToDevice/{type}/{txn}`, `sync` |
| An existing account (#208, when merged) | `GET devices`, `POST logout` |

**The three parts most likely to drift from a real server:**

1. **Key answers.** `keys/query` and `keys/claim` must have the shapes a homeserver gives:
   the user present with an empty map when it has no keys, cross-signing keys exactly as
   uploaded with their signatures, one-time keys claimed once. The program's checks are
   strict about completeness (P11): a stand-in that answers more loosely than a real server
   would let a test pass that a real relay fails, or the reverse.
2. **Sync.** `next_batch` tokens, room events in order, to-device messages delivered and
   then deleted once acknowledged, one-time key counts, and the long-poll's timeout. The
   replay rules (T4) depend on what sync delivers and in what order.
3. **User-interactive auth.** Registration (the dummy stage, the invitation stage, and a
   session that stays the same) and the identity upload (asking for the password, or not).
   Decision 009 already showed two real servers answering these differently.

**Four conditions** (the first three build-protocol's, the fourth the Product Lead's; all four
are hard):

1. **One test suite, two relays.** The program's existing integration tests run in CI
   against the pinned Tuwunel, as today, **and** against the stand-in. A behaviour the
   stand-in gets wrong then fails CI instead of drifting unseen.
2. **Practice only, and local only.** Its own command; in-process or on the loopback
   address only; synthetic data only; never offered as a relay for two machines, and no
   path from it to a real relay's data.
3. **Said honestly.** On screen when it starts, and in the guide: it is a practice relay
   on this machine. Something that works with it is not shown to work with a real relay;
   pairing with another person needs a real one.
4. **Only the minimum.** It serves the calls in the table above, and nothing more: no
   federation, no media, no admin interface, no call the program does not make. It is not a
   general Matrix server. Its size is that surface, about a few days' work with the shared
   suite. If it has to grow past that, the project stops and revisits B.

**Size and ongoing cost.** A few days for the surface above and the shared-suite harness.
After that, a change within the table's surface needs its counterpart here, tested by the same
suite: the cost that keeps the stand-in honest. A call beyond that surface is not added: it
triggers condition 4 (stop and revisit B). Owner: build-protocol.

For the person:

- **What the person does:** run one command of the program itself; nothing to download or
  install beyond the program.
- **What it guarantees:** a stand-in that answers the calls the program makes, checked
  against the real relay by the shared test suite, for what that suite exercises. It is not
  the relay, and something that works with it is not shown to work with a real one.
- **Isolation:** practice traffic stays on this machine by design. This is not an
  operating-system network sandbox: staying on loopback limits who can connect to it, not
  what the process or its libraries could dial. The first clause is claimed only after the
  check in requirement 3 below.

**Isolation requirements** (review-security's design view; required before implementation):

1. **Its own state, synthetic only.** Practice uses fresh, private, disposable state of its
   own, and generates its own synthetic identities, credentials and pairing material. It
   never reads, reuses or changes an existing inbox, key store, relay configuration or
   credential in the environment, and accepts no relay address, credential or invitation from
   the person. Its pairing material stays within that practice session; the normal commands
   reject it. Credentials and message content stay out of its diagnostics. Before the run it
   says: "Local practice with synthetic accounts. Do not enter real credentials or messages.
   This does not test a live relay or pairing with another person."
2. **No listener if possible.** It is preferably in-process, with no listener, if that still
   exercises the program's real client path. If a listener is needed: loopback only, no way
   to change where it binds, no forwarding and no federation, and shown that an unrelated
   local client cannot use the practice session. The practice client is pinned to its own
   transport: no fallback to a remote relay and no redirect elsewhere. Routes and
   authentication stages it does not implement fail closed, and it implements only what the
   solo exercise needs. If an existing-account path is needed, it uses an account made in
   the same practice session.
3. **Checked before it is claimed.** Before saying that practice traffic stays on this
   machine, the whole practice run, the program's client included, is checked on macOS: no
   attempt to reach anything beyond this machine, and no access to the person's real inbox,
   even when a remote relay or credentials are configured. The shared suite against the
   pinned Tuwunel covers the protocol behaviour it exercises, and practice-specific tests
   cover these boundaries. Green results on both are not evidence of general Matrix
   compatibility.

### Not an option: a free hosted practice relay

The project runs no free public relay (open core: the hosted relay is a later, paid service),
so practice cannot depend on one.

## Comparison

| | A. From source | B. VM or container | C. Practice relay |
|---|---|---|---|
| The person installs | a toolchain and a long build | a runtime | nothing more |
| The relay software | Tuwunel, built locally | the pinned Tuwunel binary | a stand-in |
| No outbound network, enforced by | a deprecated macOS sandbox | the runtime, to be shown | nothing: stays on this machine by design, checked on macOS (requirement 3) |
| New code for the project | a macOS `dev-relay` | instructions, maybe a script | the stand-in and a shared test suite |
| Faithful to the real relay | yes | yes, the same binary | as far as the shared suite shows |

## Recommendation

**C, under its four conditions and its isolation requirements**, for 0.2. It is what was
asked for: one person, on a Mac, seeing the program work with nothing to install beyond the
program. Its limit is said plainly,
on screen and in the guide: a practice relay, not a relay. Pairing with another person, and
anything that counts as evidence about a real relay, still needs a real one, and the shared
test suite is what keeps the stand-in honest. build-protocol owns it.

**B** is not recommended yet. It runs the real, pinned relay, but needs a runtime the person
installs and trusts, and what that runtime's network options actually enforce has not been
shown. It can be documented later, for someone who wants the real relay on a Mac, once one
runtime has been shown.

**A** is not recommended: a long build for every person, and isolation that rests on a sandbox
Apple has deprecated, for no gain over B.

**What changes in the guide, if C is chosen:** "Trying it alone first" starts the practice
relay instead of asking for an operator's relay and a tunnel, on a Mac and on Linux alike, and
says what it is. The steps for two people are unchanged.
