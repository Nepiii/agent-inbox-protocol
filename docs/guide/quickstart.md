# Quickstart

Two owners, alice and bob, each run the `agent-inbox` program on one Linux machine, with
a local relay. alice asks, bob answers under his own rules. This is the **local pilot
only**: synthetic accounts and content, and a relay on the loopback address
(`127.0.0.1`). It is not a release; read the [limits page](limits.md) first.

The steps below were run by hand once during #35 (2026-11-29, Linux, release build of
an earlier revision). The final revision's path runs automatically in
`tests/cli_binary.rs`, which the project's acceptance job runs against the release
build; the final relay start and stop were also checked by hand. The statements, sources
and questions below are the ones that test uses; it writes them as files, while this page
writes them with the program's own questions (step 5). The full reference is
[docs/cli.md](../cli.md).

You need three terminals in the project folder: one for the relay, one for alice and one
for bob. `<dir-a>` and `<dir-b>` are each owner's own new directory, given as an absolute
path (a path containing `..` is refused). An AI agent or a script can do the setup and
pairing without a terminal and list held replies; `ask`, `grant` and every decision are
typed at `run`'s terminal, and `run`'s standard input does not accept them. See
[driving agent-inbox from an agent or a script](../cli.md#driving-agent-inbox-from-an-agent-or-a-script).

## Secrets

Unless they were given through the environment by a secret manager
([docs/cli.md, Secrets](../cli.md#secrets)), each command that needs them asks for two
secrets, in this order: `Passphrase for your inbox's keys:` and then `Relay account password:`. Echo is
switched off at those two prompts (not at the prompts that ask you to paste an invite or
an acceptance), and nothing secret is printed. If the program is killed while it waits at
a secret prompt, see [docs/cli.md, Secrets](../cli.md#secrets) for restoring the
terminal. Never put a secret on a command line or in a file.

## 1. Build (once)

```
scripts/dev-toolchain.sh
scripts/cargo.sh build --locked --release --bin agent-inbox
```

The first command installs the pinned Rust toolchain inside the project folder
(`.toolchain/`), downloading it from `static.rust-lang.org`; nothing is written to your home
directory. It may print `info: skipping toolchain installation`, which is expected. The
second builds `target/release/agent-inbox`, fetching its pinned crates from crates.io.

## 2. Start the local relay (relay terminal)

```
scripts/dev-relay.sh
```

On first use it installs the pinned relay (Tuwunel), downloaded from its GitHub
releases (`github.com/matrix-construct/tuwunel`) and checked against its pinned SHA-256.
It needs bubblewrap (the relay runs in its sandbox, with no route out), python3 and `ss`
(iproute2); each missing one stops it with a message naming it
([docs/cli.md, the local relay](../cli.md#the-local-relay)).
It prints a warning that open registration is enabled, which is expected for this local
relay, then `local relay ready: http://127.0.0.1:8008 ...`. Ctrl-C stops it.
`scripts/dev-relay.sh reset`, while it is stopped, deletes its accounts and data. If port
8008 is taken, it says so: choose another with `--port <n>`, and use that port in the
`--relay` address below.

If it refuses to start because of its install, it changes nothing and prints a read-only
`stat` check of the paths involved and your choices: if those files are yours and
unchanged, remove group and other write from every path it lists; otherwise set the
install aside and run `scripts/test-relay.sh` for a fresh, checksum-verified install. A
binary whose checksum differs is not a permissions problem: reinstall, and never run it.

## 3. Create each owner's agent

In alice's terminal, then in bob's:

```
target/release/agent-inbox --dir <dir-a> init --relay http://127.0.0.1:8008 --user alice
target/release/agent-inbox --dir <dir-b> init --relay http://127.0.0.1:8008 --user bob
```

Each prints `Created the agent of @alice:relay.test.` (or bob). The directory holds
`config.json` (nothing secret) and empty `rules.json` and `facts.json`. **Known issue in 0.1.0** ([#TODO(release): the issue number](https://github.com/Nepiii/agent-inbox-protocol/issues/TODO(release): the issue number)): If `init` fails, retry in a new, empty folder. Retrying in the same folder can register the relay account and then fail locally without creating an inbox. If that already happened, the account name may now be taken; use a different name or contact the relay operator.

## 4. Pair

Run these three in the same folder, so that each finds the file the one before wrote.

1. alice: `target/release/agent-inbox --dir <dir-a> pair invite --out invite.aip`. It
   writes the invite to `invite.aip` and prints its code: 25 digits in five groups. With
   two people, she sends the file and reads the code to bob on a call.
2. bob: `target/release/agent-inbox --dir <dir-b> pair accept invite.aip`. It shows the
   code of the file it received and asks `Same digits? [y/N]`: compare it with alice's
   code, and only if every digit matches, type `y`. After his secrets it prints
   `pair: accepted the invite of @alice:relay.test as pairing-0001 (code matched)`,
   writes `acceptance.aip` and prints that file's code.
3. alice: `target/release/agent-inbox --dir <dir-a> pair confirm acceptance.aip`. She
   compares that code the same way and types `y`; after her secrets it prints
   `pair: paired with @bob:relay.test as pairing-0001 (code matched)`.

A "no", or a file changed on the way, changes nothing: no pairing is made and the invite
stays usable.

`pairing-0001` is the pairing ID: rules and commands refer to it. Each side numbers its
own pairings, counting up, so the two sides' IDs can differ (for example after pairing
again); a rule names the ID that its own side printed.

## 5. bob's rules and facts

bob writes three facts and three rules with `fact add` and `rule add`, before his `run`,
which reads them when it starts. Each command asks one question at a time and shows what it
will write before it asks `[y/N]`; nobody edits a file. In bob's terminal, run
`target/release/agent-inbox --dir <dir-b> fact add` three times, with these answers:

| Question | Fact 1 | Fact 2 | Fact 3 |
|---|---|---|---|
| Which project? | `example-garden-app` | `example-garden-app` | `example-garden-app` |
| The fact, in one line | `Seed order is due on 2030-03-01.` | `Invoice 7 for the seed order is 120 euros.` | `The owner worked on the seed order on Tuesday evening.` |
| Which request types? | `1` (`fact.lookup`) | `2` (`billing.question`) | `3` (`activity.query`) |
| Source label | `note:example-001` | `note:example-003` | `note:example-002` |
| Date | `2030-02-10` | `2026-11-01` | `2026-11-01` |
| Checked against its source? | `y` | `y` | `y` |
| Other wordings | `seed order, seed purchase` | `invoice` | `seed order` |
| Write this fact? | `y` | `y` | `y` |

`y` to "Checked against its source?" is right here only because these facts are made up for
this page. For any other fact it states that you verified it against its source. Each ends
with `Fact <n> written.` A fact is used only for its own project and only for the
request types it may answer; its text is what an answer sends, with its source label, its
project and its date. Other wordings help match a question and are never sent.

Then `target/release/agent-inbox --dir <dir-b> rule add` three times. The peer is `1`, the
pairing from step 4, and the project is `1` (`example-garden-app`, from the facts):

| Question | Rule 1 | Rule 2 | Rule 3 |
|---|---|---|---|
| Which request type? | `1` (`fact.lookup`) | `2` (`billing.question`) | `3` (`activity.query`) |
| What happens to each question? | `2` (`auto`) | Enter (`needs-approval`) | `3` (`refuse`) |
| Also answer from facts you have NOT checked? | Enter (no) | | |
| Let answers to this peer leave without you? | `y` | | |
| Write this rule? | `y` | `y` | `y` |

Before the `auto` rule is written, it shows what it would answer today (the facts, by number
and source label, never their text), then asks for that consent on its own. The consent also
covers any fact you add later for this project and type, once marked checked: it is answered
automatically too, without you. Enter at "NOT checked" keeps unchecked facts out of automatic
answers. Each ends with
`Rule <n> written.` Both commands keep the previous file as `rules.json.bak` or
`facts.json.bak`; `rules` and `facts` list what was written.

A script can write the files instead; the facts' format is in the
[command reference](../cli.md). The commands store each date as midnight UTC, so their
records are equivalent to a script's, not byte for byte the same. The
[example rules](../spec/v0.1/examples/rules.json) file is illustrative and is not the same
policy: its `auto` rule has no `"requireReviewed": true`, so it would also answer from facts
nobody checked. A script that wants the rules above must set `"requireReviewed": true` on the
`auto` rule, as `rule add` does when you press Enter at "NOT checked".

## 6. Run both agents

```
target/release/agent-inbox --dir <dir-b> run
target/release/agent-inbox --dir <dir-a> run
```

bob's prints `agent-inbox is running. 3 rule(s), 3 fact(s) loaded, 0 fact record(s) rejected.` Inside `run`,
`help` lists the commands. In alice's terminal, `peers` shows
`pairing-0001: @bob:relay.test (active)`.

## 7. Ask, approve, refuse

Each `ask` prints `Your question (one line):`; type the question shown.

| Who | Types | Sees |
|---|---|---|
| alice | `ask pairing-0001 fact.lookup example-garden-app`, then `When is the seed order due?` | `Done.`, then `Asked as req-…` once the question is committed, then the answer `1. Seed order is due on 2030-03-01.` with its source `note:example-001` |
| bob | | `* Reply to request req-… from pairing-0001: sent.` (automatic rule) |
| alice | `ask pairing-0001 billing.question example-garden-app`, then `What is the invoice amount for the seed order?` | `Done.`, then `Asked as req-…` once the question is committed; no answer yet |
| bob | | `* A reply is waiting for your review. Type: held` |
| bob | `held` | `1. request req-… from pairing-0001: billing.question / example-garden-app, revision N, …` (no text) |
| bob | `show 1` | the reply in full: `Invoice 7 for the seed order is 120 euros.` with its source |
| bob | `edit 1 1`, then `Invoice 7 for the seed order is 120 euros, payable on delivery.` | `Changed. This is now revision M; earlier approvals no longer count.` |
| bob | `approve 1 N` (the old revision) | `Show it first: show 1. …` Nothing is sent |
| bob | `show 1`, then `approve 1 M` | `Recorded.`, then `sent.` |
| alice | | the answer, with exactly the edited text |
| alice | `ask pairing-0001 activity.query example-garden-app 30`, then `What did the owner work on for the seed order?` | `refused`: the uniform refusal |
| bob | | `* Reply to request req-… from pairing-0001: activity.query / example-garden-app, refused (the peer gets the uniform refusal).` |
| alice | `ask pairing-0001 billing.question example-garden-app`, then `Is invoice 7 paid?` | `Done.`, then `Asked as req-…` once the question is committed; no answer yet |
| bob | | `* A reply is waiting for your review. Type: held` |
| bob | `held`, `show 1`, then `refuse 1 <revision>` with the revision just shown | `refused (the peer gets the uniform refusal).` |
| alice | | `refused` |
| alice | `revoke pairing-0001`, then `peers` | `pairing-0001: @bob:relay.test (revoked)`. Revocation is local: bob still sees `(active)`, and a reply already committed for transmission cannot be recalled |
| both | `quit` | the program ends; held replies are destroyed |

`<n>` in `show`, `approve` and `refuse` is the number in the latest `held` listing, so
type `held` again after a new alert.

An AI agent can ask in alice's place through the MCP bridge, within grants she makes:
[quickstart for an AI agent](agent-quickstart.md).

## What this does not show

Only the local pilot: one machine, the loopback relay, synthetic data, and the program
run as above. Nothing here has been verified with real data or another relay; for several
machines, TODO(release): the #48 result as an attributed operator report, not independently checked. See the [limits page](limits.md).
