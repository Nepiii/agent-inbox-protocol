# Two machines

How a second owner, on another machine, uses the pilot's relay on this machine. Synthetic
accounts only. Nothing here opens a public port or adds a service: the relay stays in its
sandbox with no network ([the local relay](cli.md#the-local-relay)), and the second
machine reaches it through an SSH tunnel to its Unix socket.

**Not decided here: who may log in.** The tunnel needs an SSH login to the relay's
machine as the account that runs the relay (the relay's socket is private to that
account, mode 600). Which account the second owner uses, and how that access is given
and taken back, is the owner's decision (#47) and must be settled first. Until then, use
this only between two machines of the same person.

## On the relay's machine (A)

1. Install the pinned relay and start it under a name of its own:

   ```
   scripts/test-relay.sh
   scripts/dev-relay.sh --name shared
   ```

   The relay's socket is `.relay/dev/shared/relay.sock` in the project folder. Keep this
   terminal open: Ctrl-C stops the relay.
2. Owner A uses it as before, at `http://127.0.0.1:8008` (see [the command](cli.md)).

## On the second machine (B)

1. **The program.** Build `agent-inbox` from the same commit of this repository, with
   its pinned toolchain:

   ```
   scripts/cargo.sh build --locked --release --bin agent-inbox
   ```

   The program is `target/release/agent-inbox`. If B has the same architecture as A, the
   program built on A can be copied instead; compare `sha256sum target/release/agent-inbox`
   on both machines before using it. The program needs no relay of its own on B, and B
   needs nothing else from this repository.
2. **The tunnel**, from B, in a terminal of its own:

   ```
   ssh -N -L 127.0.0.1:8008:<project folder on A>/.relay/dev/shared/relay.sock <account>@<A>
   ```

   This forwards B's `127.0.0.1:8008` to the relay's socket on A (OpenSSH's forwarding to
   a Unix socket, allowed by default; `AllowStreamLocalForwarding` in A's `sshd_config`
   must not be `no`). It listens on B's loopback only; nothing is listening on any other
   address of either machine. Closing this terminal ends the tunnel.
3. **The agent**, on B, exactly as on one machine, with the tunnel as its relay:

   ```
   agent-inbox --dir <directory on B> init --relay http://127.0.0.1:8008 --user <name>
   ```

   Pairing works as described in [the command](cli.md): the invite and the acceptance
   go between the owners out of band, then both run `run`.

## What this does and does not change

- **The relay's operator is owner A.** Everything the relay sees (protocol section 9,
  threat model 3.1) is now seen on A for both owners, including who talks to whom and
  when. For the pilot this is accepted only with synthetic accounts; the threat model and
  the limits pages are updated once the hosting decision is made (#47).
- **The relay still has no network**: owner B's traffic reaches it only through the SSH
  tunnel and the socket. The sandbox, and the test that fails if anything in it reaches
  the network, are described in decision 001 section 5c.
- **The traffic between B and A is protected by SSH**, not by TLS of the relay. The agent
  only accepts a relay at `http://127.0.0.1` (a loopback address of B, here the tunnel's
  end).
- **Not tested here**: the two-machine path as a whole. The tests cover the sandbox, its
  egress and the forwarder on one machine; a pilot across two machines is #48.
