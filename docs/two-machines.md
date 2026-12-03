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
| Agent | The agent requester (configuration C) with its bridge | None: the agent endpoint and the MCP bridge are Linux-only (#68) |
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
mkdir -m 700 ~/aip-pilot
cd ~/aip-pilot
```

## On machine B: the program

### A Mac on Apple silicon: from CI

CI builds and tests the program on GitHub's Apple silicon runner, for macOS 14 and
later. For each commit on `main` it uploads the program as an artifact of that commit's
`ci` run: a tar holding only `agent-inbox`. The SHA-256 of the program is printed in
the `macos` job's log.

The program is **unsigned and not notarized**. The SHA-256 shows that the program you
downloaded is the one that job built. It is not a signature, a notarization or an
independent attestation: it rests on GitHub's runner and on this repository's workflow
at that commit.

You need the GitHub CLI (`gh`), signed in. Use the exact `main` commit the project names
for the pilot (`<commit>` below):

1. **Find that commit's run, and check it.** Its event must be `push`, its head the
   commit, and its conclusion `success`:

   ```
   gh run list -R Nepiii/agent-inbox-protocol --workflow ci --commit <commit> --event push \
     --json databaseId,headSha,event,conclusion
   ```

2. **Download its artifact, by run ID and name:**

   ```
   gh run download <run ID> -R Nepiii/agent-inbox-protocol \
     -n agent-inbox-macos-arm64-<commit> -D ~/aip-pilot/download
   ```

3. **Look inside the tar before you unpack it.** It must hold exactly one line, a
   regular executable file named `agent-inbox`. Then unpack only that:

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

2. **A's host key.**
   - If you already connect to A over SSH, its key is already in your `known_hosts`;
     add nothing.
   - Otherwise, get A's host key fingerprint through a channel you already trust,
     write the key to a pilot-only file, compare the fingerprints, and add
     `-o UserKnownHostsFile=~/aip-pilot/known_hosts` to the command in step 4:

     ```
     ssh-keyscan -t ed25519 <A> > ~/aip-pilot/known_hosts
     ssh-keygen -lf ~/aip-pilot/known_hosts
     ```

3. **Check what your SSH configuration adds.** This must print nothing: no forwarding
   is configured for A, so the command below adds the only one:

   ```
   ssh -G <account>@<A> | grep -iE '^(localforward|remoteforward|dynamicforward) '
   ```

4. **Start the tunnel**, in a terminal of its own, in the foreground. It forwards B's
   `127.0.0.1:8008` to the forwarder at A's `127.0.0.1:8008`, and nothing else:

   ```
   ssh -N -a -x \
       -o ExitOnForwardFailure=yes -o StrictHostKeyChecking=yes \
       -o GatewayPorts=no -o ControlMaster=no -o ControlPath=none \
       -o PermitLocalCommand=no \
       -L 127.0.0.1:8008:127.0.0.1:8008 <account>@<A>
   ```

   - `-a` and `-x` turn off agent and X11 forwarding.
   - `ExitOnForwardFailure=yes` stops `ssh` if it cannot listen on the port. It does
     not show that A's side answers; step 6 does.
   - `StrictHostKeyChecking=yes` connects only to the host key checked in step 2.
   - `GatewayPorts=no`, `ControlMaster=no` and `ControlPath=none` make sure the
     listener is on the loopback only and no shared or background connection is used.
   - Do not add `-g`, `-R`, `-D` or `-f`, and do not put this forward in an SSH
     configuration file.
   - A's SSH server must allow TCP forwarding (`AllowTcpForwarding`, on by default). If
     `ssh` stops because it does not, stop there: changing A's server goes to the
     project lead.

   Closing this terminal (or Ctrl-C) ends the tunnel.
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
   Repeat steps 1 and 4 to 6 before starting it again.

## On machine B: the owner

The owner's directory is a new folder in the pilot folder. The relay is the tunnel's
end:

```
~/aip-pilot/bin/agent-inbox --dir ~/aip-pilot/owner init --relay http://127.0.0.1:8008 --user <synthetic name>
```

Pairing works as described in [the command](cli.md). The invite and the acceptance go
between the owners out of band, then both run `run`.

- The account password and the store's passphrase are asked on the terminal, with echo
  off. Type them only at that prompt, in a real terminal that is not recorded.
- Never put them on the command line, in a variable, through the clipboard or in a saved
  transcript.
- Both are synthetic: never one you use anywhere else, and no real Keychain or account.

## What is stored on machine B

Everything below is in the pilot folder:

| What | Where | Protected by |
| --- | --- | --- |
| Configuration (relay, user, device) | `owner/config.json` | Nothing: plain text |
| Owner's rules and facts | `owner/rules.json`, `owner/facts.json` | Nothing: plain text |
| Markers, pairing and replay state | `owner/markers.json`, `owner/state.json` | Nothing: plain text |
| Matrix crypto store, and queued events (already encrypted) | `owner/crypto/` | The store's passphrase |
| The program, the download, the pilot's `known_hosts` if any | `bin/`, `download/`, `known_hosts` | Nothing: plain files |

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
   - On B: `~/aip-pilot` (the program, the download, the owner's directory and the
     pilot's `known_hosts`).
   - On A: the synthetic owners' directories of the pilot.
6. **Leave everything else as it was:** existing owner files, `known_hosts`, keys,
   credentials and SSH configuration. If any access was issued only for this run, its
   owner revokes it.

Deleting a file is not secure erasure: copies in backups or snapshots are not covered.

## Not tested here

The tests cover the sandbox, its egress and the forwarder on one machine, and CI builds
and tests the macOS program on its own. The path between two machines as a whole is #48.
