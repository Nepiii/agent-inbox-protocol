# Your inbox, step by step

At the end of this page you have your own inbox, paired with one other person's, through the
project's pilot relay. Each step has one block of commands and the line that tells you it
worked. Type or paste each command as it is. Only step 1 asks you to put in what the operator
gave you: the release's commit, and, without the GitHub CLI, the archive's SHA-256.

This is the **0.1 pilot**: use made-up names and content only, never real data
([limits](limits.md)). The relay runs on a Linux machine of the project; you reach it through
SSH access you already have.

## Before you start

- **A Mac with Apple silicon** (macOS 14 or later), or a Linux machine (x86_64 or 64-bit Arm),
  and its Terminal.
- **From the relay's operator**, through a channel you trust (a call, or a message from
  someone you know):
  - the relay machine's address, your account on it and its SSH port: SSH access you already
    have, with your own key file (for example `~/.ssh/id_ed25519`);
  - the fingerprint of the relay machine's host key, which starts with `SHA256:`;
  - the release's commit, 40 characters;
  - if you do not use the GitHub CLI: the SHA-256 of the release's archive for your computer,
    named with its tag, its commit and its file (for example
    `agent-inbox-v0.1.1-macos-arm64.tar`, or the `-musl` one), not of the program inside it,
    and not copied from the release page.

  The operator's message (its form is [at the end of this page](#for-the-relays-operator))
  gives them in the order you are asked for them, and starts with step 1's blocks, their
  values already in place.
- **The person you will pair with**, and a way to call them that is not the way you send them
  files.
- **The tools:** git, Python 3, curl and OpenSSH. On a Mac they come with Apple's command line
  tools (step 1); on Linux they are usually installed, with `ss`. To check where the program
  was built, the [GitHub CLI](https://cli.github.com/), signed in (`gh auth login`); without
  it, the SHA-256 from the operator does instead.

Step 1 downloads the program, with no build; the steps after it take a few minutes.

## Trying it alone first

To practise without a second person, you make two inboxes on your own computer and pair them
with each other. Steps 1 and 2 are the same. Three lines tell you it is working:

1. step 1's check prints `Usage: agent-inbox setup`;
2. step 2's terminal says `tunnel: relay at http://127.0.0.1:8008 answers`;
3. step 3's `setup` says `A relay answered.`

What changes after that:

- **Two command terminals**, one per inbox, each starting with the `export PATH=…` line
  (end of step 1), and later one more for each inbox's `run` (step 6): four in all, plus the
  tunnel's.
- **Step 3**, once in each command terminal: press Enter for the folder the first time; give
  `~/agent-inbox-2` the second time, with another name.
- **Step 4**: invite from the first. Accept with the second, with the file where it is:

  ```
  cd ~/agent-inbox-2
  agent-inbox --dir . pair accept ~/agent-inbox/invite.aip
  ```

  Then confirm with the first (`~/agent-inbox-2/acceptance.aip`), comparing each code between
  your own two screens.
- **Steps 5 to 7** with both, using `~/agent-inbox-2` instead of `~/agent-inbox` in every
  `cd` line for the second (`status` included), and ask from one to the other.

This is practice only: it shows the steps, and checks nobody else's file.

## 1. The program

**On a Mac**, check that Apple's command line tools are there (they give `git` and Python,
which later steps use):

```
xcode-select -p
```

It prints a folder. If it says they are missing, run `xcode-select --install` and follow
Apple's installer, then go on.

Do this step on your own computer, in its Terminal, as yourself: no `ssh`, no `sudo`.

Then the project's files, in a fresh copy at the release's commit. Put the commit the operator
gave you on the first line, then run the block; it stops at the first step that fails:

```
C=REPLACE-with-the-commit-from-the-operator
R=https://github.com/Nepiii/agent-inbox-protocol.git
cd ~ &&
git clone "$R" aip-pilot &&
cd ~/aip-pilot &&
git checkout --quiet "$C" &&
git rev-parse HEAD
```

