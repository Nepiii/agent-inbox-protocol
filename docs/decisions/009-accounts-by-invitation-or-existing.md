# Decision 009: an account by invitation, or one that already exists

Status: **accepted** (2026-12-10). review-security's design GO and the Product Lead's
agreement for PR 1 (registration by invitation, and the refusals; implemented in #206). PR 2
(an existing account) follows its device-inventory correction (2b), for review-security's
confirmation before code. Issues #198 and #199; follows Decisions 004 and 008. Synthetic
data only.

## 1. The problem

`setup` and `init` make an inbox's account in one way only: Matrix registration with the
open `m.login.dummy` step (with the server's `session`, if it gives one). Two relays the
project now cares about do not allow that:

- **Your own relay (Decision 008, #198):** registration is by invitation only. The operator
  runs `invite`, which issues a single-use, expiring registration token. While an invitation
  is open, `register` asks for `m.login.registration_token`; while none is, `register`
  answers 403. Today an invited person cannot use the token: `init` sends only the dummy
  step and stops at the server's 401.
- **A standard Matrix server (#199, evaluation 009):** Synapse's default is registration off
  (`init` gets HTTP 403); with registration by token it gets 401; public servers usually
  require email or a captcha. An operator may make an account for the inbox, but today
  the program cannot make an inbox from an account that already exists.

In both cases the refusal is `relay returned HTTP 403` or `401`, error code `other`: it
does not say what is wrong or what to do.

**The goal:**
1. An invited person makes their inbox with the operator's invitation token.
2. A person whose relay's operator made a dedicated, unused account for the inbox makes the
   inbox from it, by logging in.
3. When a server does not let the program register, the person is told so, with the way
   forward, and an error code of its own.

**What must not change:**
- No open registration is ever needed or suggested. Opening public sign-up is not a
  workaround, on any relay.
- Secrets are never arguments, never echoed, never logged, never written to a file; they
  come from the owner's terminal (hidden) or the program's environment, as the store
  passphrase and the account password do today.
- An inbox never replaces anything another client relies on: no cross-signing identity
  it did not make, no device it did not make.
- The relay boundary and its binding (Decision 004) are unchanged: one origin, the same
  trust, the record made at `init`.

## 2. Proposal

### 2a. Registration by invitation token

**One supported flow, chosen before the token is asked for.**
1. `register` is called as today, with the dummy step.
2. If the answer is a well-formed 401 (a `session` of bounded length and plain characters,
   and `flows` that parse), the program looks for a flow it can complete entirely: its
   stages are `m.login.registration_token`, optionally followed by `m.login.dummy`, and
   nothing else. A flow that also needs email, a captcha, terms or any other stage is not
   supported. If no flow is fully supported, the token is never asked for, and the refusal
   is `registration-closed` (2c), naming the stage types it saw (fixed type names only).
3. If the answer is 403, the relay registers no one now: `registration-closed`, nothing made.

**Fixed for the whole registration:** the origin and trust (the binding's, Decision 004),
the user name, and the `session` from that 401. A later answer with another session, a
malformed one, or a completed stage the program did not submit stops the registration,
with the token not sent again.

**Where the token comes from.**
- At the terminal (`setup`, and `init` without `--non-interactive`), hidden:
  `Invitation from the relay's operator (not shown): `. An empty answer stops, with
  nothing made.
- For scripts, the environment: `AGENT_INBOX_REGISTRATION_TOKEN`, read as the other two
  secrets are, and removed from the program's environment once read. With
  `--non-interactive` and no such variable, the program stops after the relay's first
  answer, and **no request carrying a token is sent**. (Discovery and the first challenge
  have been sent by then.)
- Never an argument, never echoed, never in an error, a log, `--json` output or a usage
  report.

**The token is submitted once.**
- In one `register` request, completing `m.login.registration_token` in the session; a
  following `m.login.dummy`, if the chosen flow has one, in the same session.
- Progress is bounded: at most the chosen flow's stages, each answer within the relay
  deadline.
- No automatic retry. After a timeout, a dropped connection or any answer that does not
  say clearly whether the account was made, the program stops and says so: the
  invitation **may have been used**, and the operator can tell (their `invites` listing
  shows its uses). It never claims the token is still unused when it cannot know.

**The name first, as advice.** `register/available` is asked before the token is
submitted, so a name that is already taken is refused without spending the token. That
answer is not a reservation: another registration can take the name in between, and then
the relay refuses the token's request for that name.

**What the person is told, from what the relay answered:**
- the relay refused the token explicitly: `invitation-refused`, "the relay did not accept
  this invitation (it may be used, expired or revoked): ask its operator for a new one".
  Only an answer tied to the token stage counts (the stage left incomplete, with the
  error given for it); a generic `M_UNAUTHORIZED` is not enough;
- a rate limit, a transport failure, a generic challenge or an unknown answer: their own
  messages, as today's refusals, never `invitation-refused`.

Messages are fixed text with bounded, sanitized parts (stage type names, HTTP status, a
Matrix error code). Raw relay text, session IDs and secrets are never shown.

The response bound, the strict JSON reading, the receive checks and the local output
rules stay as they are for every call of this flow. No open registration is needed or
suggested.

**`setup`.** The relay, name and secret questions stay. The invitation is asked for,
hidden, only once the name is checked and the relay offered a fully supported token flow;
a person on an open test relay is never asked.

### 2b. An inbox from an existing account (login only)

**Only a dedicated, unused account.** This is for an account the relay's operator made for
the inbox, not a person's own Matrix account that another app uses. Making the inbox adds
a device to the account and publishes the account's cross-signing identity. The help text
and `docs/cli.md` say so, and the program says it once before logging in.

**How it is asked for.**
- `init --existing-account`, with `--user` naming the account; its password from
  `AGENT_INBOX_ACCOUNT_PASSWORD` or the terminal, as today. No registration is attempted.
  Allowed with `--non-interactive`, with every check below.
- `setup`: when `register/available` says the name is taken, setup asks
  `That name is taken on this relay. Is it an account made for this inbox, with its
  password? [y/N]`; only `y` continues, as a login. Nothing is chosen automatically from a
  taken name.

**What the program does, in order, before anything is uploaded:**
1. **A new device ID**, made from the operating system's random source: at least 128 bits,
   as `AGENTINBOX-` and 26 base32 characters. It logs in with `m.login.password` and this
   device ID, and the answer must name exactly the expected user and device. Otherwise
   the access token is not used for anything, and no logout is attempted, because a logout
   could remove another device. The refusal says the relay answered for another account
   or device.
2. **The account must be unused.** Two answers, both required:
   - **its devices:** the authenticated `GET /_matrix/client/v3/devices` must list exactly
     one device, the one just made. This catches devices that never uploaded keys, which
     `keys/query` cannot show;
   - **its keys:** `keys/query` for its own user ID must give a complete answer, with no
     `failures`, the user present and every key well formed, and no cross-signing keys
     (master, self-signing or user-signing).

   A missing or malformed answer from either, any other device, or any identity material
   is refused as `account-in-use`.
3. **Cleanup only of what it made.** On that refusal, the program logs out only the device it
   just verified as its own (step 1), with that device's token. If the logout fails, it
   says so, and names the device so the operator can remove it.
4. **Then `init` as today:** device keys, its own cross-signing identity, the relay record and
   the files.
5. **A second check just before publishing the identity.** Right before
   `keys/device_signing/upload`, and again before its user-interactive auth retry, both
   the device list and `keys/query` are asked again. If another device or identity material
   has appeared, the upload is not made.
   The refusal then says that the device and its keys may already be on the account.

**As built (PR 2).** Three points are more exact in the program than in the text above:
- "The expected user" is the account's complete Matrix ID, given by its owner: `--user
  @name:server` with `--existing-account`, and asked for by `setup` after the `y`. The
  login must be answered for exactly that ID. The server's name is not taken from the
  relay's address, and never from the relay's answer.
- At the first check no device keys at all may be on the account, not even under the new
  device's ID. At the later checks what is filed under that ID must be exactly the keys
  this device holds, signed by it.
- The device this run logged in is logged out whenever making the inbox stops after the
  login was checked, not only on the `account-in-use` refusal, and the refusal says
  whether the identity is not, may be, or is on the account. `config.json` is published
  last, from a staged copy and in one step that never replaces a file: until then the
  folder is not an inbox, and after it nothing is undone.

**What it cannot promise.** These checks cannot stop another client from setting up the same
account at the same moment: the account must be used by the inbox alone (the exclusive-use
assumption above). The program does not claim an atomic "never overwrite" on servers that
do not refuse a second identity themselves. If the project needs that guarantee
unconditionally, this path waits for servers that give it.

### 2c. Refusals that say what happened

New error codes (Decision 005's fixed list, before `other`; names agreed with build-web,
whose collector reads `docs/spec/v0.1/usage-codes.json`):

| Code | When | The message says |
| --- | --- | --- |
| `registration-closed` | `register` answers 403, or offers no flow the program can complete | this relay does not let the program create an account now (with the stage types it asked for, if any): ask its operator for an invitation, or use an account made for the inbox (`--existing-account`) |
| `invitation-refused` | the relay refuses the token explicitly | as in 2a: ask the operator for a new invitation |
| `account-in-use` | the existing account has identity material or other devices, or the answer about it is unclear | as in 2b: an inbox needs an account of its own; ask the relay's operator for one |
| `relay-access-refused` | the versions probe answers 403 | the relay refused this address (it may not be open to it yet): ask its operator. A 403 proves only that access was refused, not why. |

## 3. Trust: what changes and what does not

- **The token is a secret.** Single-use and short-lived, but whoever has it can make one
  account. It is handled like the account password: hidden at the terminal or from the
  environment, sent once and only in `register` over the binding's origin and trust
  (Decision 004), never stored, never shown.
- **The password, as today.** At registration and at each login it goes to the relay,
  which authenticates the account. With an existing account it is that account's password:
  the program does not store it.
- **An inbox changes only an unused account,** adding its own device and its own identity.
  An account with any identity material or other devices is refused, with no override.
- **The relay boundary and binding are unchanged.** A login uses the same origin and trust
  as registration; the relay record is written by `init` in either case.
- **Answered by review-security (2026-12-10):**
  1. An existing identity is refused, with no warning override; the account must be
     dedicated and unused.
  2. The device ID is OS-random, at least 128 bits, and the login must name exactly the
     expected user and device. Only that verified device is ever cleaned up.
  3. `--existing-account` with `--non-interactive` is allowed, with the same checks, no
     automatic choice from a taken name, and the help text's disclosure.

## 4. Tests

- **Token registration**, against the pinned test relay with a registration token (its own
  `registration_token` setting) in a test configuration:
  - a good token makes the account and the inbox; the same token again is refused as
    `invitation-refused`;
  - a taken name is refused before the token is sent, and the same token then works for a
    free name;
  - a 403 gives `registration-closed`; a flow that pairs the token with an unsupported
    stage gives `registration-closed`, and the token is never asked for;
  - **a stand-in relay** (a test server) answers with a changed session, a malformed
    session, a completed stage that was not submitted, and a dropped connection after the
    token's request. Each stops with the token not sent again, and the last says the
    invitation may have been used;
  - `--non-interactive` without the variable sends no request carrying a token;
  - with synthetic values, the token and the session ID never appear in standard output,
    standard error, `--json` output, the store or the folder's files, including on every
    refusal.
- **Existing account:**
  - a dedicated account made by a test helper (registered, with no identity) gives a
    working inbox that pairs and answers;
  - an account with cross-signing keys, one with another device, and one with another
    device that never uploaded keys are refused as `account-in-use`; only the device just
    made is logged out, and nothing is uploaded;
  - **identity appearing after the first check** (a stand-in relay that adds it between
    the checks) stops before `keys/device_signing/upload`, with the refusal saying what
    may already be on the account;
  - a login answer naming another user or device: refused, its token unused, no logout;
  - the device ID is 26 base32 characters after `AGENTINBOX-`, and differs between runs.
- **The new endpoint:** `GET /_matrix/client/v3/devices` joins the calls the program needs
  from a homeserver (evaluation 009's table, and the relay notes).
- **Codes:** each new code from its real refusal, and in `usage-codes.json` and
  `docs/cli.md`'s table (the docs check).
- **Synapse:** the same flows once in a run like evaluation 009 (sandboxed, synthetic), as
  an evaluation, not in CI.

## 5. Order of work

1. This note, reviewed (review-security's GO) and agreed by the Product Lead.
2. PR 1: registration by invitation token, `registration-closed`, `invitation-refused`,
   `relay-access-refused`, with tests and `docs/cli.md`. This unblocks #198's invited
   pilot.
3. PR 2: `--existing-account` and `setup`'s question, `account-in-use`, with tests.
4. The guide and `docs/two-machines.md` (build-web and me), and an evaluation against
   #198's relay and Synapse.
