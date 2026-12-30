# Evaluation 010: Decision 009's two ways to an account, on Synapse

Status: done, 2026-12-10, two runs. Result, for what was run: **on one sandboxed Synapse
1.166.0, over loopback HTTP, both ways of [Decision 009](../decisions/009-accounts-by-invitation-or-existing.md)
gave working inboxes.** An inbox made from an account that the server's operator created
paired with another such inbox and answered its question. So did two inboxes whose
accounts were registered with an invitation. `setup` at a terminal made an inbox both ways.

Four things did not go as a person would hope:

- An account that the operator makes with Synapse's own `register_new_matrix_user` is
  refused, because that tool leaves a device on the account.
- A used or wrong invitation is refused with "the relay's answer did not say whether the
  account was made", not with `invitation-refused`.
- At Synapse's default login limits, a person got an inbox and three more commands, and
  the next command was refused with HTTP 429 for about five minutes: the program logs in
  once for each command.
- A second `init` in the folder that a failed `init` left registered the account and then
  stopped without making an inbox. That was in v0.1.0 and is not about Synapse: issue #214,
  fixed for v0.1.1 by #221.

That is one server, one version and two runs, like [evaluation 009](009-standard-matrix-servers.md),
which it continues. It is not a claim about other versions, other settings, or a server
reached over HTTPS.

## What was run

