# Decision 009: an account by invitation, or one that already exists

Status: **proposed**. Design before code, for review by review-security (where account
credentials and tokens go, and what an inbox may do to an account it did not make) and the
Product Lead. Issues #198 and #199; follows Decisions 004 and 008. Synthetic data only.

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
  require email or a captcha. A person may already have an account there, made by its
  operator, and today cannot make an inbox from it.

In both cases the refusal is `relay returned HTTP 403` or `401`, error code `other`: it
does not say what is wrong or what to do.

**The goal:**
1. An invited person makes their inbox with the operator's invitation token.
2. A person whose account already exists makes an inbox from it, by logging in.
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

**When the token is asked for.** The program asks for a token only when the relay asks for
one:
1. `register` is called as today, with the dummy step.
2. If the answer is 401 and its `flows` include a flow with `m.login.registration_token`,
   the relay wants a token. No other flow is attempted.
3. If the answer is 403, the relay does not register anyone now: refused with
   `registration-closed` (2c), nothing made.

**Where the token comes from.**
- At the terminal (`setup`, and `init` without `--non-interactive`), hidden:
  `Invitation from the relay's operator (not shown): `. An empty answer stops, with
  nothing made.
- For scripts, the environment: `AGENT_INBOX_REGISTRATION_TOKEN`, read as the other two
  secrets are, and removed from the program's environment once read. With
  `--non-interactive` and no such variable, refused before anything is sent.
- Never an argument, never echoed, never in an error, a log or a usage report.

**Not spending it by mistake.** Tokens are single-use and expire (7 days by default on #198's
relay). So:
- The name is checked with `register/available` before the token is submitted. A name
  that is taken is refused then, with the token unused.
- Every other answer is checked first too: the relay must answer as a relay, over the
  binding's origin and trust.
- The token is submitted once, in the same `register` call, completing the
  `m.login.registration_token` stage with the relay's `session`. If the flow needs a
  further stage (`m.login.dummy` after the token, as Synapse does), that stage follows in
  the same session.

**A refused token.** If the relay refuses the token (unknown, used, expired or revoked: the
server does not say which, and the program does not guess), the person is told so:
`the relay did not accept this invitation (it may be used, expired or revoked): ask its
operator for a new one`, error code `invitation-refused`. Nothing is made, and the folder is
left as a failed `init` leaves it today.

**`setup`.** The relay question, the name question and the secret questions stay as they
are. The invitation is asked for, hidden, only after the name is checked free and only when
the relay asked for a token: a person on an open test relay is never asked.

### 2b. An inbox from an existing account (login only)

**How it is asked for.**
- `init --existing-account`: the account given by `--user` already exists; its password
  comes from `AGENT_INBOX_ACCOUNT_PASSWORD` or the terminal, as today. No registration is
  attempted.
- `setup`: when `register/available` says the name is taken, setup asks
  `That name is taken on this relay. Is it your account, with its password? [y/N]`;
  only `y` continues, as a login. Anything else asks for another name.

**What the program then does, in order, before anything is uploaded:**
1. Logs in with `m.login.password`, with a **new device ID** made for this inbox
   (`AGENTINBOX-` and 8 random letters), never the fixed `AGENTINBOX` and never one the
   account already has. If the login answers with another device, it is refused and
   logged out.
2. Asks the relay for the account's own cross-signing keys (`keys/query` for itself). If
   the account **already has a cross-signing identity** (another Matrix app made one), it
   is refused: `this account already has a cross-signing identity from another app; an
   inbox needs an account of its own (ask the relay's operator for one)`, error code
   `account-in-use`. The device just made is logged out, and nothing is uploaded. An inbox
   never replaces another client's identity.
3. Only then does it continue as `init` does today: device keys, its own cross-signing
   identity (uploaded with the password's user-interactive auth), the relay record and
   the files.

**What the person is told.** An existing account is the operator's: the operator can see
it, reset its password, or remove it. The account's other sessions, if any, can see the
inbox's device in their device list. This is said once, before the login, at the terminal.

### 2c. Refusals that say what happened

New error codes (Decision 005's fixed list, before `other`; agreed with build-web, whose
collector reads `docs/spec/v0.1/usage-codes.json`):

| Code | When | The message says |
| --- | --- | --- |
| `registration-closed` | `register` answers 403 | this relay does not let the program create an account now: ask its operator for an invitation, or use an account you already have (`--existing-account`) |
| `invitation-refused` | the relay refuses the token | as in 2a: ask the operator for a new invitation |
| `account-in-use` | the existing account already has a cross-signing identity | as in 2b: ask the operator for an account of its own |
| `relay-access-refused` | the relay's versions probe answers 403 (a relay that lets only listed addresses in, as #198's does while it opens) | the relay refused this computer's address: it may not be open to it yet; ask its operator |

A 401 on `register` that asks for something the program cannot do (email, a captcha,
terms) is refused as `registration-closed` as well, with the stages it asked for named
(their type names only).

## 3. Trust: what changes and what does not

- **The token is a secret.** Single-use and short-lived, but whoever has it can make one
  account. It is handled like the account password: hidden at the terminal or from the
  environment, sent only in `register` over the binding's origin and trust (Decision 004),
  never stored.
- **The password, as today.** At registration and at each login it goes to the relay,
  which authenticates the account. With an existing account it is a password the person
  already has on that server: the program does not store it, and asks it each time as it
  does now.
- **No change to an account the inbox did not make,** except adding its own device and
  (only on an account with no identity) its own cross-signing identity. Refusing an
  account with an existing identity is what keeps another app's verification intact.
- **The relay boundary and binding are unchanged.** A login uses the same origin and trust
  as registration; the relay record is written by `init` in either case.
- **Questions for review-security:**
  1. Is refusing every account with an existing cross-signing identity right, or should
     the person be able to proceed with an explicit warning? (Proposed: refuse; an inbox
     needs an account of its own.)
  2. The new device ID: 8 random letters after `AGENTINBOX-`, checked against the
     account's devices after login. Enough?
  3. Should `--existing-account` be allowed with `--non-interactive` at all, or terminal
     only, given what it does to an account? (Proposed: allowed, as `init` is today; the
     refusals above do not depend on a terminal.)

## 4. Tests

- **Token registration**, against the pinned test relay with a registration token (its own
  `registration_token` setting) in a test configuration:
  - the name is checked before the token is sent; a taken name leaves the token unused
    (the token then works for another name);
  - a good token makes the account and the inbox; the same token again is refused as
    `invitation-refused`;
  - a 403 is `registration-closed`;
  - the token never appears in standard output, standard error, `--json` output, the
    store or the folder's files;
  - `--non-interactive` without the variable is refused before anything is sent.
- **Existing account:**
  - an account made by registration, then a second inbox made from it with
    `--existing-account` from a new folder, is refused as `account-in-use` (the first inbox
    made an identity), with its device logged out and nothing uploaded;
  - an account made by registration that never got an identity (a test helper that
    registers only) gives a working inbox that pairs and answers;
  - the device ID is new, and not `AGENTINBOX`.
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
