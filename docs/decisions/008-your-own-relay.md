# Decision 008: your own relay in one command

Status: **proposed design**, for review by review-security before anything is built. Issue
#198, roadmap 0.2. Synthetic data only.

The free path must not depend on the project. Anyone who can rent a small Linux server, and
point a DNS name at it, should be able to run their own relay in under 15 minutes, with one
reviewed command. The project's own pilot relay ([Decision 006](006-public-pilot-relay.md)) is
built with exactly this command.

This card says what the command does, what it pins, how the relay is configured, and what must
be shown on a real server before the command is published. It also says what the relay cannot
do. Every relay setting below was read in the pinned relay's own configuration reference
(`tuwunel-example.toml` at tag `v2.1.0`), not assumed.

## Who sees what

The inbox's questions and replies are end-to-end encrypted, and the relay cannot read them.
Whoever runs the relay's server can see the rest:
- account passwords at registration and login, and access tokens;
- IP addresses;
- which accounts talk to which, when, how often and how much
  ([who sees what](../guide/visibility.md)).

On your own relay, that is you, and your server's provider. The command changes nothing about
that. It keeps the relay closed to everyone you did not invite, and keeps what it logs short.

## The command

`scripts/own-relay.py`, run on the server as root, from a clone of the project at a release's
commit (checked the way [install-release](../../scripts/install-release.py) checks its clone):

| Subcommand | What it does |
|---|---|
| `install <name>` | Turns a fresh Debian 12 server into the relay at `https://<name>`. Run again, it rewrites only the files it owns, back to the reviewed content, and keeps the data and the tokens. |
| `install <name> --allow-from <address>…` | The same, but the relay answers only those addresses: everyone else gets 403 at the front. This is for a staged opening (Decision 006); `install` again without it opens the relay. |
| `token add <label>` | Makes a registration token for one person, prints it once, and has the running relay reload. |
| `token list` | Lists the labels, never the tokens. |
| `token remove <label>` | Removes that person's token, then reloads. Do it once they have registered. |
| `status` | Checks everything below, read-only, and prints one line per check. |
| `teardown` | Stops the relay and removes everything `install` made, data included. Then it lists what the person still removes at their provider. |

It never reads or changes anything at the provider (no API keys, no DNS credentials), and
never opens a port that the person's own provider firewall keeps closed.

## What `install` does, in order

Each step is checked before the next, and a failure stops it with the reason:
1. **Checks:**
   - the system is Debian 12 on x86_64 or aarch64, with systemd and nftables. Ubuntu 24.04 is
     added only after its own run of the checks at the end of this card;
   - `<name>` is a plain DNS name that resolves to one of this server's public addresses;
   - ports 443 and 80 are free;
   - no relay of another kind is installed.
2. **The relay:** Tuwunel 2.1.0, the release the tests use, downloaded from its GitHub releases
   and checked against the same pinned SHA-256 values as `scripts/test-relay.sh`.
   - It runs as its own system user, under a systemd unit with the usual sandboxing (no new
     privileges, a read-only system, a private `/tmp`, no access to home folders).
   - It listens only on `127.0.0.1`.
3. **The TLS front:** Caddy, one pinned release from its GitHub releases, checked against a
   pinned SHA-256.
   - It runs as its own user, with only the right to bind port 443.
   - It gets its certificate from Let's Encrypt with the **TLS-ALPN challenge only**. The HTTP
     challenge is off and nothing listens on port 80, as in Decision 006.
   - It forwards **only the client API** (`/_matrix/client/…`) to the relay, except its media
     paths (`/_matrix/client/v1/media/…`). It answers 404 to everything else: the federation
     API, every admin path, and media under any prefix.
   - It limits a request's body size, and keeps no access log.
   - With `--allow-from`, it answers the client API only to those addresses. The certificate
     is still issued, since the TLS-ALPN challenge is answered before any request is.
4. **The configuration** (next section), owned by root, readable by the relay's user only.
5. **Logs:** a journald drop-in keeps every log at most **7 days** and at most 200 MB. Both
   services log to the journal only.
6. **Firewall:** an nftables table of its own. Inbound, it allows established traffic,
   loopback, SSH (port 22, from the addresses given with `--ssh-from`, or as it is now), and
   443. Everything else is dropped, port 80 included, on IPv4 and IPv6. It never removes the
   rule that keeps the current SSH session.
