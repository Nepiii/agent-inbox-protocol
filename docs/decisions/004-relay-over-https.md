# Decision 004: reaching a relay over HTTPS (the client side)

Status: **proposed**. Design before code, for review by review-security (the relay
boundary, how a relay is named and trusted, where credentials may go) and the Product Lead.
Roadmap #172 (0.2), issue #173. Hosting a public relay is out of scope: that is the owner's
decision, on its own card. Synthetic data only.

## 1. The problem

The program accepts only a relay on the same machine: `http://127.0.0.1:<port>` or
`http://[::1]:<port>`. Two people on two computers therefore need SSH accounts on the
relay's machine and a tunnel each (`docs/two-machines.md`, the guide's step 2). That is the
biggest wall left in pairing two people.

**The goal:** `agent-inbox` reaches a relay over HTTPS with full certificate verification,
keeping every rule of the relay boundary. `setup` and `status` accept an `https://` relay.
Plain HTTP to loopback stays, as the default for local use.

**What must not change:**
- The relay boundary (threat model, "Relay boundary"):
  - no redirect is followed and no proxy is used;
  - only client-API paths (`/_matrix/client/`) are sent;
  - response bodies are bounded (`MAX_RESPONSE_BYTES`), each exchange has a deadline, and
    responses are strict JSON.
- **Credentials go to one origin only:** the account password (at registration and login)
  and the access token are sent only to the relay origin the inbox was set up with.
- The protocol: all message content stays end-to-end encrypted. HTTPS protects the relay
  leg (credentials, metadata on the wire); it is not where content is protected.
- No new dependency handles keys, identity or transport (section 3).

## 2. What was checked in the tree

- `reqwest` 0.13.5 with its `rustls` feature is already the transport's client. That
  feature brings:
  - `rustls` 0.23.46, with the `aws-lc-rs` crypto provider;
  - `hyper-rustls` 0.27.10;
  - `rustls-platform-verifier` 0.7.1, which verifies a server's certificate against the
    operating system's trust store (Security.framework on macOS, the system's CA bundle on
    Linux), with hostname verification.
- `ClientBuilder::tls_certs_only(certs)` makes the client trust only the given roots,
  hostname verification still on. There is no switch here to turn verification off, and
  this design uses none.
- Every relay connection goes through `HttpTransport::new` (`src/transport.rs`):
  registration and login, the agent, `status`'s check, and `setup`'s relay and name checks.
  So the origin rules live in one place.
- `openssl` (3.0 on the Linux VM and runner, LibreSSL on macOS) can make a synthetic CA and
  server certificate for tests. Python's `ssl` module can put TLS in front of the existing
  test relay, as `scripts/relay-forward.py` already forwards it.

## 3. Proposal

### 3a. One canonical origin

A relay address is parsed once, from its raw text, into one **origin**: a scheme, a host
and an effective port. Every request is built from that tuple alone, never from the text
the person typed. The URL library then parses the string we build, and the result must
give back the same scheme, host and port (checked at start; a mismatch is a refusal).

| Form | Accepted when |
|---|---|
| `http://127.0.0.1:<port>`, `http://[::1]:<port>` | exactly these two hosts, as today: plain HTTP is for this machine only, written as a literal |
| `https://<name>[:<port>]` | `<name>` is a DNS name, read below |
| `https://<IPv4>[:<port>]`, `https://[<IPv6>][:<port>]` | a literal address, which the certificate must name exactly (an iPAddress subject alternative name) |

**Read strictly from the raw text:**
- **Scheme:** exactly `http://` or `https://`, lowercase.
- **Host, as a DNS name:**
  - ASCII letters, digits and `-` only, in labels of 1 to 63 separated by single dots, 253
    in all;
  - no label starts or ends with `-`;
  - the last label is not all digits (so `127.1`, `2130706433` and `0x7f.1` are not names);
  - stored lowercase.
  - Labels starting `xn--` (IDNA A-labels) are refused, and Unicode text is refused, not
    converted. ASCII look-alikes (`rn` for `m`) remain possible: the person types the
    address they were given.
- **Host, as an IPv4 address:** four decimal octets of 0 to 255, no leading zeros, as
  `std::net::Ipv4Addr` prints them.
- **Host, as an IPv6 address:** in brackets, parsed by `std::net::Ipv6Addr`, no zone or
  scope ID (`%`), and stored in its canonical compressed form.
- **Port:** optional for HTTPS (443) and required for the loopback forms; decimal, 1 to
  65535, no sign or leading zeros. The effective port is part of the origin, so
  `https://relay.example` and `https://relay.example:443` are the same origin, and `:8443`
  is another.
