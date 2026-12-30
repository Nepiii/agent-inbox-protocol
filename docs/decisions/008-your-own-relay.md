# Decision 008: your own relay in one command

Status: **accepted**, 2026-12-10, with Decision 006 (the owner chose B). Built in #203, and
rehearsed on a real server the same day: the record and its findings are below. Issue #198,
roadmap 0.2. Synthetic data only.

> **Which script to use.**
>
> - **You run a relay already:** go on managing it with the script of the version that installed it. Do not run a newer
>   script on it. If that is v0.2.1, read [issue #313](https://github.com/Nepiii/agent-inbox-protocol/issues/313) before you
>   use its `rollback`.
> - **You set up a new test relay:** use a clean Git clone checked out at the tag `v0.3.0`. `scripts/own-relay.py` needs
>   `scripts/relay-guard.py` beside it. Nobody can register before `registration-activate` has succeeded, and then only with
>   a valid invitation.
>
> The registration guard, `invite --batch` and `uninvite --all` are previews: use them with made-up data only. An inbox of
> version 0.2.x can't take a block of invitations.

The free path must not depend on the project. Anyone who can rent a small Linux server and
point a DNS name at it should be able to run their own relay in under 15 minutes, with one
reviewed command. The project's pilot relay, if the owner approves
[Decision 006](https://github.com/Nepiii/agent-inbox-protocol/pull/178) (still under review,
and nothing launched), would be built with exactly this command.

This card says:
- what the command does, what it pins and owns, and how the relay is configured;
- what must be shown on a real server before the command is published;
- what the relay cannot do.

The relay's facts were checked against the pinned relay itself, Tuwunel 2.1.0: its
configuration reference (`tuwunel-example.toml` at tag `v2.1.0`), and its own admin commands
and console, run on a throwaway database in maintenance mode.

## Who sees what

The inbox's questions and replies are end-to-end encrypted, and the relay cannot read them.
Whoever runs the relay's server can see the rest:
- account passwords at registration and login, and access tokens;
- IP addresses;
- which accounts talk to which, when, how often and how much
  ([who sees what](../guide/visibility.md)).

On your own relay, that is you, and your server's provider. The command changes nothing about
that. It keeps account creation to the people you invite, keeps its logs short, and lets you
restrict who can reach the relay at all.

## The command

`scripts/own-relay.py`, run on the server as root from a clone of the project at a release's
commit (checked the way [install-release](../../scripts/install-release.py) checks its
clone). Debian 12 only, until Ubuntu 24.04 has its own run of the checks at the end.

| Subcommand | What it does |
|---|---|
| `install <name> --allow-from <address>…` | Turns a fresh server into the relay at `https://<name>`, **restricted**: the relay answers only those addresses. A first install must be restricted. |
| `install` (again) | Brings the files it owns back to the reviewed content, keeping the stored access mode, the data and the accounts. Leaving out `--allow-from` never opens the relay. |
| `open` | The explicit, separate step that lets any address reach the relay. It asks for the name, typed back. |
| `restrict --allow-from <address>…` | Back to restricted, at once. |
| `invite [--days <n>]` | One single-use invitation (a registration token), valid 7 days unless said otherwise. |
| `invite --batch <n> [--days <n>]` | **Since 0.3.0.** 2 to 20 single-use invitations in one block, valid 30 days unless said otherwise, for one person who shares projects (Decision 017): they paste it in their inbox with `add invitations`. It asks before it starts. |
| `invites`, `uninvite <handle>` | Lists invitations by a short handle (never the token), with their uses and expiry; or revokes one by its handle. |
| `uninvite --all` | **Since 0.3.0.** Cancels every unused invitation and turns registration off, in one operation, for a relay whose trial or rehearsal is over (below). It asks for the relay's name, typed back. |
| `registration-activate` | **Since 0.3.0.** Once per server, after `install`: opens guarded registration, so that invitations can be made and used. It refuses, changing nothing, unless the relay, its front (with a valid certificate) and the guard are all shown live to be the installed ones. |
| `registration-reopen` | **Since 0.3.0.** After a quarantine (`status` names it): restarts the relay, proves the earlier run is gone, and opens registration again. Nothing is replayed. Check `accounts` for any made before the stop. |
| `accounts`, `disable <account>` | Lists accounts, or deactivates one (below). |
| `stop`, `start` | The emergency stop, which lasts until `start`; and `start`. |
| `rollback` | After a failed activation: the previous files back, checked, then committed. |
| `status` | Every check below, read-only, one line each. |
| `teardown` | Removes everything the command made, data included, then lists what is left at the provider. |

It never reads or changes anything at the provider (no API keys, no DNS credentials). It never
widens what the provider's own firewall allows.

### Ownership

The command keeps a manifest, `/var/lib/aip-relay/owned.json`, root-only, of everything it
made: the paths, the system users, the units, the nftables table, the journal namespace and the
certificate store. It records each one before making it.
- `install` refuses a server where anything it would make already exists and is not in its
  manifest: another relay, another Caddy, a unit or user of the same name, another nftables
  table that filters input, `ufw` or `firewalld` active. It changes nothing in that case.
- `teardown`, or `install` after a partial failure, works from the manifest only. It never
  removes anything that is not listed. Since 0.3.0: temporary copies are made in folders of the
  command's own (`.tmp`, listed before they are made), so what an interrupted command left there is known
  to be its own. Only before those folders exist, or for a file on another disk, is a temporary copy made
  beside its target; if the command is killed then, that copy is not listed. Anything not listed in its
  folders is kept and named, whatever it is called. That includes what an interrupted 0.2.x command left:
  look at it, and remove it yourself.
- Since 0.3.0: `rollback` puts back only files that are listed, and plain files. It checks all of them
  before it stops or replaces anything; one that is not listed makes it refuse, with nothing changed.

## What `install` does, in order

Nothing is started or reloaded until everything has been staged and checked. A failure at any
point leaves the running state as it was, and says what failed.

1. **Prerequisites,** installed by the operator before anything else, never by the command:
   `git` (for the clone), `nftables`, `zstd` and `curl`. Debian 12's cloud images lack `git` and
   `nftables`. Without them the command stops at once, naming the `apt-get install` line, and
   changes nothing, so the firewall's first state can be recorded before anything changes.
   **The live firewall, read authoritatively:** the nftables rule set must be readable and
   valid, and hold no chain attached to the network but this command's own (any policy,
   with or without rules); the kernel's legacy iptables table lists
   (`/proc/net/ip_tables_names`, `ip6_tables_names`) must be empty or absent. An inspection
   that fails, or cannot be parsed, refuses: a tool that cannot look never counts as "nothing
   there". It is read again just before the firewall is changed.
   **Checks:** the system (Debian 12, x86_64 or aarch64, systemd); `<name>`
   resolves, and its addresses are printed (behind a provider's address translation the server
   cannot see its own public address: the certificate's issuance is what shows the name points
   here); ports 443 and 80 are free; the ownership checks above;
   and that SSH from `--ssh-from` (default: the address of the current SSH session) will
   still be allowed.