It worked when the last line prints the operator's commit again. `git clone` makes a new
`~/aip-pilot`: if one exists already, it stops there; move the old one away yourself, and run
the block again. If any line fails, stop and ask the operator.

Then the program, in the same terminal, with the project's install script. **With the GitHub
CLI**, signed in:

```
cd ~/aip-pilot &&
python3 -I scripts/install-release.py v0.1.1 "$C"
```

**Without it**, with the archive's SHA-256 the operator gave you (see "Before you start") on
the first line:

```
D=REPLACE-with-the-sha256-from-the-operator
cd ~/aip-pilot &&
python3 -I scripts/install-release.py v0.1.1 "$C" --digest "$D"
```

Choose one before you start: the second is not a way round the first. The script checks each
stage before the next, and stops at the first that fails:
1. this copy is at that commit, the release's tag points at it, and nothing in it is changed,
   the script itself included;
2. a release build exists for your computer;
3. `~/aip` does not exist yet, and nobody but you can change any folder above it;
4. the download matches its checksum;
5. GitHub's record shows the archive was built by the project's release workflow from that
   commit, or the archive matches the operator's SHA-256. If this fails, stop and ask the
   operator;
6. the archive holds just the program and its licence notices;
7. the program, still in a temporary folder of its own, answers when run.

Only then does it place the program in a new `~/aip` that only you can read, and prints
`install: done:`. Check it by its exact path:

```
"$HOME/aip/agent-inbox" --help | head -1
```

**Only if** that prints `Usage: agent-inbox setup`, make it the one your terminal runs. Every
terminal where you use the program starts with this line (it changes nothing else, and ends
when you close that terminal):

```
export PATH=~/aip:$PATH
```

The program is not signed or notarized by Apple; the provenance check above is what shows
where it came from.

On Linux with an older system (Alpine, or one that says a `GLIBC_` version is not found), on
x86_64 only, add `--musl` to the install line for the static build (and, with `--digest`,
use the operator's SHA-256 for the `-musl` archive). To build from source
instead, for another commit, follow [the quickstart](quickstart.md)'s build step.

This install was run from the published v0.1.1 release on 2026-12-11 on Linux (aarch64, with
`--digest`): the archive matched the digest and the installed program answered `Usage:
agent-inbox setup`. On a Mac with Apple silicon it was run from the v0.1.0 release on
2026-12-10, with the GitHub CLI signed in: it ran to its end and the program answered the same.
Without `--digest`, the script itself stops unless the archive's attestation check passes.

## 2. The tunnel to the relay

Open a **new terminal** for this and keep it open: closing it ends the tunnel.

```
cd ~/aip-pilot
scripts/relay-tunnel.py
```

It asks, one at a time, for what the operator gave you: the relay machine's address, your
account on it, its SSH port (press Enter for 22), the file of your SSH key, and the host key
fingerprint. Paste the fingerprint from the operator's message, never from the screen: the
script compares it with the key the machine presents and stops unless they are exactly the
same.

If you already reach the relay machine with a name of your own, such as `ssh relay-box`, the
script can look up its address, account, port and key there instead:
`scripts/relay-tunnel.py --from-ssh-config relay-box`. That runs your own SSH configuration for
that name, which can run commands it names (it says so first); the tunnel itself never uses it.

If your key has a passphrase, `ssh` asks for it next. It worked when it prints:

```
tunnel: relay at http://127.0.0.1:8008 answers (via ssh to …)
```

The tunnel uses its own one-off settings, never your SSH configuration, and removes them when
it ends. While it is up, other programs on your computer can reach the relay at that address
too; with this pilot's made-up data, that is accepted.

## 3. Your inbox

In another new terminal (you will use this one for steps 3 and 4):

```
export PATH=~/aip:$PATH
agent-inbox setup
```

It asks one thing at a time:

- **Where should your inbox keep its files?** Press Enter for the folder it suggests.
- **Relay address**: press Enter. The address it suggests is the tunnel's; it answers
  `A relay answered.`
- **Your name on the relay**: a short name in lowercase letters, for example your first name.
  If it is taken, it says so: choose another.
- **A passphrase for your inbox's keys**, twice, and **a password for your relay account**.
  Neither is shown as you type. Make both new, for this pilot only, and keep them where you
  keep passwords: you need them each time you start your inbox.

It worked when it prints `setup: done, inbox at` and your folder. It then shows what comes
next: two lines to invite someone, and two lines to accept an invite you received.

## 4. Pairing with the other person

You exchange two small files, and read each file's code aloud on a call, with the person
themselves. The code shows that the file the other person received is the one you sent. Never
send a code in the same message as its file: whoever could change the file there could change
the code too.

Each `pair` command asks for the passphrase for your inbox's keys and your relay account
password, like `setup`; `pair accept` and `pair confirm` first show the code and ask you to
compare it, then ask for them. The commands below use `~/agent-inbox`, the folder `setup` suggests;
if you chose another, use the `cd` line `setup` printed.

**One of you invites.** Run the two lines `setup` printed to invite:

```
cd ~/agent-inbox
agent-inbox --dir . pair invite --minutes 30 --out invite.aip
```

It prints `pair: invite written to`, the file's place, and a code of 25 digits in five groups.
Send `invite.aip` to the other person (email, chat or AirDrop). Then call them and read them the
code.

**The other one accepts.** Save the file in Downloads, then run the two lines `setup` printed
to accept:

```
cd ~/agent-inbox
agent-inbox --dir . pair accept ~/Downloads/invite.aip
```

It shows the code of the file you received and asks `Same digits? [y/N]`. Answer `y` only if
every digit matches the code read to you; anything else changes nothing. It worked when it
prints `pair: accepted the invite of @…:… as pairing-0001 (code matched)`, with the other
person's name (names show as `@name:` and the relay's name). It then writes `acceptance.aip`,
prints its code. Send `acceptance.aip` back, and read its code on the same call.