- **Refused, each with its reason:**
  - user information (`@`);
  - any path (even `/`), query or fragment;
  - `%`, `\`, spaces, control characters, a trailing dot, empty labels;
  - any other scheme;
  - plain HTTP to anything but the two loopback forms above.
- The same parser serves `init --relay`, `setup`'s question and `HttpTransport`.

### 3b. Trust

- **The system mode (the default for HTTPS):** the operating system's trust store, through
  `rustls-platform-verifier`. The certificate must chain to a trusted root, name the host
  exactly (a DNS subject alternative name for a name, an iPAddress one for a literal,
  never the common name), and be valid now.
- **The pinned mode, for a relay with a private CA:**
  - `init --relay-ca <file>` reads exactly one PEM certificate and prints its SHA-256
    fingerprint. It imports the certificate only after the owner confirms that the
    fingerprint matches one the relay's operator gave them over a channel they trust (at a
    terminal, `Same fingerprint? [y/N]`; without one, `--relay-ca-sha256 <hex>` must match).
  - The certificate is copied into the inbox as `relay-ca.pem` (0600), and only that CA is
    trusted (`tls_certs_only`), with hostname verification.
  - A CA is never fetched from, or accepted from, the relay.
  - A CA option with plain HTTP is refused.
- **There is never a way to skip verification:** no "insecure" flag, no trust on first use,
  and no prompt to accept an unknown certificate.
- **TLS:** an explicit minimum of TLS 1.2, TLS 1.3 preferred (rustls's order), rustls's
  modern cipher suites only, and no fallback below 1.2 (RFC 9325).

### 3c. The binding: credentials go to the inbox's origin only

The account was made on one origin, with one trust mode. That pair is recorded where only
the owner's passphrase can change it, and checked before any credential is used.

- **The record:** it lives in the store's encrypted values, encrypted and authenticated
  with the store passphrase as the outgoing queue is. It holds the canonical origin and the
  trust mode, which is `system` or `pinned` with the SHA-256 of the CA. `init` registers
  through the origin and trust it parsed from its own arguments, never from `config.json`.
  It writes the record from that same value when it creates the store, in the same run:
  the store needs the user ID that registration returns, so it comes second.
- **The check:** every command that uses the account (logs in, or sends with the token)
  opens the store first, as they all do today before the first relay call. It builds one
  `Relay` value from the record: the origin, and the trust built from the mode. Probes, registration, login and authenticated
  calls all use that value, never `config.json`'s text directly. If `config.json` (or a
  CLI value) names another origin or trust mode, the command refuses before any request:
  `config.json names <origin>, but this inbox's account is on <origin>; nothing was sent`.
  A changed scheme, or a changed effective port, is another origin.
- **The pinned CA at load:** `relay-ca.pem` must be present, readable, exactly one
  certificate, and hash to the recorded SHA-256. Otherwise the command refuses. A pinned
  inbox never switches to system trust.