2. **Stage:** into a new staging directory, owned by root:
   - the relay, Tuwunel 2.1.0, downloaded from its GitHub releases and checked against the
     SHA-256 values `scripts/test-relay.sh` pins;
   - Caddy, one pinned release from its GitHub releases, checked against a pinned SHA-256;
   - their configuration, the systemd units, the journal namespace's settings and the nftables
     table.

   Each is checked with the tool's own check where one exists (`caddy validate`, `nft -c`, the
   relay's own configuration check at startup in maintenance mode) before anything moves.
3. **Firewall first, with a way back:** the new nftables table is loaded with an automatic
   rollback. Unless the operator confirms from a **new** SSH session within 2 minutes (the
   command prints the line to run there), the previous rules come back. Only then is the
   table made persistent (loaded at boot by `nftables.service`).
4. **Swap and start:** the staged files replace the old ones in one step each (a rename), and
   both services are started or restarted. Then `status` runs. If it fails, the command stops
   both services, so nothing answers in an unchecked state, and says what failed.

## The access mode, and what holds it

The mode (`restricted` with its addresses, or `open`) is stored in
`/var/lib/aip-relay/access.json`, root-only. Every `install` reads it; only `open` and
`restrict` change it.

It is enforced in two places:
- **The front (Caddy):** when restricted, the client API answers only requests whose **direct
  peer** is a listed address (Caddy's `remote_ip`, not a forwarded header); everyone else gets
  403. No `trusted_proxies` is configured, so Caddy replaces, not passes on, any
  `X-Forwarded-For` the client sent.
- **The firewall:** it does not restrict 443, which Let's Encrypt must reach for the TLS-ALPN
  challenge. The certificate is issued and renewed in the TLS handshake, before any request
  is read, so issuance never makes the application reachable.

The units, the Caddy configuration and the nftables table are all on disk and load at boot,
so a restricted relay stays restricted after a restart or a reboot. A failed `install` leaves
the previous, checked configuration in place.

## The relay's configuration

| Setting | Value | Why |
|---|---|---|
| `registration.enable` | `true` while an invitation is open, `false` otherwise | No account can be made when nobody is invited. Changed by `invite` and `uninvite`, and when the last invitation is used up or expires (checked by `status`). |
| `registration.token` | a random 32-byte value, in the root-owned configuration (readable by the relay's user) | The relay refuses to start with registration on unless a static token is set. The command never prints it or gives it to anyone. It is nonetheless a valid, reusable registration token whenever registration is on, and the relay's own `token list` shows it to whoever runs its console (root): so the console and the configuration are root's alone. |
| `registration.token_file` | not used | |
| invitations | the relay's own tokens, `token issue --once --max-age <n>d` | Single-use, expiring, revocable (`token revoke`), listed with their uses (`token list`). |
| `registration.yes_i_am_very_very_sure_i_want_an_open_registration_server_prone_to_abuse` | `false` | Never open registration. |
| `registration.grant_admin_to_first_user` | `false` | Its default, `true`, would make the first invited person an admin of the relay. |
| `registration.guests` | off (its default) | On a token server, guest accounts would skip the token. |
| `federation.enable` | `false` | A closed server: the federation and key endpoints answer 403, and it contacts no other server. |
| `rooms.federate_by_default` | `false` | Rooms stay local even if federation were turned on later. |
| `http.ip_source` | `"rightmost_x_forwarded_for"` | Behind Caddy (which sets it from the direct peer), the sign-in limits count each client's address. |
| `rate_limiting.login.*` | the defaults | Wrong passwords and sign-ins are limited per account and per address. |
| `save_unredacted_events` | `false` | It keeps no copy of what a redaction removed. |
| `max_request_size` | `"10 MiB"`, the lowest the relay accepts (it refuses to start below 10 MB) | The real limit is the front's: 1 MB per request. |
| `media.url_preview.domain_contains_allowlist`, `domain_explicit_allowlist`, `url_contains_allowlist` | `[]` (their defaults) | No URL preview is ever fetched. |
| `presence.allow_local`, `allow_incoming`, `allow_outgoing` | `false` | No presence. |
| `logging.filter` | `"warn"` | Fewer log lines. |

### How the command reaches the relay's admin commands

The relay takes admin commands only from its admin room, from `--execute` when it starts, or
from its console when it runs on a terminal (`--console`). The command uses the console, so
that no admin account exists and **no token is ever a process argument**:
1. take the lock (one admin operation at a time);
2. stop the relay (its unit; if the relay is in the stopped state, it stays stopped after);
3. run it once in maintenance mode, which refuses all connections, with `--console`, on a
   private pseudo-terminal that only the command holds; type the admin command, read its
   output, then type `server shutdown`;
4. start it again, unless the relay is in the stopped state, and check `status`.

The console echoes what is typed, the token included, to that pseudo-terminal only; its output
never reaches the journal. This was tried on the pinned binary with a throwaway database: a
token issued, listed and revoked (`Token revoked successfully.`) through the console, never
present in the process's arguments, then `server shutdown`. The command
reads tokens from it and never prints them, except the one-time display of a new
invitation. The handle shown for an invitation is the first 8 hex digits of the token's
SHA-256. To revoke, the command finds the token whose handle matches, and types it into the
console. If two tokens share a handle, it refuses, and says to revoke by a longer handle (the
first 16 hex digits). If the pinned relay cannot be driven this way (shown on the rehearsal server), this
card changes and comes back for review.

The console shows its prompt before its admin module has loaded: a command typed at once can
make the relay panic ("Admin module is not loaded", shown on the rehearsal server, about one
time in three). So a console counts as ready only once a harmless, read-only probe (`users list-users`)
answers with the relay's own success line (`Found N local user account(s):`). A console that
panics is ended and a fresh one started after a longer wait, up to five times; any other answer
(an error, nothing, anything unrecognized) refuses before any change, and no admin change is
ever retried. Every failed attempt ends its console and everything it started.

`invite`, `uninvite`, `invites`, `accounts` and `disable` make the relay unavailable for a few
seconds each; `invite --batch`, since 0.3.0, for longer (20 invitations took 38 seconds on a test relay).

## Invitations and accounts

- `invite` prints the token once, to the terminal only (refused if standard output is not a
  terminal), never in a log, a file or a command line.
- `invite --batch` (since 0.3.0) prints its block under the same rules. The block names the relay, the first
  end the relay gave and the tokens. It is all or nothing. The relay's list must be understood
  in full, with as many tokens as it says, before anything is made and again afterwards. If the
  relay made fewer than were asked for, those it named as made are revoked, no earlier one is
  touched, and no block is printed. If it is not certain what exists, it says so, and
  registration stays as it was.
- A token is single-use and expires; it is not bound to a person. Whoever has it can make one
  account until it is used or expires. Give it as you would a password.
- Using, revoking or letting a token expire does **not** remove the account made with it, or
  its sessions. That is `disable`.

### The registration guard

**Since 0.3.0.** A small service on the server (`scripts/relay-guard.py`), between
the front and the relay, is the only way to register:

- **One at a time.** It passes one registration to the relay at a time, and records it on disk
  first. If it cannot tell how one ended (the relay or the guard stopped meanwhile, or no
  complete answer came), registration is quarantined until you run `registration-reopen`.
- **An invitation is for registering only.** The guard refuses it in any other request.
- **Closed until activated.** After `install`, `invite` refuses until `registration-activate`
  has run. It needs the certificate, so the server's name must reach the server on port 443.

What it does not do: whoever holds an unused invitation can still use it, so it stays as secret as
a password. After a quarantine, one account may have been made whose owner never got an answer:
look at `accounts`, and `disable` what you do not recognize.

A relay installed by 0.2.x keeps running as its own version set it up. Manage
it with the `own-relay.py` of the release that installed it. Run from the newer clone, the commands that
would restart it (`open`, `restrict`, `start`, `rollback`, `invite`, `invites`, `uninvite`, `accounts`,
`disable`) refuse before changing anything. `stop` still stops it, and the newer `start` then refuses:
use the older one. **Moving a relay you have to a newer script is outside the supported use.** What the code does if `install` is
run from the newer clone: it keeps the accounts, the open invitations and the access mode; registration is then closed until
`registration-activate`. That step makes every earlier invitation that is unused and not expired usable again, with the same
expiry and number of uses. It says so and asks before it goes on. `invites` lists them and `uninvite` cancels one: both work
before activation.

### Registration's states

Two things decide whether someone can register: the relay's own setting, and (since 0.3.0) the
guard in front of it. **While the guard is closed, nobody can register, whatever the setting says.**
`status`, `invites` and `uninvite` then say `CLOSED by the guard`, why, and name the relay's setting
only as what is behind it. The guard is closed:

- before `registration-activate`;
- in a quarantine. This is the one change that needs no command: the guard closes registration by
  itself when it cannot tell how one ended, and only `registration-reopen` opens it again. While its
  record is there and the guard is seen to refuse registration, the relay starts again after a stop, and
  existing accounts go on;
- when its state is missing or cannot be read.

Before activation and in such a quarantine, `invites` still lists what exists and `uninvite` still cancels;
neither changes the expiry or the number of uses of any other invitation. Both restart the relay. If the
guard's state is missing or cannot be read, or its record is not one it writes, the relay does not start again.

The relay's own setting changes only when the operator runs a command. With the guard open, `status`
says which of these holds:

| State | `registration.enable` | What `status` says |
|---|---|---|
| No invitation was ever made, or the last open one was revoked by `uninvite` | `false` | `registration: off` |
| At least one invitation is unused and unexpired | `true` | `registration: on, N invitation(s) unused when last listed` |
| Invitations exist, but every one is used or expired | `true` | `registration: on, no usable invitation, but the static token still permits registration until it is turned off: run invites or uninvite` |

**Cancelling all of them** (`uninvite --all`, since 0.3.0). Only for a relay set up for a test,
where every invitation is yours to cancel: it does not ask whose they are. Accounts stay. It also cancels
those the guard only holds back, before activation and in a quarantine it is seen to hold. It runs at a
terminal only. After the question, on a normal return, it prints one line, and
never an invitation or its handle:

- `CLEAN`: the relay's complete list was read before, and again by a fresh console afterwards; each
  invitation it cancelled is gone, nothing else changed (one that had expired may have left the list by itself),
  and none is left that is unused and unexpired; and
  after the restart both the file and the running relay have registration off.
- `FAILED [code]`, with exit status 1: do not take the relay as closed.

It first marks the change as unfinished, so that nothing starts the relay any more, a reboot included. Then
it leaves a second mark, `closing`, and only then stops the relay, turns its setting off and cancels. The second
mark proves nothing: it says that a cleanup is pending and that it is not verified whether registration is closed.
`status` shows it as a failure, `invite` refuses, and every later start by this command (`install`, `rollback`,
`start`, `invites`, `uninvite`) first writes the setting off. Only `CLEAN` removes it.

Cut off between the two marks, it leaves only the unfinished change. Nothing was cancelled then, but the relay
may still be running with registration on, and the recovery (`install` or `rollback`) may turn it on again. So
after any recovery run the cleanup again: only `CLEAN` counts.

| Code | What happened, and what to do |
|---|---|
| `not-confirmed` | No terminal, or the name was not typed. Nothing was changed. |
| `not-started` | The relay is stopped by you, is not the one you named any more, has an unfinished change or an older install, or another command is running. Nothing was changed. See `status`. |
| `list-not-understood`, `not-cancelled`, `list-changed` | Some may be cancelled. Registration was seen to be off. Run it again. |
| `other-token` | The relay has a token that is no invitation of this command's (without an end, or without a number of uses). It was left alone, and the mark stays. Registration was seen to be off. |
| `registration-not-off`, `not-checked` | It was not shown that registration is off, nor that the relay is down: it may still be running as before. See `status`. If it names an unfinished change, run `install` again with the addresses you gave at first. Then run this command again. |
| `relay-down` | It was cut off, or the relay did not start again as it should (so also when the guard's state is missing or cannot be read). Each of its services was seen to be down. Run `install` again with the addresses you gave at first, then this command. If `install` can't bring back a valid state of the guard, stop and ask the people who help you operate the relay: do not remove the guard's files. |

It can be repeated at any time; with nothing to cancel, it checks the same things. On a test relay,
cancelling 20 took 47 seconds.

In the third state, a used or expired invitation is refused, but registration is still on, so
the static token would still let someone make an account until registration is turned off.
`invites` and `uninvite` turn it off whenever they find no usable invitation; run one of them
once the last invitation is used. This command never prints the static token, but it is in the
configuration, which the relay's own user can read (`root:aip-relay`, mode 640), and the relay's
`token list` shows it to whoever runs its console (root).

**If the static token may have been exposed,** rotate it: remove
`/var/lib/aip-relay/static-token` and run `install` again, which writes a new one into the
configuration; keep registration off until then. (This happened on the rehearsal server, where a
receipt printed the console's `token list`: the value was removed from the record and rotated,
with registration off and the relay restricted to the operator's address at the time.)

### `disable`

`disable <account>` deactivates the account (`users deactivate`) and leaves its rooms. Shown on
the rehearsal server: every access token the account held stops working at once
(`401 M_UNKNOWN_TOKEN`), and signing in again is refused (`403 M_USER_DEACTIVATED`), so no
containment step is needed. Its records stay on the relay until `teardown`.

Password sign-in reaches the relay only through the front: with `ip_source` set to the
forwarded header, the relay refuses a sign-in that lacks it (shown: HTTP 500, "Can't extract
authentication rate-limit IP"), so nothing can bypass the per-address sign-in limits.

## Stopped, and what each failure leaves

### The interlock, enforced by systemd

Two markers in `/var/lib/aip-relay/`, root-only:
- `stopped`: written by `stop`; removed only by `start`.
- `incomplete`: written, and synced to disk, before an activation or an admin operation
  changes anything; removed only when that change has been checked (the commit, below).

Both production units carry `ConditionPathExists=!/var/lib/aip-relay/stopped` and
`ConditionPathExists=!/var/lib/aip-relay/incomplete`. systemd checks these conditions at
**every** start, at boot too, and does not start either service while a marker exists. So
the guarantee does not depend on the command running its own cleanup: a command killed at any
point, a crash or a power cut leaves the marker, and the marker keeps both services down until
it is resolved. The units are also disabled while stopped, as a second line.

### Activation, commit and recovery

1. **Mark:** write `incomplete`, then stop both services.
2. **Swap:** the staged files replace the old ones (a rename each); the previous files are
   kept beside them.
3. **Check, still down:** the new relay configuration is checked by the relay itself in a
   private maintenance run, which refuses all connections, and the new front by
   `caddy validate`. If either fails, `incomplete` stays and nothing starts.
4. **Commit:** remove `incomplete`, start both through their units, and run `status`. If it
   fails, write `incomplete` again and stop both. For those few seconds a configuration that
   passed step 3 runs before `status` confirms it, with the stored access mode, which is
   part of what step 3 checked.

**Recovery:** `install` again, from the stored manifest and access mode, repeats the steps and
commits a checked state; or `rollback` restores the previous files and commits them after the
same check. Neither removes `stopped`.

### Leftover consoles

A command killed outright (SIGKILL, a power cut) cannot clean up after itself: a maintenance
console it started can outlive it and hold the relay's database (shown on the rehearsal
server). So before the relay is started, before an admin operation starts its own console, and
in `rollback` and `teardown`, the command finds its own leftover consoles by their exact
command line, stops them, and refuses to go on if one survives. A console that fails is ended
with everything it started.

### Admin operations

The same order as activation: change while down, check offline, commit, start, check live.
1. **Mark:** write and sync `incomplete`, then stop the relay through its unit.
2. **Change, offline:** run the relay's console in a **separate, private** maintenance process,
   never through the production unit, which refuses all connections. Type the admin command,
   then `server shutdown`. A failed command, or a console that does not shut down cleanly,
   ends the operation here: `incomplete` stays, and the relay stays down.
3. **Commit:** remove `incomplete`.
4. **Start and check live:** if `stopped` is absent, start the relay through its unit and run
   `status`. If `status` fails, write `incomplete` again and stop the relay. If `stopped` is
   present, the relay is not started: the operation ends after step 3, with the relay still
   stopped.

On a stopped relay, an admin operation therefore uses only the offline steps, and leaves
`stopped` as it was.

### What each failure leaves

A start condition keeps a unit from starting; it does not stop one that is already running.
So the commit (the marker's removal) is the boundary:

| When it fails or is interrupted | What is left |
|---|---|
| A check, download, checksum or staged validation, before anything is marked | The previous configuration, running as it was (or stopped, if it was). Nothing was moved, and no marker was written. |
| The firewall change, not confirmed from a new SSH session | The previous firewall rules, restored automatically; the rest as before. |
| After `incomplete` is written and before the commit (an activation or an admin operation, or the command killed then) | Both services down, and systemd will not start them. `install`, `rollback` or a successful rerun recovers. |
| After the commit, while starting or running `status` | The units are started by then. The command writes `incomplete` again and stops both; if it is killed before it can, the services keep running the configuration that passed the offline checks, and the next `status` reports the unconfirmed start. |
| A reboot at any of these points | The markers persist, so the same state as above. |

In every case the stored access mode is unchanged, and a restricted relay is never left open.

## Logs, data and teardown

- **Logs:** both services log to a journal namespace of their own (`LogNamespace=aip-relay`),
  kept at most **7 days** and **200 MB** by that namespace's settings. Nothing else on the
  server is changed, and there is no access log.
- **Data:** the relay keeps accounts, devices, room state and the encrypted messages as its
  history, in `/var/lib/aip-relay/`. Delivery does not delete them, and the pinned relay has no
  setting that deletes old messages (`retention_seconds` concerns the copies kept of redacted
  events only).
- **Teardown** stops both services, then removes, from the manifest only, the units, users,
  configuration, binaries, nftables table and the namespace's journal files: each of its own
  files one by one, then each folder it made only if that leaves it empty. Only the two folders
  the services themselves write, the relay's data and the front's certificates, are removed
  with everything in them. Anything else found in its folders was put there by someone else:
  it is kept, with its folder, and reported; it is never counted as a failure. A failure to
  remove one of its own entries keeps the manifest for a rerun. The lock file
  (`/run/aip-relay.lock`) stays; it is empty and goes at the next reboot. It
  lists what it removed, and what it cannot remove:
  - the provider's snapshots, backups, disks and logs;
  - the DNS record;
  - copies on the people's own computers;
  - anything the server's own logs recorded before install.

## Disk, traffic and abuse

Invitation-only accounts and a per-request size limit do not bound total storage or traffic.
So:
- `status` reports the data folder's size and the disk's free space, and warns below 20% free;
- an account sending too much is stopped with `disable`;
- a relay under attack is closed with `restrict`, or stopped with `stop`.

The operator watches `status`; the command does not do it for them.

## The emergency stop

`stop` stops both services. Every established connection ends, because the processes holding
them exit (shown: a pending long-poll was answered and closed at once, the relay answering it
as it shut down), and new connections are refused, because nothing listens on 443. `start` undoes it.
Both are shown on a real server, for new and established connections separately. The
firewall is not the emergency stop.

## What it cannot do

- **A limit on messages per account:** the relay's rate limits cover sign-in only.
- **Deleting old messages while it runs:** see above. For a limited time, run it on a server
  you destroy at the end, as Decision 006 proposes for each pilot round.
- **Admin changes without a short pause:** see "How the command reaches the relay's admin
  commands".
- **Protecting against the provider,** which can reach the server's disk and memory.

## The certificate and Let's Encrypt's limits

Let's Encrypt allows only a few failed validations per name per hour (shown: after five, it
refused new attempts for that name for an hour). A restricted install with port 443 still closed
at the provider fails a validation each time Caddy retries. So open 443 at the provider right
after the closed checks, or before installing: the front keeps the relay restricted either way,
since the certificate is issued in the TLS handshake, before any request is read.

## What must be shown before it is published

These are shown on a real throwaway Debian 12 server, from outside it over IPv4 and IPv6, with
receipts reviewed by review-security:

1. A fresh server reaches `status: ok` with one restricted `install`, in under 15 minutes.
2. **Restricted holds:**
   - an unlisted address gets 403 at the front, and a client's own `X-Forwarded-For` changes
     neither that nor the address the relay's sign-in limits see;
   - the restriction holds after a second `install` without `--allow-from`, after a failed
     `install` (a staged check made to fail on purpose), after a restart and after a reboot.
3. **TLS:** a valid Let's Encrypt certificate is issued while restricted, with port 80 closed.
   Nothing answers on 80, the relay's own port is not reachable from outside, and the firewall
   refuses all but 22 and 443.
4. **SSH:** a new session from `--ssh-from` works after install and after a reboot. A firewall
   change that is not confirmed is rolled back.
5. `open` and `restrict` each take effect at once, and each survives a reboot.
6. **The program:** two inboxes `setup` with the `https://` address, pair, and answer a
   question through it.
7. **Invitations:**
   - with none open, registration is refused and the relay starts with registration off;
   - a disposable invitation makes one real account, and a second registration with it is
     refused;
   - expired and revoked ones are refused;
   - while an invitation is open, registration without a token, and guest registration, are
     refused;
   - `uninvite` of the last one turns registration off, across a restart, while existing
     accounts still sign in;
   - `status` reports each of the three states correctly;
   - no token appears anywhere but the one-time display: not in other output, process
     arguments (checked while each command runs), the journal or the relay's logs.
8. The first account registered is **not** an admin.
9. **`disable`:** the account cannot sign in again, and an access token issued before
   `disable` is tried again. If it still works, `disable`'s containment step (`restrict` or
   `stop`) is shown to cut it.
10. **Refused from outside:** the federation and key endpoints, every admin path, and every
    media path (under `/_matrix/media/` and `/_matrix/client/v1/media/`) answer 404 or 403. A
    request over the size limit is refused.
11. **Sign-in limits:** wrong passwords are limited per address.
12. **Logs:** the namespace keeps 7 days and 200 MB at most, nothing else's logging changed, and
    there is no access log.
13. **`stop`:** an established connection ends and a new one is refused. The stop holds across
    a reboot, an `install`, an admin command and a direct `systemctl start` of either unit;
    only `start` brings it back.
14. **Failures:** the command killed (SIGKILL) after `incomplete` is written and before the
    commit, during an activation and during an admin operation, then the server rebooted:
    neither service runs, a direct `systemctl start` is refused by the condition, the access
    mode is unchanged, and `install` (or `rollback`) recovers to a checked, committed state.
15. **Admin operations:** one normal `invite` on a running relay, through the restart and the
    live check; the same on a stopped relay, which stays stopped; and an interruption at the
    commit boundary, before and after the marker's removal, each leaving what the table says.
16. **Teardown:**
    - after a partial install (stopped on purpose), `teardown` or a new `install` clears
      exactly what the manifest lists;
    - a full `teardown` leaves no service, user, unit, file, table, certificate or journal file
      it made;
    - an object it did not make (planted on purpose) is left alone.

If the pinned relay or Caddy cannot do one of these, this card changes and comes back for
review.

## The rehearsal, 2026-12-10

Run on a throwaway Debian 12 server (x86_64, systemd 252) in the owner's Google Cloud project,
named `34-90-212-195.sslip.io` (a public name service that maps the address into the name),
with synthetic data only. Each step was cleared by review-security at an exact commit, from
`baaba39` to `2b6f6c2`, and its receipts recorded. Credentials never appeared in them. The
server was then torn down by `teardown` and deleted at the provider, with a read-back.

**Shown**, by the list above:

- 1: a restricted `install` reached `status: ok` in 22 seconds. The certificate came later:
  see finding 8.
- 2: an unlisted address got 403 at the front, with or without a forged `X-Forwarded-For` or
  `Forwarded`; the restriction held after reinstalls, a failed install, restarts and reboots.
- 3: a Let's Encrypt certificate issued by TLS-ALPN while restricted, port 80 never open; only
  22 and 443 reachable.
- 4: SSH from new sessions after install and reboots; an unconfirmed firewall change rolled
  back by itself.
- 5: `restrict` took effect at once and held across a reboot.
- 6: two inboxes made with invitations, paired and answered a question over HTTPS.
- 7: registration off with no invitation; a single-use invitation made one account and was
  refused the second time; a revoked one was refused; token-less and guest registration
  refused while one was open; `uninvite` of the last turned registration off across a
  restart; no token in either journal.
- 8: the first account was not an admin.
- 9: `disable` ended the account's existing access tokens (401) and its sign-in (403).
- 10: federation, key, admin and media paths 404; a body over 1 MB 413.
- 11: after three wrong passwords, 429, whatever forged address each request carried.
- 12: the namespace configured for 7 days and 200 MB at most (read back; its expiry was not
  waited for).
- 13: `stop` ended an established connection and refused new ones, and held across a reboot,
  an `install`, an admin command and a direct `systemctl start`.
- 14: SIGKILL during an activation, an admin operation and staging, with and without a reboot:
  the relay stayed down, and `install` or `rollback` alone recovered it, with owners and modes
  intact.
- 16: `teardown` after an interrupted install removed everything it listed, and left a
  planted sibling file alone.

**Not shown:** IPv6 (the server had none); `open`, kept for the pilot's own reviewed step; an
expired invitation; an interruption exactly at the commit boundary. The pilot's launch
(Decision 006) shows what it needs of these on its own server.

**Findings, each fixed and re-run before the next step:**

1. A missing program (`nft`) was not reported as a failed command. Prerequisites (`git`,
   `nft`, `zstd`, `curl`) are now checked first; the command installs no package.
2. A failed first install said "nothing changed" although it had written its state.
3. A console child could outlive a failed admin operation.
4. The relay's `token list` showed the static registration token in the operator's output.
   It is redacted, and the token was rotated.
5. Sign-in sent straight to the relay, bypassing the front, fails (500) without the
   forwarded-address header; this is by design, since only the front talks to the relay.
6. `rollback` restored a file without its group.
7. An orphaned console held the relay's database lock, so recovery failed.
8. Let's Encrypt allows 5 failed validations per name per hour: while 443 was closed, Caddy's
   retries used them up. Open 443 as soon as the closed checks pass.
9. The relay's console prints its prompt before its admin module is loaded. Each console now
   waits for a known answer to a harmless command.
10. After an upgrade, an orphaned console's executable reads `<path> (deleted)` and was no
    longer recognised. Leftover consoles are now stopped before any binary is replaced, and
    the deleted form of the exact path is accepted.
11. `teardown` removed a planted file inside its own configuration folder with the folder.
    It now removes its own entries one by one and keeps, and reports, anything else.

**Open:** from an unlisted address, the program reported "not a relay", not that access was
refused: the front's 403 had an empty body. The front now sends a Matrix-style JSON body
(`M_FORBIDDEN`), and the program will read any 403 as a refusal (build-protocol). Neither has
been shown on a server yet.

## Not in this card

- The hosted relay, a later paid service (roadmap #200), never offered as the default.
- Standard Matrix servers other than the pinned one (#199, build-protocol).
- The project's own pilot relay: Decision 006 (#178).