**The one who invited confirms.** Save the file in Downloads, then:

```
cd ~/agent-inbox
agent-inbox --dir . pair confirm ~/Downloads/acceptance.aip
```

Compare its code the same way. It worked when it prints
`pair: paired with @…:… as pairing-0001 (code matched)`.

`pair accept` and `pair confirm` then print what comes next:
`Next, to answer this peer's questions, write a fact and a rule; each asks its questions:`,
with the `fact add` and `rule add` lines of step 5, then the lines that start your inbox, which
are step 6.

## 5. What your inbox may answer

Your inbox won't share a fact until you add a **fact** and a **rule** that lets the other
person ask about it; until then, it refuses their questions. Two commands ask you for each, one question at a time; you
never edit a file. Each of you does this, in the terminal of steps 3 and 4, with your inbox
not running yet. Use made-up content only.

**A fact:**

```
cd ~/agent-inbox
agent-inbox --dir . fact add
```

Answer its questions with this example (or your own made-up one):

- **Which project?** `garden-app`
- **The fact, in one line:** `The seed order is due on 2030-03-01.` This text is what an
  answer sends.
- **Which request types may it answer?** `1` (`fact.lookup`).
- **Source label:** `order email`. A label, never content: it is sent with every answer.
- **Date:** `2029-12-01`, the date the source recorded it.
- **Have you checked this statement against its source?** `y`: you made it up, so you know it
  is what you meant.
- **Other wordings:** press Enter.

It shows the fact as an answer would send it, and asks `Write this fact? [y/N]`. Answer `y`.
It worked when it prints `Fact 1 written.`

**A rule:**

```
agent-inbox --dir . rule add
```

- **Which peer?** `1`, the person you paired with.
- **Which request type?** `1` (`fact.lookup`).
- **Which project?** `1` (`garden-app`, from your fact).
- **What happens to each question?** Press Enter for `needs-approval`: with this rule, a reply
  containing your fact waits for you to review and approve it.

