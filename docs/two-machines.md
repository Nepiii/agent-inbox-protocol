# Two machines

This page shows how a second owner, on another machine, uses the relay of the pilot. It
is for **synthetic accounts and data only**, on two machines of the project's owner, with
no untrusted workload running on either.

There is **no public port, no firewall change and no new service**. The relay stays on
the first machine in its sandbox, which has no network of its own
([the local relay](cli.md#the-local-relay)), and is reachable there only at
`127.0.0.1`. The second machine reaches it through an SSH tunnel to that address, over
SSH access its owner already has. Any new account, key or change to the SSH server is
not part of this page: it goes to the project lead first.

**What runs where**

| | Machine A (Linux, the relay's machine) | Machine B (the second owner's machine) |
| --- | --- | --- |
| Relay | The pinned relay in its sandbox, plus the forwarder on `127.0.0.1:<port>` | None |
| Owner | Owner A: `agent-inbox run` | Owner B: `agent-inbox run` |
| Agent | The agent requester (configuration C) with its bridge | None in this pilot |
| Tunnel | Nothing new: the SSH server already there | One `ssh` process in the foreground |

Machine B can be a Mac on Apple silicon (the program comes from CI, below) or a Linux
machine (built from source).

## On machine A

1. Install the pinned relay, and start it under a name and port of its own for the pilot:

   ```
   scripts/test-relay.sh
   scripts/dev-relay.sh --name pilot --port 8008
   ```

   Keep this terminal open: Ctrl-C stops the relay. Before it says
   `local relay ready`, the script has checked that the port was free, that the only
   listener on it is its own forwarder on `127.0.0.1`, and that the relay answers.
2. Owner A and the agent requester use it at `http://127.0.0.1:8008`, as on one machine
   (see [the command](cli.md)).

## On machine B: a private folder for the pilot

Everything of the pilot on machine B goes into one new folder: the program, the
download, the owner's directory and, if one is needed, the pilot's `known_hosts`. It is
private to you, and it is outside any synced folder (on a Mac, not under Desktop,
Documents or iCloud Drive):

```
umask 077
mkdir -m 700 ~/aip-pilot && cd ~/aip-pilot && pwd
```

The folder must be new. If `mkdir` reports that `~/aip-pilot` already exists, stop: do
not use it, and do not delete it unless you have checked that it is an earlier pilot's
folder and nothing else. The teardown deletes this folder, and only this folder.

## On machine B: the program

### A Mac on Apple silicon: from CI

CI builds and tests the program on GitHub's Apple silicon runner, with macOS 14 as its
advertised deployment target (the oldest macOS it is built for). Its tests run on that
runner's own macOS version, which the job's log names, not on macOS 14. For each commit
pushed to `main`, CI starts the build, and only if the build and its checks succeed does
it upload the program, as an artifact of that commit's run: a tar holding exactly two
files, the program `agent-inbox` and its licence notices `THIRD-PARTY-NOTICES`, kept 14
days, named `agent-inbox-macos-arm64-<commit>`. The SHA-256 of the
program is printed in that run's log. The run is the commit's `macos` workflow run; for
commits before that workflow existed, the program was built by the commit's `ci` run.
A pull request's build is never uploaded. If the artifact has expired, a re-run of that
commit's run builds the same commit again.

The program is **unsigned and not notarized**. The SHA-256 shows that the program you
downloaded is the one that job built. It is not a signature, a notarization or an
independent attestation: it rests on GitHub's runner and on this repository's workflow
at that commit.

You need the GitHub CLI (`gh`), signed in. Use the exact `main` commit the project names
for the pilot (`<commit>` below):

1. **Find the run that built that commit's program, and check it.** The artifact's name
   includes the commit, so look it up by name. This must print exactly one line: a run
   ID, then the commit, then `false` (not expired):

   ```
   gh api 'repos/Nepiii/agent-inbox-protocol/actions/artifacts?name=agent-inbox-macos-arm64-<commit>' \
     --jq '.artifacts[] | "\(.workflow_run.id) \(.workflow_run.head_sha) \(.expired)"'
   ```

   Then check that run: its head must be the commit, its branch `main`, its event `push`,
   its conclusion `success`, and its workflow `macos` (or `ci`, for a commit from before
   the `macos` workflow existed):

   ```
   gh run view <run ID> -R Nepiii/agent-inbox-protocol --json headSha,headBranch,event,conclusion,workflowName
   ```

   If there is no line, or more than one, or any value differs, stop.

2. **Download its artifact, by run ID and name:**

   ```
   gh run download <run ID> -R Nepiii/agent-inbox-protocol \
     -n agent-inbox-macos-arm64-<commit> -D ~/aip-pilot/download
   ```

3. **Look inside the tar before you unpack it.** It must hold exactly two lines: a
   regular file named `THIRD-PARTY-NOTICES` (the licence notices) and a regular
   executable file named `agent-inbox`. Then unpack only the program:

   ```
   tar -tvf ~/aip-pilot/download/agent-inbox-macos-arm64.tar
   mkdir ~/aip-pilot/bin
   tar -xf ~/aip-pilot/download/agent-inbox-macos-arm64.tar -C ~/aip-pilot/bin agent-inbox
   ```

4. **Check its architecture and its SHA-256 before running it.** The first command
   prints `arm64`. The second must print the same SHA-256 as the line the third finds
   in that run's log:

   ```
   lipo -archs ~/aip-pilot/bin/agent-inbox
   shasum -a 256 ~/aip-pilot/bin/agent-inbox
   gh run view <run ID> -R Nepiii/agent-inbox-protocol --log | grep 'agent-inbox sha256:'
   ```

5. **If any check fails, or macOS refuses to run the program, stop.** Do not remove
   the quarantine attribute and do not bypass Gatekeeper. Agree a supported alternative
   with the project first, such as a local build from the same commit.

### A Linux machine: from source

Build the program from the same commit, with its pinned toolchain
(`scripts/dev-toolchain.sh`, then
`scripts/cargo.sh build --locked --release --bin agent-inbox`). The program is
`target/release/agent-inbox`. It needs no relay of its own.

## On machine B: the tunnel

1. **The port must be free.** This prints nothing on a Mac (on Linux, use
   `ss -Hltn 'sport = :8008'`):

   ```
   lsof -nP -iTCP:8008 -sTCP:LISTEN
   ```

2. **A one-off SSH configuration for the pilot.** The tunnel uses only this file, given
   with `-F`. With `-F`, `ssh` reads neither your own nor the system's SSH
   configuration, so nothing set there for any host applies: no proxy or jump host, no
   background mode, no other forwarding and no other host-key source. Write it to
   `~/aip-pilot/ssh_config`, filling in A's address, your existing account, SSH port and
   key for A:

   ```
   Host aip-pilot-relay
       HostName <A's address>
       User <account>
       Port <A's SSH port>
       IdentityFile <the key you already use for A>
       IdentitiesOnly yes
       UserKnownHostsFile ~/aip-pilot/known_hosts
       GlobalKnownHostsFile /dev/null
       KnownHostsCommand none
       StrictHostKeyChecking yes
       UpdateHostKeys no
       VerifyHostKeyDNS no
       CheckHostIP no
       ProxyJump none
       ProxyCommand none
       ForkAfterAuthentication no
       SessionType none
       RequestTTY no
       ControlMaster no
       ControlPath none
       ForwardAgent no
       ForwardX11 no
       GatewayPorts no
       PermitLocalCommand no
       AddKeysToAgent no
       ExitOnForwardFailure yes
       LocalForward 127.0.0.1:8008 127.0.0.1:8008
   ```

   What this file does:
   - `LocalForward` is the only forward: B's `127.0.0.1:8008` to the forwarder at A's
     `127.0.0.1:8008`.
   - `StrictHostKeyChecking yes` with the pilot's own `known_hosts`, no global file and
     no other host-key source: `ssh` connects only to the host key checked in step 3, and
     with `UpdateHostKeys no` it writes no key anywhere.
   - `ProxyJump none` and `ProxyCommand none`: a direct connection only.
   - `ForkAfterAuthentication no`, `SessionType none`, `ControlMaster no` and
     `ControlPath none`: one process, in the foreground, with no shell and no shared
     connection.
   - Agent and X11 forwarding are off, and so are `GatewayPorts` and local commands.
   - `ExitOnForwardFailure yes` stops `ssh` if it cannot listen on the port. It does not
     show that A's side answers; step 6 does.

   Use only the SSH access you already have. If the direct connection doesn't work
   without something else (a jump host, another account or key, a change on A's server
   such as `AllowTcpForwarding`, which is on by default), stop: anything new goes to the
   project lead first.

3. **A's host key, in the pilot's `known_hosts`.** Get A's host key fingerprint through
   a channel you already trust. Then put A's key in `~/aip-pilot/known_hosts`, copied
   from your own `known_hosts` if you already connect to A, or read from A otherwise
   (for a port other than 22, the name is `'[<A's address>]:<port>'`):

   ```
   ssh-keygen -F '<A's address>' -f ~/.ssh/known_hosts | grep -v '^#' > ~/aip-pilot/known_hosts
   # or, if A is not in it:
   ssh-keyscan -p <A's SSH port> -t ed25519 '<A's address>' > ~/aip-pilot/known_hosts
   ssh-keygen -lf ~/aip-pilot/known_hosts
   ```

   The last command must print exactly the fingerprint you got through the trusted
   channel. If it doesn't, stop. Your own `known_hosts` is only read, never changed.

4. **Check the configuration `ssh` will actually use, then start the tunnel.** The
   check prints the effective settings of this exact invocation:

   ```
   ssh -G -F ~/aip-pilot/ssh_config aip-pilot-relay \
     | grep -E '^(proxyjump|proxycommand|forkafterauthentication|sessiontype|controlmaster|controlpath|forwardagent|forwardx11|gatewayports|permitlocalcommand|stricthostkeychecking|updatehostkeys|verifyhostkeydns|userknownhostsfile|globalknownhostsfile|knownhostscommand|exitonforwardfailure|localforward|remoteforward|dynamicforward) '
   ```

   - It must show exactly one `localforward [127.0.0.1]:8008 [127.0.0.1]:8008`, and no
     `remoteforward` or `dynamicforward` line.
   - `proxyjump`, `proxycommand` and `knownhostscommand` must not appear (unset), or
     show `none`.
   - These must appear exactly so: `forkafterauthentication no`, `sessiontype none`,
     `controlmaster false`, `forwardagent no`, `forwardx11 no`, `gatewayports no`,
     `permitlocalcommand no`, `stricthostkeychecking true`, `updatehostkeys false`,
     `verifyhostkeydns false`, `exitonforwardfailure yes`,
     `globalknownhostsfile /dev/null`, and `userknownhostsfile` naming
     `known_hosts` in your pilot folder.

   If any line differs, stop. Then start the tunnel in a terminal of its own, in the
   foreground. Closing this terminal (or Ctrl-C) ends it:

   ```
   ssh -N -F ~/aip-pilot/ssh_config aip-pilot-relay
   ```

   Do not add `-g`, `-R`, `-D` or `-f`, and do not add this host to your own SSH
   configuration.

5. **The listener is the tunnel's.** This must show only that `ssh` process, on
   `127.0.0.1:8008` (IPv4 loopback: no `*`, no `[::1]`):

   ```
   lsof -nP -iTCP:8008 -sTCP:LISTEN
   ```

6. **The relay answers through it, with no proxy.** The answer is a JSON object
   listing `versions`. Do this before you type anything into the owner's program:

   ```
   curl -fsS --noproxy '*' http://127.0.0.1:8008/_matrix/client/versions
   ```

7. **If the tunnel ends** while the owner's program runs, stop the program (Ctrl-C).
   Repeat steps 1, 4, 5 and 6 before starting it again.

## On machine B: the owner

The owner's directory is a new folder in the pilot folder. The relay is the tunnel's
end:

```
~/aip-pilot/bin/agent-inbox --dir ~/aip-pilot/owner init --relay http://127.0.0.1:8008 --user <synthetic name>
```

**Known issue in 0.1.0** ([#TODO(release): the issue number](https://github.com/Nepiii/agent-inbox-protocol/issues/TODO(release): the issue number)): If `init` fails, retry in a new, empty folder. Retrying in the same folder can register the relay account and then fail locally without creating an inbox. If that already happened, the account name may now be taken; use a different name or contact the relay operator.

Pairing works as described in [the command](cli.md), by files and codes:

- Owner A runs `pair invite --out invite.aip` and sends the file to owner B by any
  channel (email, chat, AirDrop).
- Then they call each other, or meet, and A reads B the code it printed. B runs
  `pair accept` with the file's full path (for example in Downloads), compares the code
  it shows, and answers `y` only if every digit matches.
- B sends back `acceptance.aip` and reads its code to A on the same call. A runs
  `pair confirm` with that file and compares the same way.
- Then both run `run`, each in a terminal that stays open.

Never read a code in the same chat or email that carried the file: whoever could change
the file there could change the code too.

- The account password and the store's passphrase are asked on the terminal, with echo
  off. Type them only at that prompt, in a real terminal that is not recorded.
- Never put them on the command line, in a variable, through the clipboard or in a saved
  transcript.
- Both are synthetic: never one you use anywhere else, and no real Keychain or account.

## What is stored on machine B

Everything below is in the pilot folder:

| What | Where | Protected by |
| --- | --- | --- |
| Configuration (relay, user, device) | `owner/config.json` | Plain text: only the private folder's permissions |
| Owner's rules and facts | `owner/rules.json`, `owner/facts.json` | Plain text: only the private folder's permissions |
| Markers, pairing and replay state | `owner/markers.json`, `owner/state.json` (and `state.json.tmp` while it is written or if a write was interrupted) | Plain text: only the private folder's permissions |
| Matrix crypto store: keys and queued events | `owner/crypto/` | Its keys and queued events are values the library encrypts with the store's passphrase (the queued events are already end-to-end encrypted). The database file itself is not encrypted as a whole: its structure and anything not encrypted that way are readable. |
| The program, the download, the pilot's SSH configuration and `known_hosts` | `bin/`, `download/`, `ssh_config`, `known_hosts` | Plain files: only the private folder's permissions |

- Held replies and approvals are kept in memory only.
- The program reads the password and passphrase from the terminal; it writes neither to
  the Keychain.
- **Not established here:** what macOS, backups, crash reports or other software keep.
  What this table states is the program's own behaviour, and only that.

## What this protects, and what it does not

- **Loopback is local, not private.** While the tunnel is up, any process and any
  account on B can reach `127.0.0.1:8008`. On A, likewise, any local account can reach
  the forwarder's port.
- **The local HTTP legs are plain text, including the Matrix login.** On B that is the
  program to the tunnel; on A it is the forwarder to the relay. This is acceptable only
  because every account is synthetic.
- **SSH protects the leg between B and A.** Matrix end-to-end encryption protects the
  messages between the paired owners.
- **Neither hides what the relay sees.** The relay sees who talks to whom, when, and how
  much (protocol section 9, threat model 3.1). Neither protects a machine that is
  already compromised.
- **The relay's operator is owner A.** Everything the relay sees about both owners is
  seen on A.

## Taking it down

Do this in order. Note pass or fail for each check, and say so if a check was
inconclusive.

1. **Stop both owners' programs and the agent's bridge** (Ctrl-C).
2. **On B, end the tunnel** (Ctrl-C in its terminal). Check:
   `lsof -nP -iTCP:8008 -sTCP:LISTEN` prints nothing.
3. **On A, stop the relay** (Ctrl-C in its terminal, which prints `local relay stopped`).
   Check that nothing listens on the port any more (`ss -Hltn 'sport = :8008'` prints
   nothing).
4. **On A, delete the pilot relay's data**, that name only:
   `scripts/dev-relay.sh --name pilot reset`. It prints `local relay data deleted`, and
   `.relay/dev/pilot` is gone.
5. **Delete the pilot folders.**
   - On B: `~/aip-pilot`, the folder this pilot created (the program, the download, the
     owner's directory, and the pilot's `ssh_config` and `known_hosts`). Nothing outside
     it was written for the pilot.
   - On A: the synthetic owners' directories of the pilot.
6. **Leave everything else as it was:** existing owner files, `known_hosts`, keys,
   credentials and SSH configuration. If any access was issued only for this run, its
   owner revokes it.

Deleting a file is not secure erasure: copies in backups or snapshots are not covered.

## Instead of the tunnel: a relay you run over HTTPS

Everything above keeps the relay off the network. If you run a relay yourself that is
reached over HTTPS, with a certificate for its name, machine B can use it directly, with
no tunnel. That relay is then reachable from the network, which the setup above avoids:
deciding that, and how to run and expose it, is yours (or your project lead's), and this
page does not cover it. The relay software is free to run yourself; the project runs no
free public relay. What a remote relay changes, for whoever is on the network path and
for the relay's operator, is in the [threat model](spec/v0.1/threat-model.md).

What the relay must offer, as [A relay over HTTPS](cli.md#a-relay-over-https) describes:

- one origin, `https://<name>` or `https://<name>:<port>`, with no path: the relay's
  client API answers there;
- TLS 1.2 or 1.3, with a certificate that names that host and is valid now;
- no redirect to anywhere else: a redirect is not followed;
- **the registration `setup` and `init` use.** They create each owner's account with
  Matrix's simplest registration step (`m.login.dummy`), and nothing else. Today this
  path is therefore only for a controlled test relay that you run and that accepts that
  step. An invite-only relay (registration by invitation or token), and making an inbox
  from an account that already exists, are not supported yet. Do not open public sign-up
  on a relay to get around this.

**Both owners use the same relay.** Relays here do not talk to each other, so both
owners need accounts on this one relay. Machine A's owner makes their inbox on it too,
with the same `setup` or `init` and its `https://` address below, instead of the
loopback relay and tunnel described above.

On each machine, with the program installed as above:

- `agent-inbox setup`, and give the relay's address when it asks, for example
  `https://relay.example.org`. A certificate from a public CA is checked against the
  machine's own trust store; nothing else is needed.
- If the relay's certificate comes from a private CA, make the inbox with `init`
  instead, and give the CA:
  `agent-inbox --dir <folder> init --relay https://relay.example.org --user <name> --relay-ca ca.pem`.
  **Known issue in 0.1.0** ([#TODO(release): the issue number](https://github.com/Nepiii/agent-inbox-protocol/issues/TODO(release): the issue number)): If `init` fails, retry in a new, empty folder. Retrying in the same folder can register the relay account and then fail locally without creating an inbox. If that already happened, the account name may now be taken; use a different name or contact the relay operator.
  You are shown the CA's SHA-256 and asked whether it is the fingerprint the relay's
  operator gave you over a channel you trust. When the operator rotates the CA,
  `agent-inbox --dir <folder> relay-ca replace <new-ca.pem>`.
- `agent-inbox --dir <folder> status` says whether the relay answers. Pairing by files and
  `run` are the same as above, between the two inboxes on this relay.

An inbox stays bound to the relay it was made for: to use another relay, make another
inbox.

## Not tested here

The tests cover the sandbox, its egress and the forwarder on one machine, and CI builds
and tests the macOS program on its own. The path between two machines as a whole is #48.
A relay over HTTPS is tested with a private CA and a local TLS front only: a certificate
from a public CA, and a relay on another machine over HTTPS, are not.
