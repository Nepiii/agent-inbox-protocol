# Decision 006: the project's relay for invited pilot participants

Status: **accepted**, 2026-12-10. The owner chose B, by creating the first server in his own
Google Cloud account (project `aip-pilot-relay-17252`). That server is the rehearsal server:
synthetic data only, destroyed with a receipt. Roadmap 0.2, issue #173.

**The organization:** that project sits under the owner's Google organization (its parent is
the organization, not "no organization"). Roles granted at the organization or a folder reach
the project, and so the server. That is accepted for the synthetic rehearsal. Before any
pilot, the owner names who holds such roles, and this card lists them among those who can see
what the relay handles in clear.

**This is not a public relay.** The project is open core (roadmap, #200): the protocol, the
program and the relay software are free, and anyone can run their own relay with one command
([Decision 008](008-your-own-relay.md)). There is no free public relay. The project's own
relay serves only the pilot participants it invites, one registration token each. It is built
with exactly Decision 008's command, nothing added by hand, and is the seed of a later, paid
hosted relay, which will never be the default.

This card is the hosting decision alone. How the program reaches a relay over HTTPS
([Decision 004](https://github.com/Nepiii/agent-inbox-protocol/pull/177)) is separate client
work, merged in #179. Approving it did not approve running any relay, and this card approves
none for the public.

## Why it matters

The inbox's questions and replies are end-to-end encrypted: the relay cannot read them. Everything
else passes through the relay's TLS endpoint in clear, and whoever runs that endpoint, or has
privileged access to its machine, can see it:
- the account passwords, at registration and login, and the access tokens;
- device and session information;
- IP addresses, and which accounts talk to which, when, how often and how much
  ([who sees what](../guide/visibility.md)).

So the choice of host decides who holds all of that.

## The options

| | A. The team's VM, behind a Cloudflare Tunnel | **B. A separate small server, run by the project** | C. A managed Matrix host |
|---|---|---|---|
| Cost | None extra | On Google Cloud, which the owner already uses: about $13 a month (e2-small in europe-west4; e2-micro about $7). Elsewhere: about €6 a month (a small EU server). Prices from public listings, to confirm at order | From about $5 a month (a 2023 price; to confirm) |
| Who can see what the endpoint handles in clear | The project; **and Cloudflare**, which ends TLS at its edge | The project, which runs the endpoint; and the cloud provider, which can have privileged access to the machine, its disks and its memory | The hosting company, on its own terms |
| The relay | The pinned relay version the tests use | The pinned relay version the tests use, with TLS on the server itself, installed by Decision 008's command; that command's configuration has not been exercised on a real server yet | The company's server software and settings, not ours |
| Risk | A public entry point on the machine where the team's agents and credentials are | Isolated: the server holds nothing but the pilot relay | Retention, registration and logs set by someone else |

## Recommendation: B

B is a separate small server, run by the project, for invited participants only. There is no separate TLS terminator in the
path: what the endpoint handles in clear stays with the project and, as for any rented
machine, within reach of the provider. It runs the same pinned relay version as the tests, and
keeps a public service away from the machine the team works on. A is cheaper, but it puts Cloudflare
inside the connection and a public door on the team's machine. C hands the metadata, and the
rules below, to another company.

## How it would run (B)

It is installed with `scripts/own-relay.py` (Decision 008), unchanged. So it has that command's
configuration, and its limits:
- **Who can register:** only an invited person, with a single-use invitation the operator made
  for them (`invite`), valid 7 days at most. Once the last invitation is used or has expired,
  no usable invitation remains; the next `invites` or `uninvite` switches registration off
  (Decision 008's three states).
  Open and guest registration are off, the first account is not an admin, and federation is
  off, so it talks to no other server. Revoking or using up an invitation does not affect the
  account made with it; `disable` deactivates it.
- **What it keeps, and the maximum age:** accounts, devices, room state and the encrypted
  messages are kept as the relay's event history: delivery does not delete them, and the relay
  has no setting that would. So each pilot round runs on a fresh server, and that server is
  destroyed when the round ends, and at the latest **30 days after the server was created**,
  whether or not the round opened, so that an unopened or abandoned round leaves nothing
  running.
  - **Who owns the deadline:** the operator, the project's lead seat, keeps it with a dated row
    in its queue from the day the server is made; the owner can destroy the server at any time.
  - **The backstop:** the server is created with an absolute deletion time, 30 days after
    creation (`--termination-time=<that time> --instance-termination-action=DELETE`). Unlike a
    run-time limit, which starts again after a stop or a resume, a termination time stays
    fixed. The block reads the stored time back and stops if it is not the one set. It does
    not release the reserved address, or remove the disk, the DNS record or anything else; the
    operator's row and the teardown receipt still check every one.

  Destroyed means:
  - the server, its disk and any volume are deleted at the provider;
  - no snapshots or provider backups are enabled at any time;
  - the server's logs go with it, and while it runs, the command keeps them 7 days at most.

  The operator records each teardown, showing the provider's list with no project-controlled
  pilot server, volume, snapshot or reserved address left, and removes the DNS name. The
  provider may still keep its own records (billing, its network logs) on its own terms; the
  card names the provider's policy once chosen. Destroying the server does not remove copies
  on the participants' own computers, or anything they kept.
- **Abuse:** single-use invitations, the relay's sign-in limits (per account and per address),
  a size limit per request, and `status`'s disk warning. There is no limit on messages per
  account: the relay has none.
- **The operator's actions**, all Decision 008's, each with its own receipt before launch:
  - `disable <account>` deactivates an account: it cannot sign in again, and its records stay
    until teardown (it is not deleted). Before launch, the rehearsal shows whether an access
    token issued before `disable` stops working. If it does not, `restrict` counts as
    containment only if it is shown to cut both old and new access with that token; otherwise
    the containment is the durable `stop`, and the relay is not reopened while that token can
    still be used.
  - `stop` is the emergency stop: established connections end and new ones are refused,
    shown separately. A firewall change is not the emergency stop.
  - `restrict` closes the relay to all but listed addresses at once.
- **Shutdown:** `stop`, then the teardown above, which also removes the DNS name.
- **What the pages say:** the threat model and [who sees what](../guide/visibility.md) name
  the operator and the 7-day and 30-day limits before anyone registers.

**Before any pilot opens:**

1. **A rehearsal, on a separate synthetic server.** Decision 008's real test runs on its own
   throwaway server, with synthetic data only, at the reviewed commit: every receipt of
   Decision 008, including:
   - a disposable invitation making one real account;
   - guest and token-less registration refused while an invitation is open;
   - `disable`, with an access token issued before it tried again;
   - `stop`, held across a reboot;
   - a full teardown that leaves no project-controlled server, disk, snapshot or address at the
     provider. Those receipts carry
   over to a launch only for the same procedure and the same revision of the command.
2. **The launch server, live.** On the pilot round's own fresh server, the staged opening
   below, with its receipts: the restriction, the certificate, allowed and denied access,
   and `status`.
3. **At the round's end:** the real teardown receipt for that server.

**The rehearsal ran on 2026-12-10** (Decision 008's record): every step above but `open`, on
a server named under `sslip.io`, since the DNS could not be changed that day. It was torn down
and deleted at the provider, with the 30-day deletion time and action read back first. Eleven
findings were fixed in the command. Its receipts were taken at commit `2b6f6c2`; the merged
command differs from it in two places (the front's JSON 403 and teardown's ownership), so the
launch shows both on its own server: an unlisted address's 403 at step 1, and teardown at the
round's end.

If the command cannot do one of these, Decision 008 changes first, and both come back for
review. No pilot opens until the owner agrees, review-security has reviewed these receipts,
and the participants have read what the operator can see and for how long.

## B on Google Cloud: the owner's steps

**The first server made with these steps is the rehearsal server** (Decision 008's real test):
synthetic data only, destroyed at the end with a teardown receipt. Each pilot round then gets
a fresh server, by the same steps, after review-security has cleared this card and Decision
008.

This uses the Google Cloud account the owner already has, in a **new project of its own**. A
project is a useful boundary, not proof of isolation, so step 2 checks it. Nothing here opens
the relay to anyone: the server is reachable only by the operator over SSH until the launch
gate.

1. **A new project.** Console, the project list at the top, **New project**: name it
   `aip-pilot-relay`. Under the name, the console shows the **project ID** it will use (it may
   add digits): note it. Create the project. Then **Billing**, **Link a billing account** (the
   same account as `lume-main`; billing can be shared). Open **Compute Engine** once, and
   **Enable** its API when asked.
2. **Check that it stands alone.**
   - **IAM & Admin**, **IAM**: the owner's own account, and Google-managed service agents,
     which enabling Compute Engine creates (their addresses end in
     `gserviceaccount.com` and the list marks them as Google-managed). Nobody else and no
     group. Roles inherited from an organization or folder are listed too: under an
     organization, as the owner's account is, they are expected, and are recorded rather than
     refused (see the organization note at the top).
   - **VPC network**: no Shared VPC and no peering.

   If either is not so, stop and tell the lead.
3. **The server, from Cloud Shell** (the `>_` icon at the top of the console; nothing to
   install). Replace the two values on the first two lines, the project ID from step 1 and
   the operator's fixed address from the lead's message, then paste the whole block. It runs
   in a shell of its own, and stops at the first step that fails. It checks the project ID
   before anything else, and names it in every command, so it changes nothing else, even in
   a shell used for `lume-main`.

   ```
   (
   PROJECT=REPLACE-with-the-project-id
   OPERATOR_IP=REPLACE-with-the-operator-address
   set -euo pipefail
   [[ "$PROJECT" != REPLACE* && "$OPERATOR_IP" != REPLACE* ]]
   [[ "$OPERATOR_IP" =~ ^[0-9]{1,3}(\.[0-9]{1,3}){3}$ ]]
   N=$(gcloud projects describe "$PROJECT" --format='value(name)')
   [[ "$N" == aip-pilot-relay ]]
   P=(--project="$PROJECT")
   if gcloud compute networks describe default "${P[@]}" >/dev/null 2>&1; then
     mapfile -t R < <(gcloud compute firewall-rules list "${P[@]}" \
       --filter='network~/networks/default$' --format='value(name)')
     if (( ${#R[@]} )); then
       gcloud compute firewall-rules delete "${R[@]}" "${P[@]}" --quiet
     fi
     gcloud compute networks delete default "${P[@]}" --quiet
   fi
   DEADLINE=$(date -u -d '+30 days' +%Y-%m-%dT%H:%M:%SZ)
   gcloud compute networks create relay-net "${P[@]}" \
     --subnet-mode=custom
   gcloud compute networks subnets create relay-sub "${P[@]}" \
     --network=relay-net --region=europe-west4 \
     --range=10.80.0.0/24
   gcloud compute firewall-rules create relay-ssh-operator \
     "${P[@]}" --network=relay-net --allow=tcp:22 \
     --source-ranges="$OPERATOR_IP/32" --target-tags=relay
   gcloud compute addresses create relay-ip "${P[@]}" \
     --region=europe-west4
   gcloud compute instances create aip-relay-1 "${P[@]}" \
     --zone=europe-west4-a --machine-type=e2-small \
     --image-family=debian-12 --image-project=debian-cloud \
     --boot-disk-size=10GB --subnet=relay-sub \
     --address=relay-ip --tags=relay \
     --no-service-account --no-scopes \
     --metadata=block-project-ssh-keys=true \
     --termination-time="$DEADLINE" \
     --instance-termination-action=DELETE
   T=$(gcloud compute instances describe aip-relay-1 "${P[@]}" \
     --zone=europe-west4-a \
     --format='value(scheduling.terminationTime)')
   [[ "$(date -u -d "$T" +%s)" == "$(date -u -d "$DEADLINE" +%s)" ]]
   echo "deleted by Google at $DEADLINE"
   gcloud compute addresses describe relay-ip "${P[@]}" \
     --region=europe-west4 --format='value(address)'
   )
   ```

   It first deletes the `default` network that enabling Compute Engine creates, with its
   rules (which let SSH and RDP in from anywhere), so nothing can ever land on it. Then it
   makes a network of its own, whose only rule lets SSH in from the operator's address.
   Google deletes the server at the printed time, 30 days after creation (the backstop
   above); the block stops if the stored time differs.
   There is no HTTP or HTTPS rule, no service account, no snapshot schedule and no backup.
   If a value was not replaced, or the project ID is not that project's, it stops before
   creating anything. The last line prints the server's address. The operator's address is
   checked before this step: it must be the operator's fixed public address, not one that
   can change.
4. **The name.** In Cloudflare, the DNS of `agentinboxprotocol.com`: add an **A** record
   `relay` pointing at that address, with **Proxy status: DNS only** (grey cloud). With the
   proxy on, Cloudflare would end TLS and see what option A shows.
5. **The operator's key.** **Compute Engine**, the server, **Edit**, **SSH keys**, **Add
   item**: paste the one-line public key the operator sends (public, not a secret). **Save**.

**After the owner's steps, in order**, each reviewed before the next. The operator first
installs `git` and `nftables` from Debian's own packages, which the image lacks; the command
installs no package itself.

1. **Restricted install, with port 443 closed at the provider.** The operator runs Decision
   008's command at the reviewed commit: `install relay.agentinboxprotocol.com --ssh-from
   <operator> --allow-from <reviewer> <operator>`. No certificate can be issued yet. Through
   SSH, the operator checks:
   - that the stored access mode is restricted;
   - that the front refuses a request from the server itself, an address not listed;
   - that SSH is refused from any other address.
2. **The certificate.** As soon as the closed checks pass, one provider firewall rule opens
   443 to all, for the TLS-ALPN challenge; port 80 stays closed. Let's Encrypt allows 5 failed
   validations per name per hour, and the front retries while 443 is closed: a long wait can
   lock the name for an hour (the rehearsal's finding 8). The relay stays restricted. Checked:
   - that the certificate is issued;
   - that the reviewer's and the operator's addresses reach the relay;
   - that another address gets 403 at the front.
3. **Verification.** The reviewer records the launch receipts from the allowed address.
4. **Opening.** Only after the owner and review-security agree does the operator run `open`,
   the explicit step that lets any address reach the relay over HTTPS. Reinstalling without
   `--allow-from` never opens it.
5. **Invitations.** After opening, anyone can reach the relay's HTTPS address, but only an
   invited person can make an account: one `invite` per participant, given privately.
   Renewal uses the same challenge on 443, checked once before the first renewal is due, with
   port 80 still closed.

Nothing is copied from the team's machine but the pinned public releases and the
configuration; no credential of `lume-main` goes there. There is no DNS credential on the
server.

**Cost:** about $13 a month for the e2-small's compute in europe-west4 (a public listing, to
confirm in the console). The disk, the static IPv4 address and the traffic add a few dollars.
At teardown, the static address is released too.

Elsewhere (option B on another provider): the same steps in that provider's console, with an
account the owner opens there.

## What is needed from the owner

1. The decision: B, A, C, or not now. Whichever is chosen, it serves invited pilot
   participants only.
2. For B: the steps above, on Google Cloud in a new project (about $13 a month in compute,
   plus a few dollars), or the same at another provider.
3. The DNS record, `relay.agentinboxprotocol.com`, DNS only (step 4 above).
4. Who operates it day to day, and so holds the metadata. The proposal: the project's lead
   seat, with the owner able to see everything the operator sees.

Nothing is set up, and no registration token is issued, before the owner's decision. No
pilot opens before the receipts above are reviewed.
