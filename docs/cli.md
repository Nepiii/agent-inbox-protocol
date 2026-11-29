# The `agent-inbox` command

The pilot's program for one owner. It is a single foreground process: you start it,
it runs your agent, and you type commands into it. There is no background service and
no local socket. Everything here uses synthetic accounts on a relay running on your
own machine (`127.0.0.1`); nothing else is supported in the pilot.

Spec references: [protocol](spec/v0.1/protocol.md), [threat model](spec/v0.1/threat-model.md).

## Commands

```
scripts/dev-relay.sh [--port <n>]                           # the local relay (see below)
agent-inbox --dir <directory> init --relay http://127.0.0.1:<port> --user <name> [--device <ID>]
agent-inbox --dir <directory> pair invite [--minutes <n>]   # prints an invite
agent-inbox --dir <directory> pair accept                   # reads an invite on standard input
agent-inbox --dir <directory> pair confirm                  # reads an acceptance on standard input
agent-inbox --dir <directory> run                           # the live agent
```

- `init` creates the account on the local relay, the encrypted store, and the agent's
  identity, and writes `config.json` (relay, user ID, device ID: nothing secret) and
  empty `rules.json` and `facts.json`. The directory is created for its owner only
  (mode 700).
- Pairing: the inviter runs `pair invite` and hands the printed line to the other
  owner out of band; the other owner runs `pair accept` with it and hands back the
  printed acceptance; the inviter runs `pair confirm` with that. The pairing becomes
  active when both run `run`. `pair accept` and `pair confirm` first ask for the line
  to paste ("Paste the invite, then press Enter:"), and only then for the secrets.
  Both print `Paired as pairing-NNNN`: that pairing ID is the `<peer>` of the commands
  inside `run` and of the rules.
- `init` and `pair` open the store, do their one thing and exit. They cannot run
  while `run` is running on the same directory (the store has one writer).
- Rules and facts are the owner's own files, `rules.json` and `facts.json`, read
  when `run` starts.

Inside `run`, type `help`. The commands are:

| Command | What it does |
|---|---|
| `held` | Lists held replies: number, request ID, peer, type, project, revision, expiry. No reply or fact text. |
| `show <n>` | Shows held reply `n` in full, each statement with its source, and its revision. |
| `approve <n> <revision>` | Approves exactly the revision you were shown in full with `show`. A revision that was only listed, or that an edit produced and you have not shown yet, cannot be decided: show it first. If the reply changed since, nothing is approved. |
| `refuse <n> <revision>` | Declines it, under the same rule; the peer gets the uniform refusal. |
| `edit <n> <statement>` | Changes the text of one statement; the new text is asked for on the next line. This makes a new revision and voids earlier approvals and earlier displays. |
| `ask <peer> <type> <project> [minutes]` | Sends a question; its text is asked for on the next line. Valid for 60 minutes unless you say otherwise (at most seven days). At most 64 questions can be open at once. |
| `rules`, `peers` | Lists the rules and the pairings. |
| `revoke <peer>` | Revokes a pairing at once, on your side: from then on nothing more is handed over for it or accepted from it. It cannot take back a reply already handed over to encryption before it. The other owner's agent is not told and still lists the pairing as active. |
| `quit` | Stops. Held replies are destroyed (see Limits). |

The `<n>` of `show`, `approve`, `refuse` and `edit` is the number in the latest `held`
listing: after a new alert, type `held` again before using it.

What becomes of each reply is printed when it happens: sent, refused, destroyed
(expired, or its pairing is gone), or "handed over, but not confirmed" (see Limits). A
request that reached your rules and is refused there (or later, without a reply being
composed) gets the uniform refusal without being held, and is shown as one line with
its request ID, peer, type and project only. A request refused before your rules were
consulted (malformed, outside its validity, or older than the replay barrier) is shown
with its peer alone: nothing it contains is shown.

## Secrets

Two secrets belong to each owner: the **store passphrase**, which encrypts the
agent's keys and its queue of undelivered messages, and the **relay account
password**. Each command asks for both on the terminal, without showing what you type:
echo is switched off before each question appears, and the terminal's settings are
put back afterwards (tested on a pseudo-terminal). If the program is killed while it
waits for your input, echo can stay off; `stty sane` restores it. An empty answer is
refused ("nothing was typed for the store passphrase"), and a passphrase that does not
open the store is reported as such, without repeating it.

- They are never accepted as command-line arguments (an option that is not listed
  above is refused, without repeating its value) and are never read from, or written
  to, a file.
- **With a secret manager**, put them into the environment of the one process you
  start, as `AGENT_INBOX_STORE_PASSPHRASE` and `AGENT_INBOX_ACCOUNT_PASSWORD` (one or
  both; a secret that is not in the environment is asked for). The program takes both
  out of its own environment when it starts, before it asks anything or starts any
  other process, so that no process it starts inherits either of them (tested with
  one injected and one typed). A value that is empty or is not valid text is refused,
  by the variable's name only. That is all the removal does. On Linux the environment a
  process was started with stays readable in `/proc/<pid>/environ`, to the same user
  and to root, for as long as the process runs (tested: `tests/cli_environment.rs`).
  The environment route protects the secrets from being typed, stored in a shell
  history or a file, and passed on to child processes. It does not protect them from
  another process running as the same user, or from root.
