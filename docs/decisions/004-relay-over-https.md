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

### 3a. What a relay address may be

A relay address is an **origin**: a scheme, a host and a port, and nothing else.

| Form | Accepted when |
|---|---|
| `http://127.0.0.1:<port>`, `http://[::1]:<port>` | always, as today (this machine only) |
| `https://<name>[:<port>]` | `<name>` is a DNS name: ASCII letters, digits, `-` and `.`; labels of 1 to 63; at most 253 in all; not starting or ending with `-` or `.` |
| `https://<IPv4>[:<port>]`, `https://[<IPv6>][:<port>]` | a literal address, which the certificate must name (an IP subject alternative name) |

- The port is optional for `https` (443), and 1 to 65535 when given. The host is stored
  lowercase. The address stored and printed is the normalised origin, for example
  `https://relay.example:443`.
- **Refused, with the reason:**
  - plain `http` to anything but a literal loopback address;
  - any other scheme;
  - user information (`user@`);
  - a path (even `/`), a query or a fragment;
  - a host that is not ASCII (no IDNA conversion: a look-alike name is refused rather than
    converted);
  - an empty host;
  - a trailing dot;
  - a port that is not a number in range;
  - spaces, control characters, or anything else.
- The same parser is used by `HttpTransport::new`, `init --relay` and `setup`'s question.

### 3b. How the relay is trusted

- **By default, the operating system's trust store**, through `rustls-platform-verifier`:
  the certificate must chain to a root the system trusts and name the host (DNS name, or
  the IP address for a literal), and must be valid now.
- **Optionally, a pinned CA, for a relay with a private CA.** `init --relay-ca <file>`
  copies one PEM certificate into the inbox as `relay-ca.pem` (0600), and the inbox trusts
  that CA only (`tls_certs_only`), hostname verification still on. The tests use this route
  with a synthetic CA, so the release binary carries no test-only trust. `setup` does not
  ask for one: a person's relay is expected to have a public certificate (the public pilot
  relay will). The design keeps the file, not a path to it, so moving the original changes
  nothing.
- **There is never a way to skip verification:** no "insecure" flag, no "trust on first
  use", and no prompt to accept an unknown certificate. A certificate that fails is a
  refusal, with the reason.
- TLS versions: rustls's defaults, TLS 1.3 and 1.2, with rustls's cipher suites only.
  **Question for review-security:** require TLS 1.3?

### 3c. What does not change in the boundary

- No redirect is followed (`Policy::none()`): a 3xx is an error answer and is never
  retried elsewhere. So the password and the token reach only the configured origin.
- No proxy, whatever the environment says (`no_proxy()`: `HTTPS_PROXY` and `ALL_PROXY` are
  ignored).
- The same path check, response bound, deadline and strict JSON.
- Name resolution uses the system's resolver. Its answer is not trusted: the certificate
  check is what binds the connection to the name. A resolver that lies can only make the
  relay unreachable, not impersonate it, unless the attacker also holds a certificate for
  that name from a trusted CA (section 4).

### 3d. What the person sees

- **`setup`**'s relay question accepts an `https://` address. Its relay check
  (`GET /_matrix/client/versions`) runs over HTTPS with all of the above. A failure is said
  plainly, separately for:
  - the address refused, and why;
  - no answer;
  - the certificate refused: `the relay's certificate was not accepted for <host>: <reason>`,
    where the reason is one of: not trusted, expired or not yet valid, made for another
    name;
  - an answer that is not a relay's.
- The default suggestion stays `http://127.0.0.1:8008`.
- **`status`** prints the relay's normalised origin, and the same check.
- `init --relay https://...` and `--relay-ca <file>` for scripts.
- Nothing is printed of the certificate but the reason it was refused.

## 4. What changes in the threat model

- **A network observer** on the path to a remote relay sees:
  - the relay's name (TLS SNI) and IP address;
  - when the agent talks to it, and how much.

  It does not see the password, the token or any request or response body (TLS), and
  message content is end-to-end encrypted anyway. Today the tunnel shows the observer the
  SSH server instead: the metadata exposure moves from the SSH hop to the TLS hop.
- **A certificate authority, or a DNS-and-certificate attacker,** that can obtain a
  certificate for the relay's name could intercept the relay leg: the password at
  registration and login, the access token, and the encrypted traffic's metadata. Message
  content stays end-to-end encrypted, and pairing's out-of-band code check (Decision 002)
  still detects a substituted peer. The pinned-CA option narrows this for a relay with a
  private CA.
- **The relay's operator** sees what it sees today (accounts, rooms, timing, sizes and
  ciphertext). The difference is that it may now be someone else's machine. That is the
  public-relay card's subject, not this design's.
- **Credentials** go to one origin: the normalised origin stored at `init`/`setup`. A relay
  address change is a new inbox, not an edit: credentials are never re-sent to a new origin
  by any command.
- New rows for the threat model's claims table: origin validation, certificate
  verification with no bypass, the pinned-CA route, and proxy and redirect refusal over
  TLS. Each gets its test.

## 5. Failure cases, each with a test

- **Refused when the transport is made (pure tests):**
  - every refused address form in 3a, and accepted forms normalised (case, default port);
  - `http://localhost:8008` (a name, not a literal);
  - `http://10.0.0.5:8008` (plain HTTP off this machine);
  - `https://relay.example/`;
  - `https://user@relay.example`;
  - `https://relay.example:0`;
  - `https://relay..example`;
  - `https://rеlay.example` (a Cyrillic letter).
- **Against a local TLS relay** (a synthetic CA from `openssl`, Python's `ssl` in front of
  the test relay at `https://127.0.0.1:<port>`, the CA pinned through `--relay-ca`):
  - the round trip works: registration, login, a message;
  - without the pin, the system store does not trust the synthetic CA: refused;
  - a certificate for another name, an expired one, and one from another synthetic CA: each
    refused with its reason, and no request body sent;
  - a 3xx to another origin: not followed, and the second origin gets no connection;
  - `HTTPS_PROXY` set to a listener: no connection reaches it;
  - an over-long response, and one that stalls: bounded as today.
- `setup` and `status` against the same: the success lines and each failure's wording.

## 6. Order of work

1. This note, reviewed and agreed.
2. PR 1: the origin parser and the TLS client (`src/transport.rs`), `--relay-ca`, the
   tests above, and `docs/cli.md` and the threat model's rows.
3. PR 2: `setup` and `status` wording, `docs/two-machines.md` (a remote relay without a
   tunnel), and the guide's step 2 with build-web.