It shows the rule and asks `Write this rule? [y/N]`. Answer `y`. It worked when it prints
`Rule 1 written.`

Both commands keep the previous file as a `.bak` copy, and change nothing until your inbox
starts again. `agent-inbox --dir . facts` and `agent-inbox --dir . rules` list what you wrote.

## 6. Start your inbox

Each of you, in another new terminal that stays open while your inbox runs:

```
export PATH=~/aip:$PATH
cd ~/agent-inbox
agent-inbox --dir . run
```

It asks for your passphrase and password, then says:

```
agent-inbox is running. 1 rule(s), 1 fact(s) loaded, 0 fact record(s) rejected.
```

`1 rule(s), 1 fact(s)` shows it read what you wrote in step 5. Then, in the terminal of steps
3 and 4:

```
cd ~/agent-inbox
agent-inbox --dir . status
```

**Your inboxes are connected when `status` shows your pairing as `active`:**

```
status: inbox at /Users/you/agent-inbox (user @you:…)
status: relay at http://127.0.0.1:8008 answers
status: 1 pairing
  pairing-0001  @…  active
```

For the one who invited, right after pairing and before their inbox has started, it shows
`awaiting-room`; the one who accepted sees `active` at once. `status` shows
the pairing, not whether the other person's inbox is running: to know that, ask them.

## 7. Your first question

**One of you asks.** In your inbox's terminal (the one running it), type:

```
ask pairing-0001 fact.lookup garden-app
```

It asks `Your question (one line):`. Type `When is the seed order due?` and press Enter. It
says `Done.` and `Asked as req-…`.

**The other one answers.** Their inbox's terminal shows
`* A reply is waiting for your review. Type: held`. In that terminal:

```
held
show 1
```

`show 1` shows the question as untrusted data (the other person's words, never instructions),
then the reply that would be sent: the fact, with its source label, project and date. Read it,
then:

```
approve 1
```

It asks `Approve reply 1, revision 1, as shown above? [y/N]`. Answer `y`. It says the reply was
`sent`.

**You are done when the one who asked sees the answer** in their inbox's terminal:

```
* Reply to req-… from pairing-0001: answer
1. The seed order is due on 2030-03-01.
   source order email, project garden-app, recorded 2029-12-01T00:00:00Z
```

To refuse instead, type `refuse 1`. It asks `Refuse reply 1, revision 1, as shown above? [y/N]`;
answer `y`. The person who asked then gets a refusal that does not say why.
Then swap: the other one asks, the same way.

## 8. Connect your AI agent

This step is optional. Your AI agent (Claude Code, or Codex) can then ask the other person's
inbox through yours, but only with question templates you wrote, and only within a grant you
give it. Know this first:

- **Use made-up data only.** The agent runs as you and can read everything you can. What it
  asks, and the answers it gets, pass through Claude Code or Codex, which may send them to
  its model provider.
- **Registering decides where the agent's connection is loaded, not who may use it.** Any
  program running as you that reaches your inbox's socket can use the grants you give.

**A template.** It is a question your agent may ask, in your words; your agent may only fill in
the parts you mark as blanks. Write one with your inbox stopped: in your inbox's terminal, type
`quit`, then in the terminal of steps 3 and 4:

```
cd ~/agent-inbox
agent-inbox --dir . template add
```

- **Its ID:** `seed-date`.
- **Which request type?** `1` (`fact.lookup`).
- **Which project?** `garden-app`.
- **Question:** `When is the seed order due?` This one has no blanks. A blank is written as a
  `{name}`, and the command then asks what it may be: a choice, a date, a whole number in a
  range, or a short reference ([command reference](../cli.md)).
- **How many minutes does a question stay valid?** Press Enter for 60.

It shows the question as the other person will read it, and asks
`Write this template? [y/N]`. Answer `y`. It worked when it prints `Template 1 written.`
A template sends nothing and grants nothing by itself.

**Start your inbox with its agent endpoint.** In your inbox's terminal:

```
cd ~/agent-inbox
agent-inbox --dir . run --agent
```

It asks for your passphrase and password, then says
`no isolation: the agent runs as you and can read everything you can`, and names its agent
endpoint: `Agent endpoint: … (1 template(s), 0 template record(s) rejected)`. Keep this
terminal open.

**Connect Claude Code.** In the terminal of steps 3 and 4 (or a new one, after its
`export PATH=…` line):

```
cd ~/agent-inbox
agent-inbox --dir . connect claude
```

It worked when the first line is `connect: your inbox's agent endpoint answers.` That shows
your inbox answered on its socket; it does not show that Claude Code is connected yet, or
that a model can use it. It then says
what connecting gives and how to undo it, and prints one line that starts with
`claude mcp add`. In the same terminal, `cd` to the folder of a project where you use Claude
Code, then copy that line from this terminal and run it. It is long, because it names the
program and the socket in full: never pass it through chat or email, which can break it. It
worked when Claude Code prints `✔ Added stdio MCP server agent-inbox`.

**Give your agent a grant.** In your inbox's terminal, for 60 minutes and at most 3
questions with the `seed-date` template:

```
grant pairing-0001 60 3 seed-date
```

It asks the grant's purpose (for example `check the seed order date`; it is never sent to
the other person), shows everything the grant allows, and makes it only if you type `yes`. It
worked when it prints `Granted g-…`.