- **The program** was built at `8990bad`, the head of pull request #208 on the day.
  Registration by invitation is in v0.1.0 (#206). The inbox from an existing account
  (`init --existing-account`, and `setup`'s question about a taken name) is #208, which was
  not merged on the day: this is a run of that proposal as it stood.
- **Synapse** 1.166.0, the version evaluation 009 pinned, under the same conditions: its
  wheels and those of its dependencies (59 files, binary only), each checked against the
  SHA-256 that PyPI publishes; installed offline and run only inside bubblewrap with every
  namespace unshared, where an outbound connection fails with "Network is unreachable";
  SQLite, no federation, no key servers, the client API on the sandbox's own
  `127.0.0.1:8008`. The program and the driver ran in that same sandbox.
- **Three throwaway configurations:** registration off, which is Synapse's default;
  registration by token (`registration_requires_token`); and registration by token with
  Synapse's rate limits left at their defaults. In the first two the limits were raised
  out of the way, because the driver logs in many times within a minute from one address.
- **The operator's part** was played with Synapse's own means: `register_new_matrix_user`,
  and its admin API to make accounts, list and remove devices, and make single-use
  registration tokens. What Synapse answered each request was read from its own log.
- **Two runs,** each on servers made new. The steps of the first run gave the same
  results in the second. The second added `setup` at a terminal, the registration answer
  for `inhibit_login`, the default limits, and the steps marked "second run" below.
- **Synthetic only:** made-up account names, passwords and one fact. After each run the
  tool directory, the wheels, the databases, the server's keys and every inbox were
  deleted. Nothing was added to a lock file, a script or CI.

## An inbox from an existing account (registration off)

| Step | What came back |
| --- | --- |
| A plain `init` | `registration-closed`: "this relay does not let the program create an account now: ask its operator for an invitation, or for an account made for this inbox (then: init --existing-account); nothing was registered" |
| `register/available`, which `setup` asks about a name | HTTP 403, `M_FORBIDDEN`: with registration off the server does not say whether a name is free |
| The operator makes the account with `register_new_matrix_user`; then `init --existing-account` | The account has one device right after that tool. Refused as `account-in-use` ("it has another device"); "nothing was uploaded", and the device the program made was logged out. The tool's device was the only one afterwards. |
| The operator then removes that device (admin API); `init --existing-account` again (second run) | In a new folder: the inbox was made. In the folder of the refused attempt it stopped on the local check of #214, after logging in, and logged its device out. |
| The operator makes the account with the admin API (a password, nothing else); then `init --existing-account` | No device beforehand, and the server's keys answer names the user with no keys and no identity. The inbox was made on a new `AGENTINBOX-…` device, and its identity was published. Synapse accepted the identity's upload at once: it did not ask for the account's password. |
| The same account again, from another folder | `account-in-use` ("it has another device"); the first inbox's device was the only one afterwards |
| A wrong password | "the relay did not accept this account's name and password: nothing was changed" |
| The same name on another server (`@name:another-server.test`) | Refused by the server as a wrong name or password; no inbox |
| A bare name with the flag | Refused before anything was sent: "for an existing account, the user is its full Matrix ID (@name:server), as you were given it" |
| An account with an identity and no device (the operator removed the inbox's device) | `account-in-use` ("it already has a cross-signing identity"); no device left by the refused run |
| Two inboxes from existing accounts: pair by code, a rule and a fact on one side, a question from the other | The pairing became active; the question was answered, with its source label |
| `setup` at a terminal (second run) | After the name: "The relay did not say whether that name is free, so it was not checked: if it is taken, setup will stop and say so." It then asked for the passphrase twice and a password, and stopped with the `registration-closed` text above. The question about a taken name was never asked. |

## An account by invitation (registration by token)

| Step | What came back |
| --- | --- |
| What the server asks of a registration | One flow: `m.login.registration_token`, then `m.login.dummy`. A first request with the dummy stage is answered 401 with that stage completed. |
| A good invitation | The account and the inbox were made, in three requests: `register` (401), `register/available` (200), `register` with the invitation (200). The server counted the invitation as used once. |
| The same invitation again | **Not `invitation-refused`.** "the relay's answer did not say whether the account was made, so nothing more was sent: the invitation may have been used (its operator's list of invitations shows its uses)". Synapse answers a used token with HTTP 401 and `M_UNAUTHORIZED`. |
| A wrong invitation | The same message; Synapse's answer is the same |
| A taken name, with an unused invitation | `name-taken`, from the first request (`register`, 400); the invitation stayed unused, and it then made an account under a free name |
| No invitation given, without a terminal | `secret-missing` (exit 3), after `register` (401) and `register/available` (200): nothing carrying an invitation was sent, and no account was made |
| Two inboxes made by invitation: pair, a rule and a fact, a question | The pairing became active; the question was answered, with its source label |
| A registration with `inhibit_login`, through the client API with an invitation (second run) | Synapse's answer has `user_id` and `home_server` only: no access token, no device ID. The account had no device, and `init --existing-account` made an inbox from it. |
| `setup` at a terminal, a free name (second run) | It asked "Invitation from the relay's operator (not shown):" after the password, and made the inbox. The invitation was used once. Nothing typed as a secret appeared on the screen. |
| `setup` at a terminal, a name the operator had made an account for (second run) | "That name is taken on this relay. Is it an account made for this inbox, with its password? [y/N]", then its notice, the full Matrix ID, the passphrase twice and "Password of that account". The inbox was made on a new `AGENTINBOX-…` device. No invitation was asked for, and an unused one stayed unused. |

## At Synapse's default limits (second run)

Synapse's own defaults for logins are five in a burst and then one about every five and a
half minutes (`rc_login`: `per_second` 0.003, `burst_count` 5), counted for each address
and for each account. The program logs in once for each command: it keeps its access
token in memory only.

| Step | What came back |
| --- | --- |
| An inbox from an existing account, an inbox by invitation, and the three pairing commands | All worked. With the driver's own login as the operator, that was five logins from the one address. |
| `run` on each side, right after | Both stopped with "relay returned HTTP 429": the sixth and seventh logins from that address |
| One person alone: an inbox from an existing account, then `pair invite` six times in a row | The inbox and three commands worked. The fourth command, the sixth login from the address, was refused: "relay returned HTTP 429". Synapse's answer was `M_LIMIT_EXCEEDED` with `retry_after_ms` 319185, about five minutes. |

In the sandbox both inboxes and the driver share one address, so the limit for an address
came first. The limit for one account is the same size and was not met separately.

## Findings

1. **How an operator makes the account matters.** On Synapse,
   `register_new_matrix_user` leaves a device on the new account, and the program then
   rightly refuses the account as not unused. An account made with the admin API
   (`PUT /_synapse/admin/v2/users/<user ID>` with a password) has no device and works. So
   does the first kind once the operator has removed that device.
2. **`setup` can ask its question only where the server says a name is taken.** With
   registration off Synapse does not say, so `setup` goes on and stops at registration,
   after the person has typed a passphrase twice and a password. The way in there is
   `init --existing-account`, which the refusal names. With registration by token Synapse
   does say, and `setup` made the inbox from the existing account.
3. **The account check's answers are there on Synapse.** The device list is exact, and the
   keys answer names a user who has no keys yet, which the check needs. A registration
   with `inhibit_login` leaves no device.
4. **Synapse did not ask for the account's password** before it took a first identity. So
   the check that runs again before that upload's password retry has still not met a real
   server that asks; it is shown only with a test front that asks.
5. **A used or wrong invitation reads as uncertain on Synapse.** The program takes only
   `M_FORBIDDEN` on the invitation's stage as the server refusing the invitation, which is
   what the project's pinned relay answers. Synapse answers `M_UNAUTHORIZED`, and the
   program then says it does not know whether the account was made. Nothing is sent twice,
   so this is safe; but for a mistyped invitation "may have been used" misleads. The
   Matrix specification (v1.19) asks only for a 401 with the standard error fields when a
   stage fails, and names no code for this stage; its example shows `M_FORBIDDEN`.
6. **A taken name costs no invitation on Synapse either:** the server refuses the name at
   the first request, before an invitation is asked for or sent.
7. **The default login limits are met in ordinary use.** One login for each command means
   that a first sitting (make the inbox, pair, start `run`) uses the five logins Synapse
   allows in a burst, and the next command waits about five and a half minutes. The
   program says only "relay returned HTTP 429": not that the server asks it to wait, nor
   for how long, although Synapse's answer gives the time.
8. **A second `init` in a folder that a failed `init` left** (issue #214, in v0.1.0, on any
   server). This run met it twice. With a single-use invitation the second `init` also
   used the invitation: seen here with the program built from the tagged source, and with
   the release's own Linux program. With `--existing-account` (#208) the second `init`
   logged in, stopped on the same local check and logged its device out. A new folder
   worked each time.

## Compatibility, as of this run

| Server | Version | Tested | Result |
| --- | --- | --- | --- |
| Tuwunel (Conduit family) | 2.1.0, pinned | in CI, every pull request | works: the project's test relay |
| Synapse | 1.166.0 | evaluation 009 (one run) and this one (two runs), loopback HTTP | open registration (009), registration by token, and an account made with the admin API (#208, not merged on the day) each gave a working inbox; a used or wrong token is not named as such; at the default login limits the sixth login in a burst is refused for about five minutes |
| Other servers, other versions, any server over HTTPS | | no | not claimed |

## Not run

- A Synapse on another machine, or over HTTPS.
- Any other version, and any other server.
- An invitation that has expired, or one with uses left over.
- The login limit for one account, apart from the limit for an address.
- A relay that asks for the account's password before it takes an identity.
- `run --agent` and the bridge.

## Changes to propose (no code here)

1. **Name a refused invitation on Synapse.** Count `M_UNAUTHORIZED` on the invitation's
   stage (the same session, the same flows, that stage not completed) as
   `invitation-refused`, as `M_FORBIDDEN` is today. Decision 009 kept this to an answer
   tied to the stage, and its first pull request to `M_FORBIDDEN`, since
   `M_UNAUTHORIZED` is a general error; this run is the evidence to decide it again.
2. **Say in the operator's notes how to make an inbox's account on Synapse** (finding 1),
   that the person then uses `init --existing-account` with the full Matrix ID
   (finding 2), and what the login limits mean for an inbox: either `rc_login` is raised
   for it, or a person waits (finding 7).
3. **Say what an HTTP 429 is:** that the relay asks the program to wait, and for how long
   when the relay says (a bounded number read from its answer), instead of "relay returned
   HTTP 429".
4. **Issue #214** was fixed on its own for v0.1.1 (#221): `init` again in the same folder
   works when the first one stopped before its keys were made, and a folder that holds
   keys is refused before the relay is asked anything. #208's `--existing-account` takes
   the same check, with its own test.
