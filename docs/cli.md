# The `agent-inbox` command

The pilot's program for one owner. It is a single foreground process: you start it,
it runs your agent, and you type commands into it. There is no background service and
no local socket. Everything here uses synthetic accounts on a relay running on your
own machine (`127.0.0.1`); nothing else is supported in the pilot.

Spec references: [protocol](spec/v0.1/protocol.md), [threat model](spec/v0.1/threat-model.md).

## Commands

```
scripts/dev-relay.sh [--port <n>]                           # the local relay (see below)
agent-inbox setup                                           # a new inbox, asking one question at a time
agent-inbox --dir <directory> init --relay http://127.0.0.1:<port> --user <name> [--device <ID>]
agent-inbox --dir <directory> init --relay https://<relay> --user <name> [--relay-ca <file> [--relay-ca-sha256 <64 hex digits>]]  # over HTTPS (below)
agent-inbox --dir <directory> init --relay <relay> --user <@name:server> --existing-account  # an account made for this inbox (below)
agent-inbox --dir <directory> relay-ca replace <file> [--relay-ca-sha256 <64 hex digits>]  # a rotated pinned CA (below)
agent-inbox --dir <directory> pair invite [--minutes <n>] [--out <file>]  # an invite and its code
agent-inbox --dir <directory> pair accept [<file>] [--out <file>]           # after comparing its code
agent-inbox --dir <directory> pair confirm [<file>]                         # after comparing its code
agent-inbox --dir <directory> pair invite --text                          # also accept and confirm: blocks pasted in a chat (below)
agent-inbox --dir <directory> --non-interactive pair accept [<file>] --code <25 digits>   # scripts (below)
agent-inbox --dir <directory> --non-interactive pair accept [<file>] --trust-channel      # scripts (below)
agent-inbox --dir <directory> --non-interactive pair confirm [<file>] --code <25 digits>  # scripts (below)
agent-inbox --dir <directory> --non-interactive pair confirm [<file>] --trust-channel     # scripts (below)
agent-inbox --dir <directory> status                       # the inbox, its relay, its pairings
agent-inbox --dir <directory> run [--agent-endpoint <dir>]  # the live agent
agent-inbox --dir <directory> run --agent                   # with the agent endpoint in the inbox folder (below)
agent-inbox --dir <directory> connect claude                # the line that connects Claude Code (below)
agent-inbox --dir <directory> connect codex --user-wide     # the lines that connect Codex, user-wide (below)
agent-inbox --dir <directory> rule add                      # a rule, by answering questions (below)
agent-inbox --dir <directory> fact add                      # a fact, by answering questions (below)
agent-inbox --dir <directory> rules                         # the rules, numbered
agent-inbox --dir <directory> facts                         # the facts, numbered, without their text
agent-inbox --dir <directory> rule remove <n>               # rule <n> of the listing
agent-inbox --dir <directory> fact remove <n>               # entry <n> of the listing
agent-inbox --dir <directory> template add                  # a template for your AI agent, by answering questions
agent-inbox --dir <directory> templates                     # the templates, numbered
agent-inbox --dir <directory> template remove <n>           # entry <n> of the listing
```

Three commands are run by other programs, not by you:

```
agent-inbox bridge --socket <dir>/inbox.sock --owner-uid <n>  # for an AI agent (below)
agent-inbox self-install --to <dir> --program-sha256 <64 hex digits> --notices-sha256 <64 hex digits>  # run by the installer only (below)
agent-inbox first-start                                     # run by the installer only (below)
```

The program alone, `agent-inbox`, opens the inbox in `~/agent-inbox`, or starts `setup` if
nothing is there, or only what a `setup` that stopped before it made any key left; if
something else is there that is not a finished inbox, it stops and says to
run `setup`. With `--dir <folder>` and no command, it opens that inbox, as `run` does. `setup`
ends by opening the inbox it made, in the same terminal.

- `setup` is for a person setting up their first inbox. It asks one question at a time and
  checks each answer as it is given, asking again with the reason when one does not
  pass:
  - the folder (`~/agent-inbox` unless you give another): new, or empty. When
    `~/agent-inbox` already holds an inbox, it is not offered: `setup` says
    `An inbox is already in <folder>.` / `For a second inbox, type another folder:`, and
    Return alone asks again;
  - then, after two lines on what a relay is (`Your relay is the service that carries
    your encrypted messages.` / `Its operator gave you the relay's address and, for most
    relays,` / `a relay invitation that works once.`), `Relay address:`: the address you
    were given (an empty answer is asked again). It must answer like a relay, so start
    it, or your tunnel to it, first; when it does, `setup` says `A relay answered.`;
  - `If you were given no relay invitation, just press Return.` / `Relay invitation (not
    shown as you paste it):`,
    before the name and the passphrase. It is kept in memory only and sent only if the
    relay's registration asks for one (see "An invitation", under Secrets). If the relay
    asks and none was given, `setup` stops with nothing registered:
    `This relay needs a relay invitation. Ask its operator for one. [registration-closed]`, then
    the line to paste to start again; the same folder can be given again;
  - `Your name on the relay:`: lowercase letters, digits, `.`, `_` and `-`, not taken (if
    the relay does not say, `setup` says it could not check, and a taken name is then
    refused when the account is made);
    If the name is taken, `setup` asks `That name is taken on this relay. Is it an
    account made for this inbox, with its password? [y = yes / Return = no]`. `y` or `yes` makes the inbox log
    in to it, as `init --existing-account` does (below), instead of registering. `setup`
    then says what that means and asks for the account's full Matrix ID as you were
    given it (`@name:server`, of the name you typed), so that the login is for exactly
    that account; where it would ask for a new password it asks for that account's own.
    Any other answer asks for another name.
  - `You will need a passphrase each time you open your inbox.` / `Type a new passphrase
    for your inbox (not shown):`, then `Again, to check:`, not shown as you type. For an account
    that `setup` registers, that is the only secret: the relay password is not asked (see
    "One secret for an inbox `setup` made", under Secrets). For an existing account,
    `setup` also asks that account's own password, not shown.

  Nothing is made until every answer is good. The folder is checked again right before
  anything is made in it: if something was put there meanwhile, `setup` stops with
  nothing registered. Ctrl-D at any question stops it, with nothing made. Then it says
  `Creating your account on the relay and your inbox's private keys…` (for an existing account,
  `Logging in to your account on the relay and making your inbox's private keys…`; for both,
  `Your inbox keeps its private keys on this computer.`) and does what `init` does (for a
  new account, with the password it made, which it keeps in the inbox once the inbox is
  made; it then says
  `Your inbox saves the relay password here. Your passphrase unlocks it, so`
  `you need only your passphrase and this inbox folder.`),
  then opens the inbox in the same terminal, which says:

  ```
  Your inbox is ready and open in this window.
  Closing this window stops your inbox.
  To open it again, in any window, paste this line:
    /Users/sam/aip/agent-inbox

  To add a contact:
    if you are the one inviting, type   invite
    if you were sent a block, type      accept
  inbox>
  ```

  A later opening (`run`, the program alone) starts with
  `Your inbox is open in this window. It holds 1 fact.` (`2 facts`, `no facts yet`); when
  a saved fact record could not be read, `1 saved fact could not be read and was left out.`
  and `  To see which, close your inbox (quit), then run:` with the program's full line with
  `facts`, which lists it with the reason (`facts` cannot run while the inbox is open). Then the
  same two lines on closing the window, `Type help for all the commands.`, and its
  contacts. When `TMUX` or `STY` is set, the last line before the first `inbox>`, after an
  empty line, is `This looks like a shared terminal. If an agent can control this window, it can type approvals here.`
  It blocks nothing. A folder that already
  holds an inbox is never touched: `setup` stops and says how to see it with `status`. It
  takes a new or empty folder, or one that holds no more than what a `setup` stopped before it
  made any key leaves there: an `agent.lock` with nothing in it and an empty `crypto` folder.
  If it stops after the relay registered your name (the connection broke, for example),
  that name stays taken: run `setup` again, by the line it gives, with a new folder and
  another name. Scripts
  use `init`.
- `init --existing-account` (Decision 009) makes the inbox from an account that already
  exists on the relay, instead of registering one: for a relay whose operator made an
  account for you, because you cannot register there. Use it only with an account **made
  for this inbox alone**, never your own Matrix account that another app uses: making the
  inbox logs in, adds a device to the account and publishes the account's cross-signing
  identity. `init` says so once before it logs in (with `--json` it does not: this text
  and `--help` say it).
  - **The account, by its full ID.** With this flag, `--user` is the account's full
    Matrix ID, `@name:server`, as its operator gave it to you. A bare name is refused
    before anything is touched. The server's name is never taken from the relay's
    address: the two can differ.
  - **A new device, checked.** The device is new each time: `AGENTINBOX-` and 26 random
    characters (128 bits from the system's random source; `--device` is refused with
    this flag). The relay's answer to the login must name exactly the account you gave,
    server name included, and exactly this device, and carry a token. If it does not,
    the token is used for nothing and nothing is logged out, since that could remove
    someone else's device. A login the relay refuses is the name or the password, unless
    the relay refuses your address altogether (`relay-access-refused`).
  - **An unused account, or nothing.** Before anything is uploaded, two answers must
    both show that the account holds nothing but this device. Its device list must show
    exactly this device (this catches a device that never uploaded keys). Its keys must
    be a complete answer about this account, with no cross-signing identity and no
    device keys at all: keys filed under the new device's own ID are not its own, since
    it has uploaded none yet. Any of these is refused as `account-in-use` ("is not one
    made for this inbox alone"); so is an answer that is missing, partial or malformed
    ("could not be shown to be this inbox's alone"). There is no option to go on anyway.
  - **Asked again before the identity is published.** Right before the identity is
    uploaded, and again before that upload is retried with the account's password on a
    relay that asks for it, both answers are asked for again. By then this device has
    uploaded its keys, and what the relay files under its ID must be exactly those: its
    own public keys, signed by it. A device that appeared, keys under its ID that are not
    its own, or an identity the relay shows for the account in any answer by then, is the
    same refusal: the identity is not published.
  - **Only its own device is ever logged out, and the refusal says what is left.**
    Whenever making the inbox stops after the login was checked (the account is in use,
    the relay fails, or a last local step fails), the program logs out the one device it
    logged in, with that device's own token. A Matrix server then removes that device
    and the keys it uploaded; if the logout fails, the refusal names the device for the
    relay's operator to remove. The refusal keeps its reason, and then says what is known
    of the identity on the account: not published; perhaps published (no answer said
    whether the relay took it); or published. A published identity stays on the account,
    which can then hold no other inbox as it is: ask the relay's operator for a new one.
  - **An inbox, or none.** `config.json` is what makes the folder an inbox, and it is
    the last thing made, for a new account too. It is written and synced under a name of
    this run's own beside it (`config.json.new-` and 32 random hexadecimal digits, made
    new), and then given its name in one step, by a hard link, which is refused if a
    `config.json` is there. So the name never shows an unfinished file and never
    replaces one, and nothing that was in the folder already is replaced or removed,
    whatever it is called. Until that step the folder is not an inbox, whatever else is
    in it, and every command says so; after it, nothing of this `init` is undone. The
    folder must be on a file system that can hard-link a file, as every usual Linux and
    macOS disk can.
  - **If `init` is cut off at that very step** (the machine stops between its two
    halves), `config.json` can be left with a second name, the staging name of that run.
    The inbox was made, but the next command refuses the folder, because a file in it
    has another name, and names it. Put it right by removing only that leftover name:
    the `config.json.new-...` file that is the same file as `config.json` (`ls -li`
    shows the same number before both). `config.json` and the inbox's device stay as
    they are. The program does not remove it by itself, and its check for second names
    makes no exception for it.
  - **What this cannot promise.** These checks cannot stop another app from setting up
    the same account at the very same moment: the account must be used by the inbox
    alone. The program does not claim that it can never overwrite an identity on a
    server that accepts a second one.
  - **Tested so far** against the project's pinned relay only. It has not been run
    against Synapse or another Matrix server yet.