- **Replacing a CA** (the relay's operator rotated it): `agent-inbox --dir . relay-ca
  replace <file>` asks for the passphrase and shows the new fingerprint for the same
  confirmation as at import. Only then does it rewrite the record and the file. It changes
  only the trust anchor, never the origin.
- **Moving to another relay is a new inbox:** no command re-sends the account password to
  a new origin.
- **Existing inboxes (migration):** an inbox without a record, whose `config.json` names one
  of the two loopback forms, gets its record written from that, in the system mode, the
  first time its store is opened. Nothing is sent anywhere to do it. An inbox without a
  record that names anything else is refused; no released version could make one.
- **Probes that use no account:**
  - `setup`'s relay and name checks run before an inbox exists, and use the same parsed
    origin and trust as the `init` that follows in the same `setup`.
  - `status` asks no secret, so it cannot read the record. It probes anonymously with
    `config.json`'s origin and trust (a pinned CA file must hash to the fingerprint
    `config.json` names) and says that the account's binding is checked by the commands
    that use it.

  Neither sends a credential.
- **The guarantee covers** the program's commands and configuration mistakes. Someone who
  already controls the owner's account can rewrite local state; that is outside it.

### 3d. What does not change in the boundary

- No redirect is followed: a 3xx is an error answer, and nothing is retried at its
  `Location`.
- No proxy, whatever the environment says (`no_proxy()`).
- The same path check, response bound, deadline and strict JSON.
- No downgrade: an HTTPS origin is never tried over HTTP.
- Name resolution uses the system's resolver. Its answer is not trusted: the certificate
  check is what binds the connection to the name.

### 3e. What the person sees

- **`setup`**'s relay question accepts an `https://` address. Its relay check runs with all
  of the above. Failures are said separately:
  - the address refused, and why;
  - no answer;
  - the certificate refused: `the relay's certificate was not accepted for <host>: <reason>`,
    where the reason is not trusted, expired or not yet valid, or made for another name;
  - an answer that is not a relay's.
- The default suggestion stays `http://127.0.0.1:8008`.
- **`status`** prints the canonical origin and the trust mode, and runs the same check.
- `init --relay https://...`, `--relay-ca <file>` and `--relay-ca-sha256 <hex>` for
  scripts; `relay-ca replace` as in 3c.

## 4. What changes in the threat model

- **A network observer** on the path to a remote relay sees:
  - the relay's name (TLS SNI) and IP address;
  - when the agent talks to it, and how much.

  It does not see the password, the token or any request or response body (TLS), and
  message content is end-to-end encrypted anyway. Today it sees the SSH hop instead.
- **A certificate authority, or a DNS-and-certificate attacker,** that can obtain a
  certificate for the relay's name could intercept the relay leg: the password at login,
  the access token, and the traffic's metadata. Message content stays end-to-end
  encrypted, and pairing's code check (Decision 002) still detects a substituted peer. The
  pinned mode narrows this for a private relay.
- **The relay's operator** sees what it sees today. It may now be someone else's machine:
  that is the public-relay card's subject.
- **Credentials** go to the recorded origin only (3c). A configuration mistake cannot send
  them elsewhere, and neither can a redirect or a proxy setting.
- New claims-table rows, each with its test:
  - origin parsing and canonical round trip;
  - the binding check before credential use;
  - system and pinned verification with no bypass, and pinned material failing closed;
  - redirect, proxy and downgrade refusal over TLS.

## 5. Failure cases, each with a test

**Pure tests (the parser and the binding):**
- **Accepted and normalised:** the loopback forms; names in any case; with and without
  `:443`; IPv4; IPv6 compressed and expanded spellings (stored compressed). Each round trip
  through the URL library gives back the same tuple.
- **Refused:**
  - `http://localhost:8008` and `http://10.0.0.5:8008`;
  - numeric spellings `https://127.1`, `https://2130706433`, `https://0x7f.0.0.1`,
    `https://0177.0.0.1`;
  - `https://relay.example/`, `https://user@relay.example`, `https://relay.example:0`,
    `https://relay.example:080`;
  - `https://relay..example`, `https://relay.example.`, `https://-relay.example`;
  - `https://relay.example%2Fpath`, `https://relay.example\@evil.example`;
  - `https://[fe80::1%25eth0]`, `https://xn--rlay-sva.example`, `https://rеlay.example`
    (a Cyrillic letter);
  - `ftp://relay.example`, `HTTPS://relay.example`;
  - an `https` origin with a CA option on HTTP, and the reverse.
- **The binding:**
  - a record and a `config.json` that differ in scheme, host, effective port or trust
    mode: refused, and no request made (a counting fake transport);
  - a legacy loopback inbox gets its record with no request;
  - a legacy non-loopback inbox is refused;
  - a pinned record with `relay-ca.pem` missing, unreadable, not PEM, two certificates, or
    another certificate: refused, never system trust.

**Against a local TLS relay:** a synthetic CA from `openssl` at test time, Python's `ssl` in
front of the test relay at `https://127.0.0.1:<port>`, and the CA pinned. The front records
whether any HTTP bytes reached it after the handshake.
- The round trip works: registration, login, a message.
- In system mode the synthetic CA is not trusted: refused, and no HTTP bytes reach the
  front.
- In pinned mode, each refused with its reason and no HTTP bytes:
  - a leaf for another name (and one for another IP);
  - an expired leaf;
  - a leaf from a second synthetic CA;
  - a leaf whose only match is the common name.

  Where the runner's system store trusts some leaf the fixture can present, pinned mode
  still refuses it; otherwise this case is stated as not covered.
- A 3xx to another origin: not followed, and the other origin gets no connection.
- `HTTPS_PROXY` set to a listener: no connection reaches it.
- An over-long response, and one that stalls: bounded as today.
- `setup` and `status` against the same: the success lines and each failure's wording.

## 6. Order of work

1. This note, reviewed and agreed.
2. PR 1: the origin parser, the binding record and its check, the TLS client
   (`src/transport.rs`), `--relay-ca` and `relay-ca replace`, the tests above, and
   `docs/cli.md` and the threat model's rows.
3. PR 2: `setup` and `status` wording, `docs/two-machines.md` (a remote relay without a
   tunnel), and the guide's step 2 with build-web.

## 7. Review-security's view (2026-12-09), and what changed

- TLS: an explicit 1.2 minimum, 1.3 preferred, no fallback below 1.2. Literal HTTPS IPs
  are accepted, with exact iPAddress matching and no fallback to the common name. Plain
  HTTP stays to the exact loopback forms. Now 3a and 3b.
- **The binding:** the origin and the trust mode, recorded encrypted at `init` and checked
  before any credential is used, whatever `config.json` or a CLI value says. A migration
  for loopback inboxes sends nothing. Now 3c.
- **Trust material:** the owner authenticates a private CA by its fingerprint before
  import, never from the relay. Missing or replaced pinned material fails closed. A CA
  option on HTTP is refused, and replacement is a deliberate command. Now 3b and 3c.
- **One canonical origin tuple** that requests are built from, with a round trip through
  the URL library, and the parsing cases listed. IDNA A-labels are excluded; ASCII
  look-alikes remain possible. Now 3a and 5.