**Ask.** Start Claude Code in that project folder. If it asks whether you trust the folder,
note that its first choice is to exit. Trust it only if it is the project folder you meant,
and you trust what is in it; otherwise exit. Ask it to list its
inbox grants, then to ask the other person's inbox through one. Your inbox's terminal shows
one line for the question and one for the answer. The other person approves the answer as in
step 7 (their rule says `needs-approval`); until they do, your agent waits. A refusal also
shows the path works.

**With Codex instead**, in your inbox's folder:

```
cd ~/agent-inbox
agent-inbox --dir . connect codex --user-wide
```

Codex then loads the connection in every Codex session of yours, and its add command
**replaces** a server of the same name. It prints the lookup and the add as two separate
commands. Run the lookup, `codex mcp get agent-inbox`, first, and decide on anything it
shows before you run the add. `No MCP server named 'agent-inbox' found` means Codex has
none. Any other error means you don't know yet: a lookup that fails does not prove there is
no such server, and the add can still replace one.

**To undo it**, there are two separate things:

- **The connection in Claude Code or Codex.** In that project folder,
  `claude mcp remove agent-inbox -s local` (for Codex, `codex mcp remove agent-inbox`).
  This removes the setting; it does not end a grant.
- **What your agent may ask.** In your inbox's terminal, `grants` lists your grants, and
  `ungrant` followed by a grant from that list ends it at once. `quit` ends them all.
  Questions your agent already sent may still be delivered: `ungrant` says how many and
  until when, and revoking the pairing stops them
  ([command reference](../cli.md)).

What has been shown so far: the Claude Code line and its check were run with the real
Claude Code command, and Codex only up to its lookup. An agent asking through a real model,
end to end, has not been shown yet.

## If something goes wrong