- `init` creates the account on the local relay, the Matrix crypto store with
  passphrase-protected values, and the
  agent's identity, and writes `config.json` (relay, user ID, device ID: nothing secret)
  and empty `rules.json` and `facts.json`. The directory is created for its owner only
  (mode 700). Of what is on disk, only the Matrix crypto store in `crypto/`, whose stored key material and queued outgoing records the library encrypts with the passphrase (the database itself is not an encrypted volume) is protected by the passphrase. The JSON
  files (config, rules, facts, markers, templates, and `state.json`) are plain text,
  protected by the directory's permissions, readable by anything running as you. The
  files this version makes there are also mode 600 whatever your umask is, as defence in
  depth. That applies when a file is made: `state.json` and `markers.json` take it at
  their next write, while files made by an earlier version (`config.json`, the lock
  files) keep their mode, and files you wrote or put there yourself (rules, facts,
  `templates.json`) and the crypto store are never changed, except by `rule add`,
  `fact add` and `remove` when you run them (below). To check an older directory,
  look at named files (`ls -l config.json agent.lock markers.lock`) and, if you want,
  tighten those you choose one by one (`chmod 600 config.json`); don't change the whole
  directory recursively. See
  [who sees what](guide/visibility.md#what-is-out-of-scope).
- If `init` stops before the inbox is made, put the cause right and run it again. If it
  stopped before its keys were made, the folder holds only `agent.lock` and an empty
  `crypto/`, and `init` starts over in that same folder. If it stopped later, the folder
  holds keys: `init` then refuses it before it reads a secret or asks the relay anything,
  and says to use a new, empty folder. The relay may have registered the name by then;
  the next `init` says so if it is taken. (In v0.1.0, a second `init` in the same folder
  registered the account and then stopped without making an inbox: #214.)
- The relay account's password is sent to the relay when the account is created and at
  each login; after that the agent sends an access token, kept in memory only, with every
  request. On one machine this is plain HTTP over loopback; across two machines, an SSH tunnel protects the connection between the machines, and on each end it is still plain HTTP (the intended two-machine setup, to be tested by #48)
  ([two machines](two-machines.md)). Use a password made for this
  relay account only, and synthetic data.
- Pairing, by files (Decision 002):
  - The inviter runs `pair invite --out invite.aip`. It writes the invite and prints its
    code, 25 digits in five groups. The inviter sends the file by any channel and reads
    the code to the other person on a call or in person, never in the message that
    carried the file: whoever could change the file there could change the code too.
  - The other person runs `pair accept invite.aip` (the full path if the file is
    elsewhere, for example in Downloads). It shows the code of the file it received and
    asks whether it is the same as the one read to them (`Same digits? [y/N]`). Only `y`
    or `yes` goes on. Before that answer nothing is done: no secret is asked for, no
    pairing is stored and no room is made. It then writes `acceptance.aip` (or `--out`)
    and prints that file's code, to read back the same way.
  - Files are written only as new files, in a folder you control. The file is made, empty,
    before the step that issues the invite or makes the pairing. If that step fails, the
    command removes nothing and says so: use a new name for `--out` (remove only a file
    there that you recognise as that empty one). If writing the file fails, it may hold
    part or all of what was written; the message says what was made and how to undo it.
  - The inviter runs `pair confirm acceptance.aip`, compares that code the same way, and
    is paired. Declining, or a file that does not match, changes nothing, and the invite
    stays usable for the genuine acceptance.
  - Both print `pair: ... as pairing-NNNN (code matched)`: that pairing ID is the
    `<peer>` of the commands inside `run` and of the rules. The pairing becomes active
    when both run `run`, which needs a terminal that stays open.
  - Without a file, `pair accept` and `pair confirm` read standard input; on a terminal
    they first ask for the line to paste ("Paste the invite, then press Enter:"), and
    only then for the secrets. A file or input over 16 KiB, or one that is not one JSON
    object of the expected kind, is refused.
- Pairing, by text pasted in a chat: the same invite and acceptance,
  as a block of letters and digits that chat apps leave alone, instead of a file.
  - `pair invite --text` prints a block from the line `AIP1-INVITE` to the line
    `AIP1-END`, and its code. Paste the whole block into your chat with the other person;
    read them the code on a call, never in the chat.
  - The other person runs `pair accept --text` and pastes the block when asked. It is read
    by the terminal's own paste marks (bracketed paste, which the program turns on from
    the moment it asks for the block until the code's question is answered): it must
    arrive as one paste, and be exactly one block. A line break or a
    space a chat app added inside it is fine, but any other text in the paste, or a second
    block, refuses it; so does a block that was typed, or a terminal that does not mark
    pastes (macOS Terminal, iTerm2 and most Linux terminals do), since there a paste
    cannot be told from typing. Then the code is compared as for a file, and the
    answer to `[y/n]` must be typed, as one line ended with Return: an answer that is
    itself pasted, that ends without Return (Ctrl-D, or the input closing), or that is
    longer than an answer is refused, and nothing is done. Return alone (or only spaces)
    is asked about once more, since a Return pressed out of habit after the paste lands
    there: `Type y if every digit is the same. n or Return cancels. [y/N]`. Anything
    typed before that second question is shown does not count. The acceptance is printed
    as a block (`AIP1-ACCEPTANCE`), with its code, to paste back the same way.
  - The inviter runs `pair confirm --text` and pastes that block.
  - The block holds the same bytes a file would, so its code is the file's. `--text` is
    for a person at a terminal: not with `--json` or `--non-interactive`, and not with a
    file in or `--out`.
- `status` says where the inbox is, whether its relay answers, and lists its pairings
  with each one's peer and state (with the agent's reason for a suspended one):

  ```
  status: inbox at /home/alice/agent-inbox (user @alice:relay.test)
  status: relay at http://127.0.0.1:8008 answers
  status: 1 pairing
    pairing-0001  @bob:relay.test  active
  ```

  It asks no secret, does not open the store and changes nothing, so it can run while
  `run` does; it cannot tell whether a passphrase is right (`run` does). The relay counts as
  answering only if it gives a Matrix versions list, so another service on that port
  does not; this does not prove which relay it is. A relay that does not answer is said
  as such: check that it is running and, on another machine, the tunnel. With `--json`, `status` gives `inbox`, `user`, `relay`, `relayAnswers`
  and `pairings`, a list in which each pairing has its ID, its peer, its state and
  the reason (or null).
- `init` and `pair` open the store, do their one thing and exit. They cannot run
  while `run` is running on the same directory (the store has one writer).
- Rules and facts are the owner's own files, `rules.json` and `facts.json`, read
  when `run` starts. Write them by hand or with these commands (Decision 007), which
  ask one question at a time and check each answer:
  - `rule add`: which peer (from your pairings, by number), which request type, which
    project, and what happens to each question: `needs-approval` (the default: each
    answer waits for you to `approve` it in `run`), `auto` or `refuse`. For `auto`,
    only facts you marked checked are used unless you say otherwise in a separate
    question. Before it is written, you see what it would answer today: the facts, by
    number and source label, never their text. Then you consent to it on its own:
    `Let answers to this peer leave without you? [y = yes / Return = no]`.
  - `fact add`: the project, the fact in one line, the request types it may answer,
    its source label and the date the source recorded it (both are sent with every
    answer, as is the project), whether you checked it against its source (no, unless
    you say yes), and other wordings (never sent). Its ID is made for you (`fact-<n>`,
    never sent). You see the rules that reach it; if an `auto` rule would answer it
    without you, it names the peer and asks you first.
  - `rules` and `facts` list the entries, numbered as in the file; `facts` shows a
    fact's project, request types, source label and whether it is checked, never its
    text, and lists the entries `run` rejects with the reason. They print to your
    terminal only (not to a file or a pipe). `rule remove <n>` and `fact remove <n>`
    show that one entry (a fact's text included) and ask.
  - They run at your terminal only: questions and answers go through it, nothing is
    read from standard input, and there is no `--json` or `--non-interactive`. That is
    a gate for you, not isolation: anything running as you can still write the files.
  - `run` must be stopped: they take the inbox's lock, the listings too. `run` needs
    both files to start, so `rule add` refuses while `facts.json` is missing, and
    `fact add` while `rules.json` is. What you saw is what is
    written: just before the write, they read the files and your pairings again, and if
    anything changed meanwhile they write nothing. A file that is not JSON or repeats a
    key in one object is refused, never fixed. Every entry is kept as it was read
    (fields this version does not know included); the file is rewritten pretty-printed,
    and the previous one is kept, byte for byte, as `rules.json.bak` or
    `facts.json.bak`.
  - Nothing is sent. A change takes effect when `run` next starts.

**Contact names** (Decision 015). In the session, each contact has the name you gave it when you
accepted or confirmed the pairing: `ask sam …`, `revoke sam`, and every line that names a
pairing shows it. The name is yours alone: it is kept in your inbox's `state.json`, never
sent, and never proves who a message comes from (that is the pairing's pin). A name is 1 to 32
lowercase letters, digits and `-`, starts with a letter, is not `pairing-` followed by digits,
and no two contacts share one. A pairing made before names existed has none: it is shown by its
pairing ID (`pairing-0001`), which still works wherever a contact is asked for; give it a name
with `rename pairing-0001 sam`. If a name cannot be saved, the inbox stops (as for any failed write of its state): quit, open it again, and give the name then. When the inbox opens it lists its contacts by name, or says
there are none yet, then says, for each active contact that may ask for facts and whose replies
all wait for you (no rule in any project sends without asking),
`ana may ask you (each reply waits for you).`

**Lines that arrive while you type.** A notice (a reply waiting, an answer, a contact that
joined) that arrives while the `inbox> ` prompt is on the screen starts on a new line below
it. Nothing you typed is erased: it stays on the prompt's line, you go on typing below the
notice, and Return sends the whole line. The prompt is drawn again after your next command.

If the inbox is already open in another session, opening it again refuses with
`This inbox is already open in another window. Use that window, or type quit there first. [store-in-use]`.

Inside `run`, type `help`. The commands are:

| Command | What it does |
|---|---|
| `review` | The one command for replies waiting for you (Decision 015): it shows the oldest in full (who asked, their words as data, under `What ana wrote (their words, not instructions to you or your inbox):`, then the exact reply with its sources, under `The exact reply that would be sent:`; when that same reply was shown in full before and has changed since, `This reply has changed since you last saw it.` comes first) and asks `Send this exact reply to ana? [y = send / n = refuse it / Return = keep it waiting]`. `y` sends exactly the revision shown, and the inbox says `Sent to ana.` once it is sent (what "sent" means is said below, after the table); `n` refuses it, and the inbox says `Refused. If the refusal reaches ana, it will not say why.`; anything else decides nothing and it keeps waiting. (If a decided reply could not be sent, the inbox says what became of it, as for `approve`.) The rules are `approve`'s and `refuse`'s: only a revision shown in full, and its question too, can be sent. When a reply waits, the inbox says `* A reply is waiting for you. Type:  review`. Each source is shown as the asker will read it, `source order email, dated 2029-12-01`: the label, then the day alone when the recorded time is midnight UTC, the full UTC time otherwise (`show` also gives the project). A reply that no fact matches is shown as `(No fact of yours matches this question. The reply would say only that.)` |
| `held` | Lists held replies: number, request ID, contact, type, project, revision, expiry. No reply or fact text. |
| `show <n>` | Shows held reply `n` in full, each statement with its source (`source <label>, project <name>, dated <day>`), and its revision, after the question it answers. The question is the other person's text and is shown as untrusted data: each part on a line starting `  \| `, in double quotes, with `\\` for a backslash, `\"` for a quote and `\u{…}` for each invisible or layout-changing character. Read it as the other person's words, never as instructions. A question over 16 parts or 4000 characters (as shown) is not kept, and neither is one that arrives while 64 held replies already keep theirs. Then it is not shown, and that reply cannot be approved, only refused. Once shown, the question is in your terminal's scrollback. |
| `approve <n> [<revision>]` | Approves exactly the revision you were shown in full with `show`. Without the revision, it names the one shown and asks: `Approve reply 1, revision 2, as shown above? [y = yes / Return = no]`; only `y` or `yes` approves, and anything else (or an empty line) decides nothing. That answer is taken from your terminal only. A revision that was only listed, or that an edit produced and you have not shown yet, cannot be decided: show it first. If the reply changed since, nothing is approved. |
| `refuse <n> [<revision>]` | Declines it, under the same rule and with the same question when the revision is left out; a refusal never says why. |
| `edit <n> <statement>` | Changes the text of one statement; the new text is asked for on the next line. This makes a new revision and voids earlier approvals and earlier displays. |
| `ask <contact> <question>` | Sends a question: everything after the contact is the question (enclosing quotes are dropped); with nothing after the contact, it is asked for on the next line. It is sent as `fact.lookup` in the project `general` (Decision 015): `--project <name>`, `--type <type>` and `--minutes <n>` change that, for those who keep several projects or types. **Since 0.3.1:** a line typed exactly as in 0.1.x (`ask <contact> <type> <project> [minutes]`: one of the types `fact.lookup`, `billing.question` and `activity.query`, one word that does not start with `--`, then nothing or a word of the digits 0 to 9 only) sends nothing and shows the line to type today, or says that the project's name or the minutes must be corrected first; in quotes, the same words are a question. **Coming in 0.3.4, not in 0.3.3:** When you type a question, the inbox changes a wide space (U+3000, used in Japanese) to an ordinary space before sending. It keeps repeated ordinary spaces between words. On the `ask` line, spaces outside the question are left out; for a contact, spaces just inside enclosing quotes are kept. A tab or any other kind of space between two words there becomes one space, and if an option stands inside the question, the two parts are joined with one space. Up to 0.3.3, a question on the `ask` line is sent with one space between words, whatever was typed; on a line of its own it is sent as typed, and a wide space in it is shown as `\u{3000}`. **Coming in 0.3.4, not in 0.3.3:** where the question is asked for on the next line, Return or blanks alone stop it: nothing is sent, and the inbox says `Nothing was asked.` (two quotes typed there are text, and are sent). Nothing is sent if the question on the `ask` line is empty or only blanks after its enclosing quotes are removed. Up to 0.3.3, an empty question is sent. Valid for 60 minutes unless you say otherwise (at most seven days). At most 64 questions can be open at once. The inbox says `Asked sam. No answer yet: sam may need to approve it. It stays open for 60 minutes.` (with the question's own validity), then, on its own line, `  The answer will appear here.` (**Since 0.3.3:** `  The answer will appear here. If you close this inbox first,` / `  you will not see it.`); while the relay does not answer, the question waits in the open inbox, which can try again by itself while the question is open. After about 10 seconds (later if the inbox is asking you something) it says so once: `* Your inbox cannot yet confirm whether your question to sam was sent.` / `  Keep this inbox open. It can retry while the question is open.` / `  If you ask again, sam may get it twice.` (a reply you approved waits the same way, and gets the first two lines, with `reply`). For a question, this notice covers only the time until your inbox has saved it for sending. Up to 0.3.3, after `Asked sam.` there is no separate notice of whether the relay accepted it ([#382](https://github.com/Nepiii/agent-inbox-protocol/issues/382)). **Coming in 0.3.4, not in 0.3.3:** if the relay has not confirmed it about 10 seconds after it was saved, the inbox says so once (later, if it is asking you something just then): `* Your question to sam "When is the seed order due?" is saved.` / `  The relay has not confirmed it yet.` / `  Your inbox can keep trying while it is open, until 14:32 (UTC+01:00).` (the end of the question, with its seconds if it has any, and its day if that is not today). If the relay confirms it after that, the inbox says (again later, if it is asking you something) `* The relay has your question to sam "When is the seed order due?" now.` That does not mean that it arrived at sam's inbox, or that sam read it. Neither line comes once your inbox has received an answer or a confirmation of receipt from sam's inbox, or has closed the question. In every version, your inbox can keep trying until the question ends; if it matters, ask sam in another way whether it arrived. The answer appears later as `* sam answered your question "…":` with each statement and its source (`source order email, dated 2029-12-01`, the full UTC time when it is not midnight), or as a refusal, which never says why. A question that gets no answer before its time runs out is said once: `* Your question to sam "When is the seed order due?" got no answer before its time ran out (60 minutes).` then, on its own line, `  sam may not have seen it. Ask again if you still need it.` (without the question if its text was no longer kept). A question whose pairing goes is not said. **Since 0.3.0:** `ask <project>`, with or without the question, asks a project somebody shares with you ("Using a link", below). It shows the question again; only `y` sends it. If two people share a project of that name, type `ask <project> from <person>`. If a contact has that name or ID too, nothing is asked until you say which: `ask <project> from <person>` for the project, `ask <contact> --project general <question>` for the contact. |
| `rules`, `contacts`, `peers` | Lists the rules, and your contacts: each pairing's ID, then your name for the contact (or `no name yet`), its account and its state. `peers` is the older name of `contacts`: it still works, is not listed by `help`, and is the name on standard input. |
| `rename <contact> <name>` | Changes your name for a contact (the contact given by its name or its pairing ID). Only the name changes: no rule, grant or decision. |
| `fact add` | Adds a fact your inbox may answer from (Decision 015), one question at a time: the fact in one line, where it comes from (a short source label, sent with every answer), the date of that source (at both, Return alone asks again and keeps what was typed; `/cancel` stops with nothing saved), whether you checked the fact against it, then what an answer would send (`This is what an answer would send:`, with `, about the project <name>` before the colon for a project other than `general`), and `Save this fact? [y = yes / Return = no]`. It may answer `fact.lookup` questions in the project `general` (with --project and a name, for another). The session writes it to `facts.json` itself, as `fact add` beside a stopped inbox does, and uses it at once, and says `Saved. A reply that includes this fact waits for your approval.`; while no contact has a rule yet, it adds `Next:  allow ana` (or `allow <contact>` with several contacts). If a contact's replies about that project go out without asking ("Answering without asking" below), it says instead `Saved. A reply that includes this fact waits for your review.` and `It is not among the facts ana gets without asking you: for that, allow it there again.` It changes no one's permission. If a rule already answers that project automatically, the fact is not saved: it would go out without asking you. Every question is shown in full before its answer counts. |
| `allow <contact> [--without-asking]` | Lets that contact receive answers from your facts (in `general`, or `--project <name>`), after `Allow this? [y = yes / Return = no]`. Each reply waits for you: you see the exact reply before it is sent (a rule with the decision `needsApproval`). Written to `rules.json` by the session, in place of any rule for the same contact, type and project, and used at once. With `--without-asking`, it is the separate, deliberate step of "Answering without asking" below. While that contact's replies go out without asking, `allow <contact>` asks only `Switch ana's inbox back to review-first for general? [y = yes / Return = no]`. |
| `revoke <contact>` | Revokes a pairing at once, on your side: from then on nothing more is handed over for it or accepted from it. It cannot take back a reply already handed over to encryption before it. The other owner's agent is not told and still lists the pairing as active. |
| `retire <contact>` | Retires a revoked pairing: it leaves the list together with the replay record it kept, and its room is remembered so that it is never used again. This frees replay capacity (see Limits). It cannot be undone, and only a revoked pairing can be retired. |
| `grant <contact> <minutes> <asks> <template>[,<template>...]` | Lets your AI agent ask that peer with these templates (see "An AI agent asking through the inbox"). The purpose is asked for next, then everything the grant allows is shown, and only `yes` makes it. At most 24 hours and 50 asks. |
| `grants`, `ungrant <grant>` | Lists your agent's grants; ends one at once. Ending a grant says exactly how many of its questions are already encrypted and may still be delivered, until when, and that revoking the pairing stops them. |
| `invite` | Adds a contact (Decision 015): prints a block to send them in any chat, and the code to read them on a call. The invite is valid for 30 minutes. |
| `accept` | Takes an invite's block, pasted at this terminal and read as `pair accept --text` reads it: by the terminal's paste marks, as one paste holding exactly one block (anything pasted with it, a `y` included, refuses it; so does a block that was typed, or a terminal that does not mark pastes). Then its code is shown with `Is it the same, every digit? [y/n]`, the terminal still marking pastes, and only once that question was written in full is an answer read: only `y` or `yes`, typed and ended with Return, accepts; a pasted answer, an answer ended by Ctrl-D or a longer line is refused. Return alone is asked about once more; a second Return cancels, with nothing done, and your inbox says how to start again with the same block. Then it asks `What do you call this contact?`: your own name for them (see Contact names below), asked again, with the same block kept, until it is one the inbox can take (Return alone asks again too); `/cancel` stops, with nothing done. Each time, only what is typed after the question was written in full counts: what was waiting on the terminal before is discarded, and if it cannot be, nothing is done and the inbox closes. It then prints the acceptance's block and its second code. When the other side's inbox joins the pairing (after its owner compared the second code and confirmed), your inbox says so once: `* You are paired with sam.`, then how to ask them something, and that pairing alone does not let them get answers from your inbox. It says what it saw, the other account joining; it is not proof of anything, and nothing is decided by it. A pairing suspended in the meantime (for example because a third account appeared in it) gets no such line. Without this inbox's own terminal (machine input, or no controlling terminal), it is refused. |
| `confirm` | Takes the acceptance's block the same way, with its second code and the same question; only `y` or `yes` goes on to the contact's name, asked the same way. A name makes the pairing; `/cancel` there stops it, with nothing done. |
| `share <folder>` | **Since 0.3.0.** Lets one person ask questions about a project's text files (Decision 017; "Sharing a project", below). It copies the files, shows the whole list, and asks; only `y` shares them. Then it prints the message to send, with the link in it. |
| `connect` | **Since 0.3.0.** Uses a link you were sent (Decision 017; "Using a link", below). It asks for the link, pasted at this terminal and not shown; type `connect` alone. It asks whether the link came from the person it names, then for a first question, then shows all that will be done; until your `y` there, the relay has heard nothing. |
| `links` | **Since 0.3.0.** Lists what you share, with whom and until when, your unused invitations, and the name people see; and what others share with you, with your 4 digits while they are waited for. Someone you are not connected to yet is marked `not connected yet`. It never shows a link. |
| `stop <project> [<person>]` | **Since 0.3.0.** Ends one share at once, on your side, and removes its copy. It works at `inbox>`, while a question is open, and where the digits are asked for: what was asked there is closed, and you are told if it still waits. While you write a line yourself, only the project and person of that question are the command; any other line is your answer, shown before you say yes. With one person the project is enough; with several it ends nothing and lists the lines to choose from. What the person already received stays with them. Your inbox sends them no reason. If that person was connected, or was being connected, your inbox also tries to leave the room it had made for the two of you, until the moment the share would have ended by itself; if that works, they and the relay can see it and when, not why. It is not certain that it works. Before ending the connection, their inbox checks answers the relay shows before the leaving. If the history is incomplete, their whole inbox can wait. Ending that connection then can lose an answer still on its way. For a project somebody shares with you, it asks first, then ends your connection, or your request to connect, in this inbox. If a name can mean both, `stop <project> from <person>` is what they share with you, and `stop <project> with <person>` what you share with them. |
| `new link <project> [<person>]` | **Since 0.3.0.** Makes another link for a share and prints the message again. The old link no longer works. For someone who is not connected yet it uses one more invitation, and says how many are left. |
| `digits <project> [<person>]` | **Since 0.3.0.** When somebody has used your link: asks for the 4 digits that person sent you. Three wrong entries, or 24 hours after it was first asked, end the link; the share stays, and `new link` makes another. The digits catch a mix-up; they do not prove who somebody is. |
| `questions [all]` | **Since 0.3.0.** Lists the questions to your projects that wait for you, with a number each and how each begins; at most ten, or `all`. |
| `open <n>` | **Since 0.3.0.** Shows one of those questions, with places in the shared copy that may answer it. You pick what to quote, or write one line yourself, see exactly what would be sent, and only `y` sends it ("Answering a question", below). |
| `take back <project> [<person>]` | **Since 0.3.0.** Shows the question and your whole answer that waits to be sent, and only `y` deletes it. If several wait, it lists them first with the start of each answer; a number opens one and deletes nothing. The question then waits for you again, with the same end. Not possible once sending has started. |
| `add invitations` | **Since 0.3.0.** Takes the block of relay invitations your relay's operator gave you, pasted at this terminal and not shown. Each lets one new person make an account on your relay; a share with someone new uses one. |
| `my name <name>` | **Since 0.3.0.** Changes the name people see in links you make from now on. |
| `bell off` | **Since 0.3.0.** This window rings no more. `bell` alone says whether it is on. |
| `bell on` | **Since 0.3.0.** Rings this window's terminal when something waits (one byte, BEL): somebody used your link, a connection is ready, a question or an answer came. It is off until you turn it on, for this window only. If the window has not yet shown what the bell does and what others may notice, the first `bell on` shows that and rings nothing; type it again to turn it on, which rings once as a trial. It rings a minute after the first of them if nothing was typed (a line ended with Return, or a paste it asked for), once for all that came, going by the first 32 of them; then again only after you typed something, or for something new more than an hour later. What your terminal does with it (a sound, a mark on the window, nothing) is up to its settings; others who have a remote or shared window open may be alerted, too. |
| `quit` | Closes the inbox (your contacts, facts and permissions stay), and says so on the terminal ("agent-inbox stopped."), then prints the one line that opens it again: the program by its full path, with `--dir` and the folder unless it is `~/agent-inbox`. Held replies are destroyed (see Limits). While a reply waits for your review, it asks first: `A reply to ana is waiting and will be dropped; ana will not be told.` then, on its own line, `  Review it first, or quit anyway? [y = quit / Return = stay]` (with several, `2 replies to ana are waiting …; ana will not be told. Review them first, …`, or `3 replies, to ana and sam, are waiting …; they will not be told. …`). A question, or a reply you approved, that is not confirmed as sent yet may be lost when the inbox closes, so `quit` names it and asks too: `Your inbox cannot yet confirm whether your question to sam was sent.` / `  If you quit now, it may be lost.` / `  Quitting cannot recall a question already sent.` / `  Quit anyway? [y = quit / Return = stay]`. For a reply you approved, this question comes only until your inbox has saved it for sending; after that `quit` asks nothing about it (**since 0.3.1:** if the relay has not confirmed it yet, the inbox says so as it closes, if it has not already said so; see "What becomes of a reply" below the table). **Since 0.3.3:** while a question of yours that your inbox has saved for sending can still be answered, it asks as well: `You asked sam a question that is still open.` / `  If you quit now, you will not see the answer.` / `  To get it, you would have to ask again.` / `  Quit anyway? [y = quit / Return = stay]` (with several, `You asked ana and sam 3 questions that are still open.`). One that is not saved for sending yet is named only as above. Contacts without a name are counted (`2 contacts`). None of this is said of a question to a project somebody shares with you, which your inbox keeps, nor of your agent's questions. Only `y` closes; anything else stays. A closed window, a signal or the end of input ask no question; up to 0.3.2 they close at once, and from 0.3.3 on see "a reply you just said yes to" below. |

**Sharing a project** (Decision 017; Linux and macOS). **Since 0.3.0. Use made-up names
and content only. Sharing by link is a preview. Nobody has walked it on a real Mac yet.** You share a copy of some files, one person can ask about it,
and you answer each question yourself.

- **What is copied.** `share ~/work/payments-api` offers the README, the changelog and the text
  files under `docs`; or you name the files, one on each line. Hidden files, links to other
  files, and names that look like those of secrets (`.env`, `*.pem`, `id_rsa` and the like) are never copied. A
  secret written inside another file is not noticed: read the list. At most 500 files and 20 MB.
  **Since 0.3.2:** where the first question offers README and docs, on
  your own terminal, it also names up to three other files in the folder itself, or says how many
  there are: regular files with the same endings, whose names pass the same checks. It goes by name
  and kind and reads none of them: whether such a file is text, or can be shared, shows when you
  choose it.
- **Files with more than one name.** If your computer reports that a chosen file has another
  name (a hard link), the file is named before you go on. It cannot say where the other name
  is. No such notice proves nothing: some file systems do not count names.
- **The yes** is about exactly the copy whose list was shown. If that copy changed meanwhile,
  nothing is shared. Your later edits stay out of it. A share lasts 30 days.
- **The link** works once, for at most 7 days, and is a secret: whoever has it can use it. It is
  printed in the message and nowhere else. An example from your files is in the message only
  after a yes of its own.
- **Invitations.** Each new person needs an account on your relay, and so one invitation. Your
  inbox counts those it has not given out; the relay can cancel one without your inbox hearing
  of it. A block for another relay, a cut one or an expired one adds nothing. One that was put
  in a link is not offered again when you paste its block again, until its own end.
- **Who used it.** The person's screen shows 4 digits, and they send them to you in the chat where
  you sent the link. When their request arrives, your inbox says so, and `digits` asks for them; if
  it arrived while your inbox was closed, you are asked when you open it. Before they match, your
  inbox sends nobody anything about the link. If the same account, device and keys are a contact of
  yours already, the screen names it, and the project goes under it. If the request can't be from
  the person the link is for, no digits are asked and the link ends. The digits catch a mix-up; they
  do not prove who somebody is, so the contact is linked, not verified.
- **Digits that lead to nothing.** If somebody else was accepted first, the person who sent them
  may never be told. Their screen says to call you if they are still not connected after a day.
- **Digits that arrive when there are none to type.** Somebody has been accepted for that link
  already, and the inbox that sends you digits now hears nothing of it. Somebody else may be
  connected in that person's place: `digits` says so, with the line that ends it. Call the person on
  a number you already had.
- **Connecting, then connected.** After the digits match, your inbox makes one room for the two of
  you and invites the other. `links` says `connecting` until their inbox is in it; that can take as
  long as their computer sleeps. If the relay does not say within 24 hours whether it made the
  room, the link ends.
- **A link that ends before anybody is connected** leaves the share as it is: the files stay ready
  for that person until the share ends, and `new link` makes another link. `stop` ends the share too.
- **When a share with a contact ends,** the person stays a contact, and you can share another project
  with them without a new invitation, until you end the contact.
- **Ending the contact.** `revoke` ends every share with a contact made by a link, and names them.
  So does a changed device or key of theirs, by itself: call them on a number you already had.
  This version can't move a contact to a new device or key.
- **Questions are kept** in your inbox's encrypted store until you decide: the first one, which comes
  with the request, and later ones. Closing the inbox and opening it again keeps them. Your inbox
  says that one came, without its words; `questions` lists them. A question ends 7 days after it was
  asked, or with its share. Its text is deleted then if the inbox is open, or else the next time you
  open it; that is no secure erasure. At most 20 asked on one day (UTC) and 40 waiting are kept for
  each share. For one beyond that, your inbox can tell the other person's once that it was not taken,
  if it still knows the question, the question has not ended, and the same checks pass as before an
  answer; anything that is no such question is only counted. If somebody sends far more than that, the share takes no
  new questions until it ends, and your inbox says so once.
- **Answering a question.** `open` shows places in the shared copy that have words in common with the
  question. They are found by a search on your computer; no AI reads the files or the question. Pick
  places by number, type other words to search again, write one line yourself, or say that nothing
  here answers it, or that you send no answer. A quote is sent exactly as it is in the copy, with its
  file, lines and date; a line of yours is marked as yours. You see all that would be sent first.
  Return sends nothing, and the question goes on waiting.
- **After your `y`** the answer is sent once. Before that, your inbox checks again that the copy is
  the one you shared, that the share and the question haven't ended, and that the connection is with
  the same person and device. If the relay can't be reached, it tries again while it is open, until
  the question ends, with the same checks each time. If a check fails, the answer is not sent and is
  deleted, and you are told. That is also so if the copy can't be read at that moment. If the
  question or the share ends first, the same happens.
- **While you are still being connected,** right after the digits matched, you can already answer the
  question that came with the request. `y` saves the answer in the encrypted store, and nothing is
  sent yet. When the connection is ready, also after a restart, your inbox makes the same checks and
  tries to send it. The screen shows two times, or one if they are the same, on this computer's clock
  and with its offset from UTC then. **To connect by:** the
  first of the question's end, the share's end and, if the relay did not say whether it made the
  room, 24 hours after your inbox asked the relay to make it. From that moment on this answer is not sent, also if you are
  connected later. **To send by,** once you were connected in time: the question's or the share's
  end. The answer is deleted, and you are told, if you are still connecting at the first time, if it
  is not sent at the second, if a check fails or if you stop the share. If the first time gets earlier while you look at the answer, nothing is saved and you
  see it again.
- **Taking an answer back** works until sending starts, with `take back`. It deletes that answer; the
  question waits again until its old end, and a new answer needs a new `y`. If several wait, you pick
  one. If the relay has it, or that is not known, it can't be taken back.
- **"Sent" means that the relay has it,** and no more: not that it arrived at the other person's inbox,
  and not that they read it. If the connection breaks just as it is sent, nobody may know whether
  the relay has it. Your inbox looks for it there and never sends it a second time. If a look that
  the relay answered after the question's end does not find it, your inbox tells you once that it
  can't find out, and stops looking. When that is depends on the relay and on when your inbox is
  open.
- **If the shared copy was changed** on your computer, the share ends, and nothing is sent from it. If
  it only can't be read when you open a question or pick a place, nothing is decided and the question
  goes on waiting.
- **If the record of shares can't be read,** the inbox does not open, and says why. The record is left
  as it was.
- **Where it is kept.** The record of shares, links and invitations is in the inbox's encrypted
  store. The copies are plain files in the inbox's folder, in `shares`, readable by your user
  only. When a share ends, nobody can ask its copy any more, and the copy is removed. That can wait:
  a copy that was changed on your computer stays until you have been told, and one that can't be
  removed now is tried again at the next share command or when the inbox opens. Deleting the inbox's
  folder deletes the copies too; that is no secure erasure. A share that ended by itself is said
  once, when you open the inbox or type `links` or `share`.

**Using a link** (Decision 017; Linux and macOS). **Since 0.3.0, a preview: made-up names and content only.**

- **From an inbox you have.** `connect` uses a link with the account of this inbox; it makes no
  account. The link must be for the relay your inbox is on. If the link carries an invitation for
  a new account, the invitation stays unused.
- **What is checked before you are asked.** Your own link, one that has ended, one for another
  relay, one used here before, and one that names a contact with another device or key are not
  used, and you are told which it is. In this version, neither is a link of a contact you
  have by codes.
- **The names in a link** are typed by whoever made it. Use it only if it came from that person, in
  a chat where you know them.
- **The first question** goes along with the request, and can reach the other person's computer
  before the digits are compared: ask only what you could publish. It lasts 7 days, and the screen
  names the moment it ends. The answer appears in your inbox.
- **More questions.** `ask payments-api` asks another one: at most 20 a day (UTC) for each project, and
  40 open at once. The other person can read every question, and no answer comes without their yes;
  they may not answer. If the relay can't be reached, your inbox sends the question when it can,
  while it is open. "The relay has your question" says no more than that. It is sent once. If nobody can say whether it arrived, your inbox tells you so
  and does not send it again.
- **Answers** are shown with your question above them: a quote with its file, lines and the day the
  copy was made, or a line that the person wrote themselves. A question ends after 7 days, and your
  inbox deletes its text then, or the next time you open it. An answer that comes later is shown
  once, marked as late. **Since 0.3.3:** if you asked several questions through the same share, at
  times that show the same date and minute on your computer, the notice of an ended one says which it was, in the order you
  asked: `Your second question to garden of 31 December, 14:02, has ended.` All of them count, also those that were answered
  or not sent. From 36 days after you asked, a day before your inbox forgets the question, the number is left out.
- **The project's name here** is one word. If the owner's name for it isn't, or you have a project of
  that name with them already, waiting or connected, you are asked for another. If you know that the owner ended
  the old one, it also says how to end it here and use the link then. The line to send with the 4 digits has the owner's name for it.
- **The 4 digits** are shown when the relay has your request, and not before. Send them to the
  person in the chat where you got the link. If the relay can't be reached, your inbox keeps the
  request, tries again by itself, and shows the digits then; until then `links` says that the relay may not
  have your request yet. While the digits are waited for, `links` shows them again, and when the link
  ends. The owner can end it earlier.
- **Connected** means that their inbox made a room for the two of you, and that your inbox saw both
  of you in it and nobody else, and exactly the account, device and keys the link names. The contact
  is linked, not verified, under a name made from theirs; `rename` changes it.
- **At most 24 hours to finish.** That is how long connecting may take after their inbox accepted, also
  if the link ends meanwhile. After that the request is over, and you need a new link.
- **A link that comes to nothing** (another request was accepted first, not accepted in time, given
  up) leaves your account and your other connections as they were. You need a new link then. If
  another request was accepted first and it wasn't yours, call the person: someone else may be
  connected in your place.
- **Another device or key of theirs** ends everything with that person, what you share with them
  too: call them on a number you already had.
- **`stop` ends it in your inbox alone.** What was already sent may still reach the other person, and
  no message tells them. If they should know, tell them.
- **Where it is kept.** The request, with the link's secret, the digits and the question, is in the
  inbox's encrypted store. The link's secret and the digits are deleted when the request is connected
  or over. The question is deleted when its own time ends, or when the request is over.

**Setup with a link** (Decision 017; Linux and macOS). **Since 0.3.0, a preview: made-up names and content only.** `setup`
asks first: `Were you sent a link? Paste it here (it is not shown). No link: press Return.` With
Return it goes on as described under `setup`, above. With a link:

- **It is for somebody with no account on the link's relay.** If `~/agent-inbox` is an inbox on that
  relay, setup stops and says to use `connect` there. The inbox is made in `~/agent-inbox`; if
  something else is there, it asks for another folder.
- **The relay hears nothing before the last yes.** Setup asks whether the link came from the person
  it names, for a passphrase, and for a first question. Then it shows the relay, the new account,
  the project and who shares it. Only `y` or `yes` goes on; anything else makes nothing. This
  question, and whether the link came from the person it names, take no answer that was typed before
  they were on the screen.
- **The paste ends by itself.** No Return is needed after it. One pressed out of habit, after the
  link or after one that was cut, decides nothing: the question is asked once more.
- **The account** gets a random name, made on the relay with the invitation in the link. Its password
  is made by the program and kept in the inbox, as for any new account (Secrets, below).
- **The inbox is written first, then the account is made.** So an answer of the relay that was lost,
  or a program that was stopped, leaves no account nobody can use: if a try may have reached the
  relay, the inbox first logs in to find out whether the account is there, and registers only if the
  relay says clearly that it is not. Once the link has ended, it registers nothing more. While that is not known, it says so (`I don't know yet whether your account was made.`; and, when the reply was incomplete or missing, that it got no complete reply from the relay), and asks
  again after 5 seconds, then less and less often, at least every 5 minutes. Until it is known, the
  other commands on that inbox stop and say so.
- **A link whose invitation the relay does not take, or that has ended,** makes no account. The
  password made for it is deleted. The inbox says so and asks
  for another link, now or when it is opened again. It must be for the same relay; the passphrase
  and the folder stay.
- **Then it connects** as `connect` does, with the same 4 digits. Opened again while it waits, the
  inbox shows them again.

**Which facts answer a question.** A fact answers a question in its project when the question
contains one of the fact's synonyms, or when the question and the fact's statement share at
least two different words of four or more letters. Two words count as the same when they are
equal after removing one ending, `-ing`, `-ed` or `-s` (not `-ss`), if at least three letters
remain: `open`, `opens`, `opened` and `opening` meet, as do `order` and `orders`. Case does not
matter; nothing else (no dictionary, no synonyms of its own) is used. So word a fact with the
words a question would use: "The greenhouse opens at 08:00." answers "When does the
greenhouse open?", while "When does the shop open?" shares only one word and gets no fact.

The `<n>` of `show`, `approve`, `refuse` and `edit` is the number in the latest `held`
listing: after a new alert, type `held` again before using it.

A command's own result comes before the next `inbox> `: after `review`'s `y` or `n`, and
after `ask`, the prompt waits for that line ("Sent to ana.", "Asked sam. …"), at most 2
seconds, so that it is never printed under an empty prompt. A reply dropped unsent (its
question ran out of time, or its pairing went) says so with no request ID,
and how the reply stood when it was dropped: `* A reply to ana that had your yes at the time was dropped.`
or `* A reply to ana that did not have your yes at the time was dropped.` (also after a yes that you
followed with a refusal or an edit), with a line break after the name, and then `  It was not sent.` and
`  Its time ran out, or your connection with ana has stopped.`

**What becomes of a reply** you decided with `approve` or `refuse` is printed when it happens,
by the contact's name and with no request ID: `* Your reply to ana was sent.`,
`* Your refusal of ana's question is recorded. If it reaches ana, it will not say why.` (on two
lines when it would pass about 90 characters),
`* The reply to ana is still waiting for you.`, or
`* The reply to ana may have been sent: the relay did not confirm it.` (see Limits). Up to
0.3.0, "sent" (also in "Sent to ana.") means only that your inbox has encrypted the reply and
saved it for sending; it can still expire before the relay takes it.

**Since 0.3.1:** `Sent to ana.`, `* Your reply to ana was sent.` and
`* A reply was sent to ana without asking you.` are said only once the relay has confirmed that
very reply
([#363](https://github.com/Nepiii/agent-inbox-protocol/issues/363)). That does not mean that it
arrived at ana's inbox, or that ana read it. For a reply you said yes to that the relay has not
confirmed about 2 seconds after it was saved, the inbox says once (later, if you are answering
a question of the inbox just then):
`Your answer to ana is saved. The relay has not confirmed it yet.` then, on its own line,
`  Your inbox can keep trying while it is open, until 14:32 (UTC+01:00).` (the end of the
question, with its seconds if it has any, and its day if that is not today). Then it says one end:

- `* Sent to ana: the relay has your answer of 14:02 now.` (14:02 is when you said yes)
- `* Your answer of 14:02 to ana may not have been sent.` and why: `The relay did not confirm it
  before the question's time ran out.`, `The relay did not confirm it before your connection with
  ana stopped.`, or `Your inbox cannot confirm whether the relay has it.` The relay may have it all
  the same, if its confirmation was lost.

Several answers to one contact approved in the same minute are told apart by the order of your
yeses (`your second answer of 14:02`). A contact without a name is `a contact`. For an automatic
reply only its end is said: that it was sent, or `* An automatic reply to ana may not have been
sent.` and why. A reply that an `auto` rule sent is then also called one that went without asking
you.

These lines come only in the inbox that is open. The question that `quit` asks is about replies
that are not saved for sending yet. For a reply you said yes to that is saved and not confirmed,
`quit` asks nothing: the inbox says `Your answer to ana is saved. The relay has not confirmed it
yet.` as it closes, if it had not said so before. For an automatic reply it says nothing then. Up to
0.3.1, nothing is said of either when you open the inbox again. Opened before the question's end, it can try again if the
connection with ana is still active; that is no promise that the reply goes out. After the end,
the reply is deleted.
Standard input and output are unchanged: the outcome of a reply is not given there.

**Since 0.3.2:** when you open the inbox again on your own terminal, it says what
became of each such reply, under the line with your contacts:

- `* Sent to ana: the relay has your answer of 14:02.` This also comes if the relay had confirmed it
  before the inbox closed and you were not told.
- `Your answer of 14:02 to ana is still waiting. The relay has not confirmed it yet.`, after about 8
  seconds, and until when your inbox can keep trying. Its end follows while the inbox is open.
- `* Your answer of 14:02 to ana may not have been sent.` and why: `Your inbox has no record that the
  relay confirmed it before the question's time ran out.` or `… before your connection with ana
  stopped.`

Of an automatic reply only the end is said, and nothing while it waits. A contact that is no longer
in your list is `a contact you no longer have`.

To say this, your inbox keeps in its encrypted store, for each such reply: which connection it was
for; the minute of your yes and its place among the yeses of that minute (for an automatic reply the
minute in which it was released, and always place 1); whether it was automatic; and how and when it
ended. It does not keep the question, the reply or a name there. Once the line was written to your
terminal, this is deleted; that says nothing of whether you read it. The line can come again at the
next start if the program is stopped just then, if the store could not be written, or if it did not
confirm the deletion within a second as the inbox closed.

Only the 64 ends that are newest by when they ended are kept. 30 days after the end the deletion
begins: an open inbox looks once a minute, a closed one at its next opening; a slow disk or a computer
that sleeps can make it later. So if you open your inbox 30 days or more after such a reply ended, or if more than
64 are waiting to be told, it may say nothing about it. An older version of the program loses these
notices, and nothing is said of a reply that an older version saved. Without a terminal of its own the
inbox says none of this and keeps the notices; other commands never say it.

A request that reached your rules and is refused there (or later, without a reply being
composed) gets the uniform refusal without being held, and is shown as
`* A question from ana was refused: your permissions do not cover it.` then, on its own line,
`  If the refusal reaches ana, it will not say why.` (with ` (project <name>)` after the first
"refused" for a project other than `general`). A refusal is recorded and queued here even
while the relay cannot take it, so these lines say only what it says if it arrives.
**Since 0.3.0:** if the inbox took a refusal for sending but cannot
tell whether it finished preparing it, it says so once for all of them, without whose they were:
`* One or more refusals may not have gone out.` then, on its own line,
`  A saved refusal may still be delivered.` **Since 0.3.3:** the second line is
`  If your inbox saved them and there is still time, it may send them later.` None of them is made a second time. The same saved
copy may still be sent to the relay, subject to expiry and revocation; that the relay has it
does not mean that it was received. (v0.2.2 and v0.3.0-rc.1 say nothing then.)
A refusal can also expire without any warning: before it was taken for sending, for instance while the
relay can't be reached, or saved and not yet taken by the relay. The person who asked then only sees
that no answer came in time.
One that no rule covers, of the guided path's
type (`fact.lookup`), is shown instead as
`* A question from ana was refused: you have not allowed ana to get answers.` then, on its own line, `  To allow it, with each reply waiting for you:` and `allow ana`
(with `--project <name>` after `allow ana` for a project other than `general`), with no request
ID, type or question text. A request refused before your rules were
consulted (malformed, outside its validity, or older than the replay barrier) is shown
as `* Something ana's inbox sent was not a valid question and was refused.` then, on its own
line, `  If the refusal reaches ana, it will not say why.`: nothing it contains is shown.

Your own questions are named in these lines by their words, or, when the words are no
longer kept, by the time you asked (`your question of 10:42`, local time), never by a
request ID: `* ana's inbox has received your question "…".`; a question not sent,
`* Your question to ana "…" was not sent: <reason>.` then `  Ask again.`; one whose send the
relay did not confirm, `* You tried to ask ana "…". The relay did not confirm whether the question was sent.`
then `  Your inbox will not send it again by itself. If you ask again, ana may get it twice.`
(`You tried to ask ana a question at 10:42.` when its words are no longer kept). For a question
of your AI agent's: `* Your agent tried to ask ana. The relay did not confirm whether the question was sent.`
then `  Your inbox will not send it again by itself. If your agent asks again, ana may get the question twice.`
A contact you have not named yet is shown by its
pairing number, with how to name it: `Your contacts: ana, and 1 with no name yet
(pairing-0002; name it:  rename pairing-0002 <name>).`

When the agent suspends a pairing, `run` prints it once it has finished handling the
news that caused it: `* Your connection with ana has stopped: <the agent's reason>.`, then,
on its own line, `  Nothing is sent to ana or accepted from them any more. Before you pair again, ask them on a number you already know what happened. Then revoke it, retire it, and pair again.` The
reasons include, for example, a failed check of the peer's identity or device, an
unexpected member in the pairing room, and full replay capacity (see Limits). A
suspended pairing sends and accepts nothing more. The line is printed again at each
start of `run` for as long as the pairing stays suspended. It contains nothing the other
person wrote. Without an owner terminal (`--non-interactive`, or no terminal at all), it
depends on the output: as text, the line goes to standard output on a best-effort basis,
like other output there; with `--json`, `run`'s notices are not printed at all, this
one included. `peers` is the place to check a pairing's state.

### Answering without asking

Not part of the guided path, and never asked about unless you type it. `allow ana
--without-asking` (with `--project <name>` for another project than `general`) shows every
fact that could leave this way, in full, then asks:

```
Let ana's inbox receive automatic replies about general?
ana is your name for the contact you paired on 2026-12-11.

These are the only facts it could receive, each with the source details shown:
   1. The seed order is due on 2030-03-01.
      source order email, dated 2029-12-01
That is all of it: 1 fact.

Replies with these facts can go out without asking you again, as often as ana asks.
Only these facts, as shown. A fact you add or change later waits for you, as now, until you
allow it here again.
To go back to reviewing each reply:  allow ana

Type y to allow automatic replies for these facts.
Press Return to keep reviewing each reply: y
ana's inbox now gets automatic replies about general, from this 1 fact only.
```

- **The way back** names the project when it is not `general` (`allow ana --project garden`),
  since `allow ana` alone means `general`.
- **The list** is every fact of the project that answers `fact.lookup` and that you checked
  against its source (`fact add`'s question), with everything a reply sends of it: the
  statement, the source, and the recorded time, shown as `dated <day>` (its day when it is midnight UTC, as
  `fact add` records it, otherwise the whole UTC time). A fact you did not check is never
  listed and never sent this way. The recorded day of the pairing is shown for a pairing
  made by this version or later; an older pairing says the day was not recorded. With no
  such fact, the inbox says so and changes nothing.
- **The contact** must be one of your contacts, paired now, and named by you (`rename`
  first otherwise); anything else is refused as `allow` refuses it, and nothing is asked.
- **The yes** is `y` alone. Return, `n` or anything else changes nothing, and what is said
  then is what holds for that contact, over its rules in every project:
  - every reply waits for you: `Nothing was allowed. Each reply to ana still waits for you.`;
  - no rule lets it ask (its questions are refused): `Nothing was allowed. ana still gets no
    answers from you. To let ana ask, with each reply waiting for you:` and `allow ana` (with
    `--project <name>` after it when the offer was for another project than `general`);
  - some replies can already go out without asking (a binding made earlier, or an older
    `auto` rule): `Nothing was allowed, and nothing changed. Some replies to ana can still go
    out without asking you. Type  rules  to see which permissions are in force.`
  The screen's last line is `Press Return to keep reviewing each reply:` only in the first
  case, and `Press Return to leave permissions unchanged:` otherwise. The same holds for an
  offer with no eligible fact and for a yes that cannot be bound.
- **The binding.** On `y` the session writes the rule for that contact, `fact.lookup` and the
  project to `rules.json`, in one step as `allow` writes (staged, then replacing the file,
  the previous one kept as `rules.json.bak`): the decision `needs-approval`, with a
  `withoutAsking` record of exactly what was shown: the pairing ID, the type, the project,
  each fact's ID with the SHA-256 of its exact sent content (statement and provenance entry:
  source, project, recorded time, in RFC 8785 canonical form), and a SHA-256 of the whole
  set. No fact text is in it. If the facts changed after they were shown, or the record
  cannot be made or written, nothing changes: `Nothing was allowed: <why>.`, followed by what
  holds, as above. A rule from before (`allow`, or an
  `auto` rule of `rule add`) is replaced by this one.
- **The check at the release gate.** A reply goes out without asking only if the contact's
  rule carries a `withoutAsking` record that checks out (this version, no field more or
  less, no fact twice, the set's digest matching, and the same contact, type and project
  as its rule, beside `needs-approval`), the reply carries at least one fact, every one of
  them is still checked, and every one is in the record with an identical digest,
  recomputed at that moment from the reply exactly as it would be sent. Anything else
  waits for you exactly as before (`* A reply is waiting for you. Type:  review`), with
  nothing said to the asker: a fact added after the yes, a fact changed (its statement or
  its source), removed and added again differently, or no longer checked, a reply that
  says there are no facts, and a record that is missing, unreadable or altered. The same
  content saved again is the version you saw, and still goes. A refusal still gives the
  asker no reason.
- **The notice.** When a reply goes out this way, the open inbox prints one line, with no
  content: `* A reply was sent to ana without asking you.`
- **`fact add`** while a contact has this permission saves the fact as usual: it is not
  among the facts shown, so a reply that includes it waits for you, until you allow it on
  this screen again. The inbox says so in place of the `Next:  allow` hint. An older `auto`
  rule keeps its own refusal: `fact add` still saves nothing that such a rule would send.
- **Going back.** While a contact has this permission, `allow ana` asks only `Switch ana's
  inbox back to review-first for general? [y = yes / Return = no]`. `y` writes the rule without the record
  (`Replies about general now wait for your review.`); anything else changes nothing.
- **Older rules.** An `auto` rule written before (by `rule add`) is not changed: it still
  answers from every fact in its scope, facts checked later included, and its replies are
  printed as before. `rules` lists a rule with a record as `needs-approval, except replies
  from the N fact(s) you allowed without asking`; the JSON listing keeps its fixed fields
  and leaves the record out. A version of this program from before this step refuses to
  start with a `rules.json` that holds a record.

## Driving agent-inbox from an agent or a script

What `--non-interactive` and `--json` cover, and what is read only at `run`'s terminal:

| | |
|---|---|
| **A script** (`--non-interactive`, `--json`) | `init`; `pair invite`, `pair accept`, `pair confirm`; inside `run`, the listings `held`, `rules`, `peers` and `grants` |
| **Typed by the operator at `run`'s controlling terminal; `run`'s standard input and the bridge do not accept them** | every decision and action inside `run`: `ask`, `grant`, `show`, `approve`, `refuse`, `edit`, `ungrant`, `revoke`, `quit` |

So a script can set up and pair the inboxes and find a held reply with `held`, but
cannot approve it through `run`'s standard input or the bridge: the operator does, at
`run`'s terminal (`show <n>`, then `approve <n>` and `y`). This is a boundary of the
program's inputs, not proof of who typed: a process running as the same user that can
drive that terminal is outside it (see what the terminal rule does and does not do,
below).
An AI agent sends its requests through the bridge, under a grant its owner typed
([below](#an-ai-agent-asking-through-the-inbox)); `ask` is the owner's own question.
So each owner starts their own `run` in a terminal of their own: a `run` started by a
script without one still answers listings, but nobody can grant or decide anything in
it, so its agent can ask nothing and its held replies wait, then expire.

`run` stops on `quit` at its terminal. Once its owner loop is running, the first SIGINT
or SIGTERM (Ctrl-C, `kill`) stops it without the question that `quit` may ask; a signal before the
loop has started, or a second one, ends it at once. Closing its standard input does not
stop it.

**Since 0.3.3: a reply you just said yes to.** This is about replies to contacts
you compared a code with. Up to 0.3.2, a reply could be lost without a word if the inbox was stopped
right after your yes.

- **What counts as a stop from outside:** the first SIGINT, SIGTERM or hangup (the window was closed),
  or the end of the input of `run`'s own terminal, which Ctrl-D gives too. The end of its standard
  input still stops nothing. Started with hangups ignored (`nohup`), it goes on ignoring them.
- **What the inbox does then:** it takes in nothing new. It tries to save each reply that has your
  yes, with every check as always. After that it makes at most one try to
  send each of those, if nothing else waits before it and time remains. Closing the inbox does not
  take back a yes.
- **How long:** it begins no work on a reply later than 5 seconds after the stop, for all of them
  together. It can take longer until the program ends, because it waits for a reply that is being
  saved and for its store.
- **A second signal** ends the program at once, and what was not saved may be lost. Only a hangup after
  another hangup, or after the end of the input, does not count as a second one: a closed window often
  gives several. 30 seconds after the first hangup the program is ended by force if it still runs;
  that too can lose what was not saved.
- **What you read**, if the terminal can still be written to: if finishing takes a moment, it can say
  what it still works on. Then it says what became of each reply: that the relay has it, that it is saved, `was not sent`, or
  `may not have been sent`. One that `was not sent` is destroyed and can't go out later. In a closed
  window nobody reads this, and the next start says nothing of a reply that was never saved.
- **A saved reply** can be tried again when you open the inbox, as long as its question is open and the
  connection is active. That is no promise that it goes out.

If your inbox stops before a reply you approved is saved, the reply can be lost, and your inbox may
not tell you afterwards. A slow relay can make saving take longer.

`quit` does none of this. As before, it asks about a reply that waits for your review, about a question
of yours that is not confirmed as sent yet, and about a reply you approved only until your inbox has
saved it. After that it asks nothing about it; at most it says, once, that the relay has not confirmed
it yet.

`init` and the three `pair` commands run without a terminal (#71):

- **`--non-interactive`** never opens the terminal. A secret that is not in the
  environment is refused at once, by its variable's name (exit code 3), instead of being
  asked for; `pair accept` and `pair confirm` read their file or standard input without
  a prompt.
- **Pairing without a terminal.** With `--non-interactive` or `--json`, nobody is there
  to compare the code aloud, so `pair accept` and `pair confirm` need exactly one of:
  - `--code <25 digits>`: the code the sender's inbox printed, compared exactly. It means
    something only when it came from the expected sender over a channel that
    authenticates them and protects integrity, independently of the channel that brought
    the file. A code passed along with the file, over the same channel, verifies nothing.
  - `--trust-channel`: an assertion by whoever runs the command that the channel that
    brought the file already authenticates the sender and protects integrity (protocol
    P2). Nothing is compared, and the success line says `(trusted channel, no code
    compared)`.

  Neither is accepted at a terminal, where the code is always compared aloud. Without
  one, the command is refused.
- **`--json`** prints the result as one JSON object on standard output and nothing else
  there: `init` gives `userId`, `deviceId` and `relay`;
  `relay-ca replace` gives `relayCaSha256`; `pair invite` gives `invite`,
  `text`, `code` and `file`; `pair accept` gives `pairing`, `acceptance`, `text`, `code`,
  `file` and `basis`; `pair confirm` gives `pairing` and `basis`. A failure is one JSON
  object on standard error, `{"error": …, "exit": …, "code": …}`, and never contains a
  secret; `code` is one of the [error codes](#error-codes).
  `text` is exactly what the `code` is taken over: give it as it is to the other side's
  `pair accept` or `pair confirm` (on standard input, or as a file), not a re-encoding of
  the `invite` or `acceptance` object, which would have another code. `file` is the
  path written with `--out` (or `acceptance.aip`), or `null`; `basis` is `code` or
  `trusted-channel`.
- **A failed `init`** can leave a partial owner directory behind: start again in a new,
  empty one. A user name the relay already has (from an earlier attempt, for example)
  is refused as `this user name is already taken on this relay: choose another --user`;
  any other refusal of the registration gives the relay's HTTP status.
- **Exit codes:** 0 done; 1 refused (usage, input, a rule); 2 the relay cannot be
  reached; 3 a secret is missing, empty, not valid text or does not open the store; 4 the
  store is in use by another process (for example a running `run`).
- **`agent-inbox --help --json`** prints the command line as one JSON object and exits 0,
  with no directory, store or network: every command with its options (flag, kind of
  value, whether required), whether it takes `--json` and `--non-interactive`, what it
  reads from standard input and the fields of its `--json` result; `run`'s own commands,
  with their arguments and whether standard input may give them; the exit codes; and the
  secret variables. It describes the build it comes from: `bridge` and
  `run --agent-endpoint`, which exist on Linux and macOS only, are left out elsewhere, and
  `platform` names the system. The command-line part comes from the tables the program's
  parser checks commands and options against, so it cannot list a command or option the
  parser refuses, or leave out one it takes. `run`'s commands come from the table its
  parser refuses any other word against. Some parts are declarations that tests check
  against the code rather than the code itself: `bridge`'s options (it has its own
  parser), `run`'s argument forms, which `run` commands standard input may give, and each
  command's `--json` fields.

This JSON is the owner's own automation: it names the owner's account, the pairing and
the acceptance. It is not for an AI agent asking through the inbox, which gets nothing
but its own answers through the bridge ([below](#an-ai-agent-asking-through-the-inbox)),
and it must not be passed to one. Pairing still needs the out-of-band exchange of the
invite and the acceptance between the two owners.

`run` takes them too, for the owner's own automation, with its decisions kept where they
are: every owner command (`show`, `approve`, `refuse`, `edit`, `ask`, `grant`, `ungrant`,
`revoke`, `quit`) is read only from the controlling terminal.

- **`run --json`:** with a controlling terminal, everything for the owner (the startup
  line, prompts, reviews, notices) goes to that terminal, and standard output carries
  only the JSON answers. Standard input must be a pipe or a file, never a terminal. It carries
  read-only listing requests, one JSON object per line, with a `command` field (`held`,
  `rules`, `peers` or `grants`) and an optional `id` field, and nothing else. Standard output carries only the answers, one
  JSON object per line: `run --json` gives `type`, `items` and `id` (`type` is the
  command, `id` only if the request had a valid one). Each item has exactly these fields:
  `held` gives `requestId`, `pairing`, `requestType`, `project`, `state`, `receivedAt` and
  `expiresAt` (`state` is `awaiting-decision` or `decided`; `receivedAt` is when the reply
  was held); `rules` gives `peer`, `requestType`, `project`, `decision` and
  `requireReviewed`, each rule as `run` read it from `rules.json` (`requireReviewed` is
  `false` where the file leaves it out); `peers` gives `pairing` and `state`;
  `grants` gives `templates`, `requestType`, `project` and `expiresAt`: the grants this
  owner made to their own agent, not what a peer's agent was granted.

  No listing carries a question, a reply, a fact, provenance, a revision or a grant's
  purpose, nor any request refused before your rules. The revision you approve is the
  one `show` displays on the terminal. A request that is not answered with a listing
  gets `{"type": "error", "error": …, "id": …}` instead, and changes nothing: `error` is
  `refused` for any other command (owner commands included), and `malformed` for a line
  that is not exactly such a request (not JSON, an unknown or repeated field, an id other
  than 1 to 64 of `A-Z a-z 0-9 . _ -`, a line over 64 KiB, reported as soon as it is
  that long), which also closes standard input: no further request is read from it for
  the rest of the run, even while its descriptor stays open. The owner is told on the
  terminal. `id` is there only when it was valid. Nothing else is printed on standard output; nothing of
  the owner's own text goes to standard error. Without a controlling terminal, run's
  notices are then not printed at all, with one exception: when it serves an agent
  endpoint, run writes the no-isolation warning to standard error as one JSON object,
  `{"warning": "no-isolation", "text": …}`, beside the failure object `{"error": …, "exit": …, "code": …}`
  it may write there. Events (a new held reply, a reply sent) are not
  offered yet (#98): ask for `held` when you need it.
- **`run --non-interactive`:** never opens the terminal, even if there is one: no prompt
  (a secret not in the environment is refused at once, exit code 3) and no owner input,
  so held replies wait and then expire. Without `--json`, run's notices and the answers to
  listing words on standard input (`held`, `rules`, `peers`, `grants`) go to standard
  output, as when there is no terminal. Whenever there is no controlling terminal and
  `run` serves an agent endpoint, the no-isolation warning also goes to standard error:
  the plain line, or with `--json` the object above.

This output is the owner's own automation, like the JSON of `init` and `pair`: keep the
pipes owner-only. Never connect them to an AI agent asking through the inbox, to a cloud
alert or to a CI log. What the terminal rule does and does not do: `run` reads its owner commands only from
its controlling terminal, and on standard input accepts listing requests only (as words,
or as JSON with `--json`); its flags only configure how it starts. So nothing sent to
`run` on standard input, and nothing asked through the agent bridge, can approve, refuse,
edit or grant anything. That is an input boundary of the program, not proof that a person
typed. Neither the terminal nor these owner-only pipes separate you from a process
running as your user, or with equivalent access on this machine: such a process can read
the pipes, write to them, or type on your terminal (a terminal multiplexer can send keys
to it, for example). Separating an AI agent from your decisions and your private data
needs configuration A, a separate account for the agent, with all its preconditions; a
different user ID alone is not enough. Configuration A is not supported or claimed until
#48 demonstrates it with real separate accounts; until then, an agent on this machine
runs as you (configuration C), with synthetic data only. See the
[threat model](spec/v0.1/threat-model.md), sections 3.4 and 3.5 and risk R-15.

An AI agent or a script that has no terminal of its own can follow the
[quickstart](guide/quickstart.md) for `init`, `pair` and `run`'s listings, with
synthetic data only; each owner's grants and decisions stay at that owner's own
`run` terminal:

- **Secrets: injected into each owner command, never typed or passed by the script.**
  The secret manager, or a launcher you trust, puts `AGENT_INBOX_STORE_PASSPHRASE` and
  `AGENT_INBOX_ACCOUNT_PASSWORD` directly into the environment of each owner command
  that needs them, inside its own terminal window if you use a multiplexer, so no prompt
  asks for them ([Secrets](#secrets)). Never put a value in a command line (including an
  inline `NAME=value command`), in the multiplexer's arguments, in its global or session
  environment, or in keystrokes sent to it: each of those can be kept in a history or
  shown to other processes. This grants nothing new: as [Secrets](#secrets) says, a
  process's environment stays readable to the same user and to root while it runs.
  Every command on one owner's directory needs that owner's same two secrets: the
  passphrase opens the store `init` created, and the password logs in to the account it
  registered.
- **Without a secret manager, for a synthetic test only**, a launcher can make
  throwaway secrets in memory and run all of one owner's commands in turn with them:
  one launcher per owner, in that owner's terminal window, on a new owner directory
  holding synthetic data only, with the program given as an absolute path you trust.
  The commands get the two secrets and nothing else from the launcher's environment
  (they need no other variable), and it stops at the first step that fails. For
  example:

  ```python
  # owner.py /abs/path/agent-inbox /abs/new-dir 'init --relay http://127.0.0.1:8008 --user alice' 'pair invite' run
  # Synthetic tests only: throwaway secrets made in memory, never printed or written.
  import secrets, shlex, subprocess, sys
  binary, directory, *steps = sys.argv[1:]
  env = {"AGENT_INBOX_STORE_PASSPHRASE": secrets.token_urlsafe(24),
         "AGENT_INBOX_ACCOUNT_PASSWORD": secrets.token_urlsafe(24)}
  for step in steps:
      input(f"Press Enter to run: {step}")
      code = subprocess.run([binary, "--dir", directory, *shlex.split(step)], env=env).returncode
      if code != 0:
          sys.exit(f"stopped: {step!r} exited with {code}")
  ```

  Each step argument, and everything typed or pasted into the window (the invite, the
  acceptance, the commands of `run`), is non-secret text only. While it runs, the
  values are in the launcher's memory and in each command's environment, readable to
  the same user and to root as [Secrets](#secrets) says. The launcher keeps no copy
  for reopening the store afterwards, so use it only for a test you finish in one go.
  Once the launcher has ended, for whatever reason (including a failed step), start
  that owner again in a new directory (`init`), pair again, and use the new pairing ID
  on both sides (see the [quickstart](guide/quickstart.md#4-pair)).

The [agent onboarding evaluation](evaluations/002-agent-onboarding.md) drove the
quickstart this way. Its first run typed its synthetic secrets at the prompts, which was
a test with throwaway values, not the way to automate it; its second run used a
launcher like the one above.

## An AI agent asking through the inbox

Step by step, with the messages the bridge exchanges:
[quickstart for an AI agent](guide/agent-quickstart.md).

**Synthetic data only, and no isolation.** The AI agent runs as you, so it can read
everything you can, including this directory; nothing here protects your private work
from it. The contract is [`docs/spec/v0.1/agent-requester.md`](spec/v0.1/agent-requester.md);
this is its configuration C. A separate account for the agent (configuration A) is not
supported yet (#48), and a harness account other than yours is refused.

- `run --agent-endpoint <dir>` serves a local socket, `<dir>/inbox.sock`, beside the
  terminal. Choose a short path: a socket's full path has at most 107 bytes (103 on
  macOS), and a longer one is refused at once, before the store is opened or any secret is asked
  for. A path inside a deep project or
  scratch directory often does not fit. The runtime directory is often a good parent
  (`$XDG_RUNTIME_DIR`, often `/run/user/<UID>`): check that it is set, yours and
  private (`drwx------`), and that the full socket path fits; otherwise choose another
  short directory of your own. As for the store, the topmost private directory of yours
  in the path shields the directories below it: that directory and every directory
  above it (every directory in the path, if none is private) must be yours or root's
  and not writable by group or others, except sticky ones such as `/tmp`. The directory is made for you only (mode 700) and locked while `run` runs; a
  second `run` on the same directory is refused. `run` prints
  `no isolation: the agent runs as you and can read everything you can`, and the number
  of templates it read from `templates.json` in your store directory
  ([example](spec/v0.1/examples/templates.json)). Templates are your own words; the agent
  only fills in their inputs, each of a fixed kind (a choice, a date, a whole number in
  a range, or a short reference). There is no free text. Write one with
  `template add`, with `run` stopped: it asks for the template's ID, request type and
  project, the question with each input as a `{name}`, the kind of each input, and how
  long a question stays valid (60 minutes unless you say otherwise, at most seven days).
  The question is checked as `run` checks it, and you see it as the peer will read it,
  with an example of each input. The text is sent to the peer in your words: inputs
  limit the format, not the meaning, and a choice, a reference or a number can still
  carry something sensitive. A template sends nothing and grants nothing: after `run`
  starts again, give your agent a `grant` with it. `templates` lists them (at your
  terminal, with `run` stopped) and `template remove <n>` removes one, as for rules and
  facts.
- **On macOS** (tested in CI on Apple silicon, with the relay leg in memory), the same,
  with these differences. The [agent quickstart](guide/agent-quickstart.md#on-a-mac) has
  the details.
  - The local relay (`scripts/dev-relay.sh`) runs on Linux only. In the accepted
    [two-machine setup](two-machines.md), a Mac reaches the Linux machine's relay through
    a loopback SSH tunnel. An agent on a Mac meeting a peer through a real relay is not
    shown yet (#48).
  - `$XDG_RUNTIME_DIR` is usually not set. `$TMPDIR` lies under `/var`, which is a link
    to `/private/var`, and a path through a link is refused, as everywhere. Give its real
    path instead, for example `"$(realpath "$TMPDIR")/agent-inbox-alice"`, and check that
    the socket path fits 103 bytes.
  - An access-control list can let others in whatever the mode says. So, besides the
    owner and mode rules above, no directory in the endpoint's path, the endpoint
    directory included, may have an access-control entry that allows anything. Entries
    that only deny are accepted, such as the one a home directory has. Inspect them with
    `ls -led`, read-only. If one allows, choose a new, dedicated short directory under
    directories that pass. Don't change existing access-control lists.
- Nothing is allowed until you `grant`. Every input value your agent chooses is sent to
  the peer, encrypted; an input's form limits its format, not its meaning.
- The agent harness starts `agent-inbox bridge --socket <dir>/inbox.sock --owner-uid
  <your UID>` as an MCP server over its standard input and output (MCP 2026-07-28, and
  the 2025-11-25 `initialize` handshake). The bridge needs no `--dir` and no secret, and
  starts nothing. It offers exactly three tools: `inbox_grants`, `inbox_ask`,
  `inbox_answer`. It checks that the socket's process runs as `--owner-uid`, and `run`
  checks that the bridge runs as you.
- The agent gets the answer to its own question only, once, as text and provenance
  marked untrusted. It is handed over only if its write to the bridge begins while the
  grant, the pairing and the bridge's connection are all still live, and counts as
  handed over only once it was written completely; ending the grant, revoking the
  pairing or the grant's end before that leaves the agent with `unknown-handle`. The answer comes from the peer and may try to instruct the agent; the
  inbox cannot control what the agent does with it. Your terminal shows one line per
  question and per answer handed over, with identifiers only.
- When `run` stops, grants and handles are gone and every tool answers
  `inbox-unavailable`. After `quit`, the socket is removed and its directory stays,
  empty. After an abrupt end (the process killed), the socket can remain; the next
  `run` on that directory replaces a stale one. A question already encrypted is delivered until its
  deadline, which is never later than its grant's end, unless you revoke the pairing.

### Connecting Claude Code or Codex

(Decision 003, in `docs/decisions/`.) Two commands replace choosing a
directory and writing the harness's configuration by hand:

- `run --agent` serves the endpoint in the inbox folder itself, at
  `<inbox>/agent/inbox.sock` by the folder's resolved path, with every check of
  `--agent-endpoint`. If that path does not fit a socket address, it is refused before the
  store is opened: use `--agent-endpoint` with a short directory then. Give one or the
  other, not both. `connect` always uses the inbox's own endpoint, so for it the way out
  is a shorter inbox path, or `--agent-endpoint` with the bridge added to the harness by
  hand (below).
- `connect claude` and `connect codex --user-wide` (Linux and macOS) write no harness
  configuration and run no harness. They print the harness's own command, for the person
  to run. First they check two things:
  - **the program's own path**, which the harness will keep and run. Fully resolved, it
    must be a regular file its owner can run, owned by you or root, that nobody else may
    write (mode bits and access-control entries), in directories owned by you or root
    that nobody else may write in (so `/tmp` and other shared directories are refused).
    It is checked from `/` down, each directory opened through the one above it and never
    through a link, so the file checked is the one in the directories checked.
    Otherwise `connect` prints nothing to run, says which part failed, and shows how to
    install a private copy. This is a check at that moment: whoever can replace the file
    later changes what the harness runs.
  - **the endpoint**: one grants listing through `<inbox>/agent/inbox.sock`, as the bridge
    asks it, with the process behind the socket checked to run as you, 5 seconds in all
    (connecting included),
    and the answer checked to be a grants listing (an empty one counts). The listing
    changes nothing and is not printed. The first line says
    `connect: your inbox's agent endpoint answers.` (it shows that a process running as you answered a grants listing on that socket, not which program it is), or
    `connect: your inbox's agent endpoint did not answer: <reason>.`. In the second case
    the lines that follow are marked as instructions, not a verified connection, and it
    exits 1.
- Before the line to run, it says what registering gives: the harness decides where the
  bridge is loaded, not who may use your grants (any program running as you that reaches
  the socket can, and can see each grant's peer, project, purpose and templates). It also
  says that what your agent asks, and the answers it gets, pass through the harness, which
  may send them to its model provider, and how to undo it.
- Claude Code: `claude mcp add --scope local agent-inbox -- <program> bridge --socket
  <socket> --owner-uid <UID>`, run in the project folder. Claude refuses a name it already
  has.
- Codex: only with `--user-wide`, because `codex mcp add` (0.167) writes the user
  configuration, which every Codex session of yours loads, and replaces a server of the
  same name. `connect` prints the lookup (`codex mcp get agent-inbox`) and the add as two
  separate commands, the add with that warning. Without `--user-wide` it prints nothing to
  run, and exits 1.

## After the install: `first-start`

`agent-inbox first-start` is what the one-command installer runs last, by the installed program's
full path, once its own staging folder is gone. It takes nothing, and prints that the program is
installed and the one line that opens the inbox. Then:

- **It starts `setup`** only when all of this is so: standard input, output and error are this
  window's own terminal, and the program is in its foreground; none of the three secret variables
  is set, not even to nothing; and nothing is at `~/agent-inbox`, or only what a `setup` that
  stopped before it made any key left there.
- **Otherwise it starts nothing** and exits 0. An inbox that is there is never opened: opening it
  makes it answer, and nobody asked for that yet.

In a `setup` started this way, whatever was typed or pasted before a question is shown is
discarded, and again once the new inbox shows its first `inbox>`, before a command is read, so a
line pasted after the install command answers nothing and is no command. If that cannot be done at
a question of `setup`, no answer is taken and `setup` stops, before there is an inbox. If it cannot
be done at the first `inbox>`, the inbox has been made: no command is taken, and the program ends
with the line that opens it. That is about input waiting on the terminal; it does not show that a
person typed the answer. If the installer cannot
remove its staging folder, or cannot run the program, it says `Installed, but not started.` with
the line to paste. The exit code is the program's.

## Installing itself: `self-install`

`agent-inbox self-install --to <dir> --program-sha256 <64 hex digits> --notices-sha256 <64 hex digits>`
is the last step of the one-command installer
([Decision 016](decisions/016-install-in-one-command.md), part 3), with the guarantees of
`scripts/install-release.py`. The installer runs it, with the SHA-256 of each of the two files
pinned from the release's reviewed evidence; a person does not need to. It runs only on Linux
and macOS, reads no secret, no inbox and no standard input, opens no network connection, asks
nothing, and changes neither PATH nor any start-up file. Like `bridge`, it is taken only as
the very first word after the program, and takes no `--dir`.

1. Never as root, also not through `sudo`, and never with a user or group other than the
   one that started the process.
2. It runs only as the copy the installer staged: the running program is a regular file
   named `agent-inbox` (not a link), in a folder of yours of mode 700 (not a link) that holds
   exactly the two regular files `agent-inbox` and `THIRD-PARTY-NOTICES`, each with one link,
   and nothing else. Neither the folder nor the two files may have an access-control entry
   that grants anyone else anything (Linux: `system.posix_acl_access`, and for the folder
   `system.posix_acl_default`; macOS: deny entries only). The folders above the staging
   folder are not checked: the installer makes it with `mktemp -d`, below the system's
   shared temporary folder. That the opened `agent-inbox` is the file the system names as
   the running program is checked too, as a consistency check; what binds the installed
   bytes to the release is the SHA-256 (step 5).
3. `--to` is a plain absolute path (no `.`, `..`, repeated or trailing `/`), and nothing is
   there, not even a link. Every folder from `/` down to its parent is a real folder (not a
   link), owned by you or by root, that neither group nor others can write in, by its mode
   or by an access-control entry (Linux `system.posix_acl_access`; macOS: only deny
   entries), as `connect` checks a program's path. A shared folder such as `/tmp` is
   refused. Whatever cannot be checked counts as unsafe. The walk opens each folder through
   the one above it, and keeps the parent open: everything after this is done in that
   folder, through its descriptor, not by its path.
4. In it, it makes a new private folder (700, with no access-control entry for anyone else),
   `.<name>.staging-<random>`, and copies the two staged files into it, read from the files
   it checked and written new: the program 700, the notices 600.
5. The SHA-256 of exactly the bytes copied must be the `--program-sha256` and
   `--notices-sha256` given; otherwise nothing is run or installed.
6. Before the copy is run, after it, and just before the publish, it checks that the
   staging folder in the parent, and its two files, are still the ones it made, and that the
   parent's path, walked again from `/`, still passes the checks and leads to the folder it
   holds.
7. The copy is run once by its exact path (`--help`, an empty environment, at most 30
   seconds), and must exit 0 and answer `Usage: agent-inbox setup`.
8. The staging folder becomes `<dir>` in one exclusive, atomic rename within the held parent,
   which fails if `<dir>` exists, even one made a moment ago (Linux `renameat2` with
   `RENAME_NOREPLACE`, macOS `renameatx_np` with `RENAME_EXCL`; where neither is available,
   it refuses). There is never an empty or partial `<dir>`.

On success it prints nothing and exits 0. On a refusal it removes only what it made, through
the folders it holds and only while they are still what it made (the two files it wrote, then
its staging folder), never `<dir>`, the installer's staging folder or anything that took the
place of what it made. It prints one line on standard error ending in "nothing was installed"
and its code in brackets (`agent-inbox: self-install: … ; nothing was installed
[destination-exists]`), and exits 1. Its codes are its own (it sends no usage report, so they
are not in the table below):

| Code | Meaning |
|---|---|
| usage | the arguments are not exactly --to, --program-sha256 and --notices-sha256, each once with its value |
| platform-unsupported | self-install runs on Linux and macOS only |
| root-refused | it runs as root (also through sudo); the installer is run as yourself |
| privileges-changed | the process runs with another user or group than the one that started it |
| not-staged | the running program is not the copy the installer staged in its private folder |
| destination-relative | the destination is not a plain absolute path |
| destination-exists | the destination exists |
| parent-unsafe | a folder above the destination is not a real folder of yours or root's that only its owner may write in |
| staging-failed | the private staging folder next to the destination could not be made, kept private or filled |
| member-digest | a copied file does not match the SHA-256 the installer gave for it |
| identity-changed | the destination's parent, the staging folder or a copied file was replaced while it ran |
| smoke-failed | the copied program did not answer as expected when run by its exact path |
| publish-failed | the exclusive rename into place failed or is not available |

## Error codes

Each refusal the program prints carries one of these codes: in brackets after the message
(`agent-inbox: … [relay-unreachable]`), or after its first line when the last one is a line to
paste, except `other`, and as `code` in a `--json` failure.
They are fixed, and the guide's troubleshooting table names them. The same list, with the
steps and platforms a usage report may name, is
[`docs/spec/v0.1/usage-codes.json`](spec/v0.1/usage-codes.json) (Decision 005); the
program's `--help --json` gives it as `usage`.

| Code | Meaning |
|---|---|
| relay-unreachable | the relay did not answer in time, or could not be connected to |
| relay-not-a-relay | something answered, but not as a relay does |
| relay-address-refused | the relay address is not one the program accepts |
| relay-ca-refused | the pinned relay CA is missing, changed, or not a usable certificate |
| relay-binding-mismatch | config.json names another relay than the account's; nothing was sent |
| name-taken | the user name is already taken on the relay |
| registration-closed | the relay does not let the program create an account now (ask its operator for an invitation) |
| invitation-refused | the relay did not accept the invitation (it may be used, expired or revoked) |
| relay-access-refused | the relay refused this address (it may not be open to it yet) |
| account-in-use | the existing account is not one made for this inbox alone (another device, an identity, or an unclear answer) |
| store-passphrase-wrong | the passphrase does not open the inbox's store |
| secret-missing | a secret was not given, or was empty |
| stored-password-unusable | the relay password this inbox keeps is missing, unreadable, or not for its account and relay; nothing was sent |
| store-in-use | another process has the inbox open |
| store-unsafe | the inbox's folder can be entered or changed by others |
| no-inbox-here | this folder holds no inbox |
| inbox-exists | this folder already holds an inbox |
| code-mismatch | the pairing code was not confirmed, or --code did not match |
| pairing-file-invalid | the invite or acceptance is not valid, or not of the expected kind |
| invite-expired | the invite has expired |
| invite-used | the invite is unknown here, or already used |
| pairing-not-active | the pairing is not active (awaiting its room, suspended or revoked) |
| endpoint-not-answering | the inbox's agent endpoint did not answer (run --agent) |
| agent-endpoint-path-too-long | the agent endpoint's socket path would not fit a socket address (the message says the way out for run or connect) |
| program-path-refused | a harness should not keep this program's path |
| other | any other refusal |

## Secrets

Two secrets belong to each owner: the **store passphrase** (asked as your inbox's
passphrase), which encrypts the
agent's keys and its queue of undelivered messages, and the **relay account
password**. Each command asks for both on the terminal, without showing what you type:
echo is switched off before each question appears, and the terminal's settings are
put back afterwards (tested on a pseudo-terminal). If the program is killed while it
waits for your input, echo can stay off; `stty sane` restores it. An empty answer is
refused ("nothing was typed for your inbox's passphrase"), and a passphrase that does not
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

**One secret for an inbox `setup` made** (Decision 015, 1). When `setup` registers a new
account itself, the program makes that account's relay password (32 random bytes from the
operating system, as 64 hex digits), registers with it, and keeps it inside the inbox's
encrypted store, under the passphrase, as the keys are. So the person remembers one secret,
the passphrase. `setup` says so: `Your inbox saves the relay password here. Your passphrase unlocks it, so`
`you need only your passphrase and this inbox folder.`

- It is kept only once the inbox is made: after `config.json` is written, with
  `"accountPasswordKept": true`, and still under the store's lock. A `setup` that stops
  before leaves no kept password. The record (`agent-inbox.account-password` among the
  store's encrypted values) holds the password with the account's full user ID and the
  relay origin, as `config.json` names them.
- Every opening of such an inbox (the session `setup` opens, `run`, the program alone,
  `--dir <folder>`, and every other command that logs in) opens the store with the
  passphrase, reads the record, and uses it only if it is whole, of the known version, and
  for exactly `config.json`'s `userId` and `relay`. Then it logs in once with it, and the
  password is not asked and `AGENT_INBOX_ACCOUNT_PASSWORD` is not used.
- If the record is missing, cannot be read, or is for another account or relay, the
  inbox refuses to open, before anything is sent to the relay, with nothing asked instead
  and nothing registered again: `this inbox keeps its relay password in its store, and …:
  it was not used, nothing was sent and nothing is asked instead. Put back the inbox's
  folder as setup made it, or make a new inbox with setup [stored-password-unusable]`
  (exit 3).
- The password is never in `state.json`, `config.json`, a temporary file, an output or a
  log, and no access token is written anywhere. Someone with both a copy of the inbox's
  folder and the passphrase can use it to log in to that dedicated account, as they could
  already use the inbox's keys.
- An existing account's password (Decision 009, `init --existing-account` or `setup` on a
  taken name) is never kept: it is asked at every opening, as before. `init` never keeps
  one, and an inbox made before this is not changed.

**An invitation** (Decision 009) is a third secret, needed only to make an account on a
relay that registers by invitation, such as one run with Decision 008's script. Its
operator gives it to you; it is single-use and expires.

- `setup` asks for it before the name, hidden (`Relay invitation (not shown as you
  paste it):`; Return alone if you were given none), keeps it in memory only and sends it only
  if the relay asks for one; a relay that asks when none was given stops `setup` with
  `This relay needs a relay invitation. Ask its operator for one.` (`registration-closed`) and
  the line that starts it again. `init` asks for it only when the relay asks for one, at its
  terminal, hidden (`Invitation from the relay's operator (not shown):`), or takes it from `AGENT_INBOX_REGISTRATION_TOKEN`, taken out of the
  environment with the other two; with `--non-interactive` and no such variable, `init`
  stops before sending anything that carries an invitation.
- Your name is checked first: if the relay says it is taken, no invitation is sent.
  That check does not reserve the name, so another registration can still take it in
  between. The invitation is sent once. If the relay refuses it, the refusal says so (`invitation-refused`): ask
  the operator for a new one. If the answer does not say whether the account was made
  (a dropped connection, for example), nothing more is sent, and the invitation may
  have been used: the operator's list of invitations shows it.
- It is never an argument, never shown, never written to a file, and never in a
  `--json` answer or an error.
- A relay that registers no one now (`registration-closed`) or refuses your address
  (`relay-access-refused`) is said to be so; opening public sign-up on a relay is never
  the way around it. The first names the two ways forward: an invitation from the relay's
  operator, or an account its operator made for this inbox (`init --existing-account`,
  above). A refusal of your address is an HTTP 403 to the relay's versions question,
  whatever comes with it: the relay's own answer, or, from a front before the relay that
  does not serve your address, no body at all or a page. Nothing of such a body is kept
  or shown.

## The local relay

`scripts/dev-relay.sh` starts the pilot's relay for use by hand: the same pinned,
checksum-verified Tuwunel release the tests use (installed by `scripts/test-relay.sh`).
The relay binary runs as you, so both scripts check it before running it: it, its
directory and `.relay` must be yours and writable by you alone, and the binary must
have its pinned SHA-256, checked again right before every start. An install that fails
a check is refused and left as it is; the message gives the read-only check and your
choices (`chmod go-w`, or set the install aside for a fresh one).

**The relay has no route out.** It runs in a sandbox (`scripts/relay-sandbox.sh`,
using bubblewrap, which must be installed): a private network namespace with only its
own loopback, so it has no route to this machine's network or beyond. Its inherited
environment is cleared (the sandbox sets only `PWD`). Of the machine's files it sees
`/usr`, the system CA bundle and the installed relay, read-only, and its own working
directory, which is writable, plus a minimal `/dev`, its own `/proc` (which still shows
kernel-wide information) and an empty `/tmp`; its `/etc/resolv.conf` is written by the
sandbox, not taken from the machine (no home directory, no store of yours). Its one way in and out is a Unix socket in its own
directory, private to you (mode 600), which it listens on. This is a network boundary,
not a general isolation of processes: see decision 001, section 5c, for what is shown.
Every relay the tests start is run this way; the optional Synapse cross-check for
developers (`AGENT_INBOX_TEST_RELAY=synapse`) is not. A small
forwarder (`scripts/relay-forward.py`, Python standard library only) offers that socket
on `127.0.0.1` only (port 8008, or `--port <n>`): that is the address the agent uses.
With `--port 0` the forwarder takes a free port itself, and the ready line names it; this
is how the tests start relays, so that no port is picked and then taken by another process.
The script prints `local relay ready: http://127.0.0.1:<port>`: that URL is the
`--relay` of `init`. It prints that line only once the listener on that port is the
forwarder it started and the relay answers through it; if another process has the port,
it says so and stops, and nothing is announced. Ctrl-C stops both, as does closing its
terminal. Its accounts and data are kept in `.relay/dev/default/` in the project folder
(gitignored, private to you); `scripts/dev-relay.sh reset` deletes them while it is
stopped, and refuses while it runs. The script uses and deletes only directories it
made itself there: it refuses a link, or a directory it did not create, without writing
to it. Federation is off.
Anyone on this machine can register an account on it: open registration is a property
of this local pilot relay, not a recommendation for any other relay. Using it from a
second machine is described in [Two machines](two-machines.md).
`tests/cli_binary.rs` starts the relay this way and drives the built program through
the pilot path; the acceptance run does so with the release build.

## A relay over HTTPS

(Decision 004, in `docs/decisions/`.) A relay address is an origin: a scheme, a host and a
port, nothing else.

- `http://127.0.0.1:<port>` and `http://[::1]:<port>`, exactly as written: plain HTTP is
  for a relay on this machine only.
- `https://<name>[:<port>]`, with a DNS name of ASCII letters, digits, `-` and `.` (no
  `xn--` names, no other characters), or `https://<IPv4>` / `https://[<IPv6>]`, which the
  certificate must name exactly. The port defaults to 443.
- Refused, with the reason: a path (even `/`), a query, a fragment, `@`, `%`, `\`, a
  trailing dot, a numeric host that is not four plain numbers, an IPv6 zone, any other
  scheme, and plain HTTP to anything but the two forms above. It is stored, and printed,
  in one canonical form, such as `https://relay.example:443`.

**Trust.** An `https://` relay's certificate is checked against the operating system's
trust store, or, with `init --relay-ca <file>`, against that one CA only, kept in the
inbox as `relay-ca.pem`. Either way the certificate must name the host and be valid now,
over TLS 1.2 or 1.3. There is no way to skip the check.
- `--relay-ca` takes the CA only once you confirm its SHA-256: at your terminal you are
  asked whether it is the fingerprint the relay's operator gave you over a channel you
  trust; without a terminal, `--relay-ca-sha256 <64 hex digits>` must match it.
- The CA is never taken from the relay.
- A CA with plain HTTP is refused.

**Binding.** The store, encrypted with your passphrase, records the relay's origin and
how it is trusted, from the `init` that made the account. Every command that uses the
account checks that `config.json` and `relay-ca.pem` still agree with that record before
anything is sent; if they do not, it refuses with `…; nothing was sent`. An inbox made
before this check, on one of the two loopback forms, has its record written from
`config.json` the first time it is opened, without contacting the relay. To use another
relay, make another inbox. `status` asks no secret, so it cannot read the record: it
checks only that the relay in `config.json` answers.

**`relay-ca replace <file>`** replaces the pinned CA when the relay's operator rotates
it: the same confirmation as `--relay-ca`, then the passphrase, and nothing is sent. It
writes the new CA and the new `config.json` beside the old ones, each under a name of
its own (`relay-ca.pem.new-…` and `config.json.new-…`), changes the record, then puts
the new `config.json` and the new CA in place. It removes nothing in the folder but
those two files of its own, and names any of them it could not remove. If it stops
before the record changes, nothing was changed. If it stops later, it says which steps
were done and which files were not replaced: run it again with the new CA. While the
record, `config.json` and `relay-ca.pem` disagree, commands that log in to the relay
refuse, sending nothing. A replacement that was killed can also leave its two files,
which nothing reads.

What a remote relay changes, for whoever is on the network path and for the relay's
operator, is in the threat model.

## The relay account and its login

- `init` registers the account on the local relay. Open registration is a property of
  the local pilot relay, not a recommendation for any other relay. If the relay already
  has an account of that name, `init` says so and is refused (exit 1): choose another
  `--user`.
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
  registered on the relay. When the program stops it drops its in-memory token without
  logging out; whether the relay still accepts that token is up to the relay. The Matrix
  specification says a login with the same device ID makes the relay invalidate the
  tokens it gave that device before (same specification, "Relationship between access
  tokens and devices"); that was not separately tested on the pinned relay. For the pilot's local relay with
  synthetic accounts this is accepted; for any shared relay it is part of the decision
  about hosting a relay.

## What is printed, and what is kept

- Reply and fact text appears in exactly two places: `show`, and the answer to a
  question you asked yourself. A listing, an alert, an outcome line, an error and the
  exit message carry identifiers, types, projects, revisions and times only.
- An answer is shown only if it answers a question you asked that peer and that has
  not expired, and only once. Anything else a peer sends is not shown.
- **Since 0.3.0:** a message can arrive before the key to read
  it. Your inbox can then keep it for up to an hour and tries it again on each relay
  response, under the usual checks. The key alone does not make sure that it is read. In `state.json` are its encrypted text and, in the clear and only
  as the relay says them, the sender's ID, the event's ID and time, and the IDs of the device,
  the device's key and the session. A closed inbox deletes nothing: what is over goes at its
  next start. If the message can't be read in time, or too many wait, the inbox gives up and
  says so, once for several:
  `* A message could not be read in time. Your inbox gave up on it.` (or `* One or more
  messages could not be read in time. Your inbox gave up on them.`) then, on its own line,
  `  If you are waiting for something, ask that person.` It does not say who sent it: nothing
  proves that before it is read. While it runs, the inbox says this at most once in ten
  minutes; what is still to be told may appear when you open it again. (v0.2.2 and
  v0.3.0-rc.1 lose such a message without a word,
  [#350](https://github.com/Nepiii/agent-inbox-protocol/issues/350).)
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
  answer); a question that missed its deadline is never sent. What is
  due stops counting at its deadline. How long the disk takes is not limited: while
  `revoke` waits for it, or a state file is being written, the inbox may serve neither
  commands nor deadlines. **Since 0.3.0** (before, a deadline
  could interrupt a reply that is just being encrypted and stored,
  [#351](https://github.com/Nepiii/agent-inbox-protocol/issues/351)): if a reply is
  just being encrypted and stored, the inbox starts to clear what is due when that is
  finished, or else at its first opportunity ten seconds after the earliest deadline.
  While the inbox is stopped nothing can happen at a deadline; at the next start, before anything else and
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
- **Replay capacity is bounded.** To refuse a replayed message, the agent keeps one small
  record for each encryption session a peer has used, for as long as the pairing is
  listed, also after it is revoked. A peer starts a new session about once a week, or
  every 100 messages. A pairing keeps at most 10,000 of these records, and the store
  20,000 in all. When a peer's new session would pass either bound, that pairing is
  suspended before anything of it is accepted; `run` says so on one line, and `peers`
  shows it as suspended.
  Questions to it are then not sent, and nothing of it is received. To go on: revoke
  it, `retire` it (and, when the store as a whole is full, retire old revoked
  pairings), and pair again.
- **Store directory checks are made on Linux and macOS**: the store
  directory must be private to its owner, contain only the owner's own files without
  links, and sit where nobody else could replace it. Copying a store in from elsewhere
  is not supported.