- **Without a secret manager**, type them at the prompt each time. Do not put either
  one into a file, a shell profile or a command line: that would leave the store's
  encryption guarded by a readable file.

## The local relay

`scripts/dev-relay.sh` starts the pilot's relay for use by hand: the same pinned,
checksum-verified Tuwunel release the tests use (installed by `scripts/test-relay.sh`).
The relay binary runs as you, so both scripts check it before running it: it, its
directory and `.relay` must be yours and writable by you alone, and the binary must
have its pinned SHA-256, checked again right before every start. An install that fails
a check is refused and left as it is; the message gives the read-only check and your
choices (`chmod go-w`, or set the install aside for a fresh one). It runs in the
foreground of its own terminal, listens on `127.0.0.1` only (port 8008,
or `--port <n>`), and prints `local relay ready: http://127.0.0.1:<port>`: that URL is
the `--relay` of `init`. It prints that line only once the listener on that port is
the relay it started; if another process has the port, it says so and stops, and
nothing is announced. Ctrl-C stops it, as does closing its terminal. Its accounts and
data are kept in `.relay/dev/default/` in the project folder (gitignored, private to
you); `scripts/dev-relay.sh reset` deletes them while it is stopped, and refuses while
it runs. The script uses and deletes only directories it made itself there: it
refuses a link, or a directory it did not create, without writing to it. Federation is
off.
Anyone on this machine can register an account on it: open registration is a property
of this local pilot relay, not a recommendation for any other relay.
`tests/cli_binary.rs` starts the relay this way and drives the built program through
the pilot path; the acceptance run does so with the release build.

## The relay account and its login

- `init` registers the account on the local relay. Open registration is a property of
  the local pilot relay, not a recommendation for any other relay.
- Each command first checks and locks the store directory, and refuses it if it is not
  private to you or is in use, before it reads any file in it or contacts the relay.
  It then opens the store and deletes undelivered messages that are due (before it
  reads your rules, facts or replay markers, so this happens even if one of them is
  broken), and only then logs in, with the agent's own device ID, when the agent first
  needs the relay. The access token is
  kept in memory only; it is never written to disk.
- The program **never logs out**. In Matrix, logging out deletes the device together
  with its keys ([Client-Server API v1.19, `POST /logout`](https://spec.matrix.org/v1.19/client-server-api/#post_matrixclientv3logout)),
  which would destroy the agent's identity on the relay. The device therefore stays
  registered on the relay, and the access token of the most recent start stays valid
  there until the next start: a login with the same device ID makes the relay
  invalidate the tokens it gave that device before (same specification,
  "Relationship between access tokens and devices"). For the pilot's local relay with
  synthetic accounts this is accepted; for any shared relay it is part of the decision
  about hosting a relay.

## What is printed, and what is kept

- Reply and fact text appears in exactly two places: `show`, and the answer to a
  question you asked yourself. A listing, an alert, an outcome line, an error and the
  exit message carry identifiers, types, projects, revisions and times only.
- An answer is shown only if it answers a question you asked that peer and that has
  not expired, and only once. Anything else a peer sends is not shown.
- Everything a peer supplied, and every reply shown for approval, is shown as inert
  text: control characters (line breaks, terminal escape sequences) and bidirectional
  formatting characters appear as `\u{..}` escapes instead of acting on your terminal,
  and a backslash appears doubled, so an escape and the same characters typed literally
  never look alike.
- The alert for a held reply is one fixed line, the same for every reply.
- There is no log file. Lines are read from the terminal as they come; no history file
  is written.

## Limits

- **Held replies live only in the running process.** Nothing held is written to disk.
  Stopping the program, or its failure, destroys every held reply and every approval;
  the person who asked gets no answer and has to ask again with a new request, and
  after a restart there is no record of what was held.
- **Deadlines are kept by the running program.** While it runs, a held reply is
  destroyed at its request's deadline, and so is undelivered ciphertext and the text of
  a question of yours that could not be sent yet (also while the relay does not
  answer); a question that missed its deadline is never sent. While it is
  stopped nothing can happen at a deadline; at the next start, before anything else and
  before the relay is asked anything, undelivered ciphertext that is due, or whose
  pairing is gone, is deleted.
- **"Handed over, but not confirmed"** means the reply was given to the encryption
  library and its result could not be confirmed as stored. It may or may not arrive; it
  is never sent a second time. If the program stops between handing a reply over and
  reporting it, you are not told what became of it.
- **A slow relay can hold up receiving.** The agent asks the relay about the sender of
  every message it takes in; while that question goes unanswered, nothing new is
  received (until the connection's time limit). Held replies, undelivered messages and
  owed refusals still expire on time meanwhile.
- **Store directory checks are made on Linux only**, the pilot's platform: the store
  directory must be private to its owner, contain only the owner's own files without
  links, and sit where nobody else could replace it. Copying a store in from elsewhere
  is not supported.