7. **Start:** both services are started, then `status` is run. `install` succeeds only if every
   check passes.

## The relay's configuration

| Setting | Value | Why |
|---|---|---|
| `registration.enable` | `true` | Accounts can be made… |
| `registration.token_file` | a root-owned file of tokens | …only with a token the operator gave (`token add`). |
| `registration.yes_i_am_very_very_sure_i_want_an_open_registration_server_prone_to_abuse` | `false` | Never open registration. |
| `registration.grant_admin_to_first_user` | `false` | Its default, `true`, would make the first invited person an admin of the relay. |
| `registration.guests` | off | On a token server, guest accounts would skip the token. |
| `federation.enable` | `false` | A closed server: the federation and key endpoints answer 403, and it contacts no other server. |
| `rooms.federate_by_default` | `false` | Rooms stay local even if federation were turned on later. |
| `http.ip_source` | `"rightmost_x_forwarded_for"` | Behind Caddy, the sign-in limits count each client's address, not the proxy's. |
| `rate_limiting.login.*` | the defaults | Wrong passwords and sign-ins are limited per account and per address. |
| `save_unredacted_events` | `false` | It keeps no copy of what a redaction removed. |
| `max_request_size` | small (to be set from the program's largest request) | A size limit per request. |
| URL previews, presence | off (the exact setting names confirmed at build) | Nothing the inbox uses; less to keep and to expose. Media is refused at the front (above). |
| `logging.filter` | `"warn"` | Fewer lines in the 7-day journal. |

## Tokens

The pinned relay accepts a static token, or a file of several. A token works until it is
removed; it is **not single-use**, and it has no expiry of its own. So:
- `token add <label>` makes one token per person;
- `token remove <label>` takes it away, which the operator does once that person has
  registered;
- `token list` shows the labels and when each was made.

After each change, the relay reloads its configuration (`SIGUSR1`) without a restart.

## What it keeps, and for how long

The relay keeps accounts, devices, room state and the encrypted messages as its history.
Delivery does not delete them, and the pinned relay has no setting that deletes old messages
(its `retention_seconds` concerns the copies kept of redacted events only). So:
- the relay's data is kept **until `teardown`**, which deletes all of it;
- logs are kept 7 days at most;
- for a limited time, run it on a server you destroy at the end, as Decision 006 does for each
  pilot round.

Pages that point people to their own relay say this before they register.

## What it cannot do

- **Single-use or expiring tokens:** the pinned relay has neither. `token remove` is the
  operator's job.
- **A limit on messages per account:** its rate limits cover sign-in only. The request size
  limit and token-only registration are the abuse controls.
- **Deleting old messages while it runs:** see above.
- **Protecting against the provider,** which can reach the server's disk and memory.

## What must be shown before it is published

These must be shown on a real throwaway server, with receipts reviewed by review-security,
first on a fresh install, then after a second `install`:

1. A fresh server reaches `status: ok` with one `install`, in under 15 minutes.
2. `https://<name>` has a valid Let's Encrypt certificate, issued with port 80 closed. Nothing
   answers on port 80, and the server refuses everything but 22 and 443.
3. The inbox program's `setup` with that `https://` address works: two inboxes pair and answer
   a question through it.
4. Registration with a token from `token add` works; without a token, or with a removed one, it
   is refused, as is guest registration.
5. The first account registered is **not** an admin.
6. The federation and key endpoints, every admin path and every media path (under
   `/_matrix/media/` and `/_matrix/client/v1/media/`) answer 404 or 403 from outside.
7. A request over the size limit is refused.
8. Wrong passwords are limited per address, and the address seen is the client's, not Caddy's.
9. The journal keeps 7 days and 200 MB at most, and there is no access log.
10. A second `install` changes nothing and keeps the tokens and the data. With `--allow-from`,
    every other address gets 403 at the front, and the certificate is still issued and renewed.
11. `teardown` leaves no service, user, unit, file, firewall table or certificate it made, and
    lists what is left at the provider.

If the pinned relay cannot do one of these, this card changes and comes back for review.

## Not in this card

- The hosted relay, a later paid service (roadmap #200), which is not offered as a default.
- Standard Matrix servers other than the pinned one (#199, build-protocol).
- The project's own pilot relay: Decision 006, reframed to use this command.