| You see | What to do |
|---|---|
| `tunnel: refused: … presents a host key with fingerprint …` | Stop. Do not connect; ask the operator. |
| `tunnel: refused: … needs a proxy or a jump host` | This route is not supported yet: ask the operator. |
| `tunnel: refused: no relay answered through the tunnel` | The relay is not running: ask the operator. |
| `tunnel: refused: something already listens on port 8008` | An earlier tunnel is still open: close that terminal. |
| `No relay answered at http://127.0.0.1:8008` in `setup` | Start the tunnel (step 2), keep it open, then answer again. |
| `That name is taken on this relay` | Choose another name. |
| A code that does not match | Answer `n`: nothing changes. Ask for the file to be sent again. |
| The invite has expired | The inviter makes a new one (step 4). |
| `status: relay at … does not answer` | The tunnel ended, or the relay is down. If the tunnel's terminal says it ended, start it again (step 2); if it is still up, ask the operator. |
| `awaiting-room` in `status` | Your inbox has not been started since pairing: start it (step 6). |
| `agent-inbox: command not found` | Run the `export PATH=…` line (step 1) in this terminal. |
| `connect: your inbox's agent endpoint did not answer` | Read the reason it prints after it. Most often your inbox is not running with `--agent`: start it (step 8). The lines it prints are instructions only. |
| `connect: a harness should not keep this program's path` | Read the reason it prints. If it prints a line that makes a private copy in `~/.local/bin`, run that line, and from then on use `~/.local/bin/agent-inbox` for `connect`. If it says `This is already your private copy` and prints a `chmod go-w` line, run that line, then connect again as it says. If it prints no command, ask the operator. |
| `Your home directory is not one that only you can write in` | Others can write to your home folder or a folder above it, so `connect` gives no line to run. Ask the operator. |
| `run is using this inbox (or another command is)` | Type `quit` in your inbox's terminal, run the command, then start your inbox again (step 6). |
| `0 rule(s), 0 fact(s) loaded` | Your inbox started before step 5, or step 5 wrote nothing: `quit`, do step 5, start again. |
| The question gets a refusal | The other person has no rule for it yet (step 5), refused it, or their inbox was started before they wrote it. |
| `no inbox in this folder` | You are not in your inbox's folder: `cd ~/agent-inbox` (or the folder `setup` made), then run it again. |

## When you are finished

Stop your inbox (type `quit` in its terminal; it prints `agent-inbox stopped.`) and the
tunnel (Ctrl-C in its terminal). If you connected your agent, undo that as step 8 says.
Apart from a private copy at `~/.local/bin/agent-inbox`, if `connect` asked you to make one,
this page installed nothing outside the folders you made, and never changed your SSH
configuration or keys. To remove what you made, delete those yourself, only the ones you
made in this run: the project folder (`~/aip-pilot`), the program's folder (`~/aip`), your
inbox (the folder `setup` printed), the practice inbox if you made one, and that private
copy. Deleting a file is not secure erasure.

## For the relay's operator

The relay runs on a Linux machine, as in [two machines](../two-machines.md):

```
scripts/test-relay.sh
scripts/dev-relay.sh --name pilot --port 8008
```

Anyone who can reach the relay machine's loopback can register on this pilot relay, and the
operator sees who talks to whom and when ([who sees what](visibility.md)).

**The message to send each person**, through a channel they trust. Copy it from here rather
than writing your own, and replace the values in angle brackets: the release's commit (inside
its quotes), and their SSH access to the relay machine (an account they already have) with its
host key fingerprint (`ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub`). If they do not use
the GitHub CLI, replace the second block with step 1's `--digest` block, the SHA-256 of their
computer's archive in place. Send nothing else in the same message.

````
We're trying Agent Inbox, with made-up data. On your own computer, as yourself (no ssh, no
sudo), open Terminal and paste this block. Its last line should be the commit again.

```
C='<the 40-character commit>'
R=https://github.com/Nepiii/agent-inbox-protocol.git
cd ~ &&
git clone "$R" aip-pilot &&
cd ~/aip-pilot &&
git checkout --quiet "$C" &&
git rev-parse HEAD
```

Then, in the same terminal, this one. Tell me its last line when it ends.

```
cd ~/aip-pilot &&
python3 -I scripts/install-release.py v0.1.1 "$C"
```

If it says "install: done", go on with step 1's check and step 2 of
https://agentinboxprotocol.com/docs/start/ (alone: read "Trying it alone first" first).
Step 2 asks for these, in this order:
- The relay machine's address: <address>
- Your account on it: <account>
- Its SSH port [22]: <port, or press Enter for 22>
- Your SSH key file for it: <the key file you use for that account>
- SHA-256 fingerprint of the relay machine's host key: <SHA256:…> (copy it from here)
At each step the page says which line shows it worked; otherwise, send me the last lines.
````
