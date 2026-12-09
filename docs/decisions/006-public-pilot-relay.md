# Decision 006: where the public pilot relay runs

Status: **proposed**, for the owner's decision, after review by review-security. Roadmap 0.2,
issue #173. Synthetic data only.

This card is the hosting decision alone. How the program reaches a relay over HTTPS
([Decision 004](https://github.com/Nepiii/agent-inbox-protocol/pull/177)) is separate client
work, and goes ahead whatever is chosen here. Approving the client change does not approve
running a public relay.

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
| The relay | The pinned relay version the tests use | The pinned relay version the tests use, with TLS on the server itself; its public configuration has not been exercised yet | The company's server software and settings, not ours |
| Risk | A public entry point on the machine where the team's agents and credentials are | Isolated: the server holds nothing but the pilot relay | Retention, registration and logs set by someone else |

## Recommendation: B

B is a separate small server, run by the project. There is no separate TLS terminator in the
path: what the endpoint handles in clear stays with the project and, as for any rented
machine, within reach of the provider. It runs the same pinned relay version as the tests, and
keeps a public service away from the machine the team works on. A is cheaper, but it puts Cloudflare
inside the connection and a public door on the team's machine. C hands the metadata, and the
rules below, to another company.

## How it would run (B)

- **Who can register:** only people given a registration token by the operator, one per
  person, not open registration. Federation off: it talks to no other server.
- **What it keeps, and the maximum age:** accounts, devices, room state and the encrypted
  messages are kept as the relay's event history: delivery does not delete them. So each
  pilot round runs on a fresh server, and that server is destroyed when the round ends, and at
  the latest 30 days after the round opened. Destroyed means:
  - the server, its disk and any volume are deleted at the provider;
  - no snapshots or provider backups are enabled at any time;
  - the server's own TLS, front-end and system logs go with it, and those logs are set to
    keep 7 days at most while it runs.

  The operator records each teardown, showing the provider's list with no project-controlled
  pilot server, volume or snapshot left, and removes the DNS name. The provider may still keep its own records (billing, its network logs) on
  its own terms; the card names the provider's policy once chosen. Destroying the server does
  not remove copies on the participants' own computers, or anything they kept.
- **Abuse:** registration by token only, a rate limit per account, a size limit per message,
  and the operator can remove an account. A pilot round can be stopped at any time.
- **Shutdown:** stop the relay, or block incoming connections at the server's firewall; then
  the teardown above, which also removes the DNS name.
- **What the pages say:** the threat model and [who sees what](../guide/visibility.md) name
  the operator and the 7-day and 30-day limits before anyone registers.

**Before any pilot opens**, on the exact version and configuration deployed, with receipts
reviewed by review-security:
- a registration token works once (or as often as set) and expires as set;
- registration without a token, and any federated or public registration path, is refused;
- the limits hold, before and after login;
- disabling an account, and revoking its tokens, works at once;
- after a round teardown, no project-controlled pilot server, volume or snapshot remains at
  the provider.

If the pinned relay (Tuwunel 2.1.0) cannot do one of these, this section changes and comes
back for review. During a pilot, the operator and the owner can each cut access at once, by
stopping the relay or by blocking incoming connections at the server's firewall, and can
revoke any account. That is tested before launch too: new connections are refused and
existing ones end. (Removing the DNS name is not a way to cut access, since caches and open
sessions outlive it; it belongs to teardown.) No pilot opens until the owner
agrees, review-security has reviewed these receipts, and the participants have read what the
operator can see and for how long.

## B on Google Cloud: the owner's clicks

This uses the Google Cloud account the owner already has, in a **new project of its own**, so
that the relay shares no project, permissions or network with the team's machine
(`lume-main`). About 15 minutes, all in the Google Cloud console and Cloudflare:

1. **A new project.** Console, the project list at the top, **New project**. Name:
   `aip-pilot-relay`. **Create**, then switch to it.
2. **Billing.** **Billing**, **Link a billing account**: the same account as `lume-main`.
3. **Compute Engine.** Open **Compute Engine**; when asked, **Enable** the API.
4. **The server.** **VM instances**, **Create instance**:
   - name `aip-relay-1`; region `europe-west4`, zone `europe-west4-a`; machine type
     `e2-small`;
   - **OS and storage:** Debian 12, a 10 GB disk;
   - **Data protection:** **No backups** (the console may preselect a backup or snapshot
     schedule: change it);
   - **Networking:** tick **Allow HTTPS traffic** and **Allow HTTP traffic** (HTTP is used only
     to obtain the certificate);
   - **Create**.
5. **A fixed address.** **VPC network**, **IP addresses**: on the server's external address,
   **Promote to static address**. Note the address.
6. **The name.** In Cloudflare, the DNS of `agentinboxprotocol.com`: add an **A** record
   `relay` pointing at that address, with **Proxy status: DNS only** (grey cloud). With the
   proxy on, Cloudflare would end TLS and see what option A shows.
7. **The operator's access.** On the server's page, **Edit**, **SSH keys**, **Add item**: paste
   the one-line public key the operator sends (public, not a secret). **Save**.

The operator then installs the pinned relay and its configuration, and records the receipts
above. Nothing is open to participants until they are reviewed. Restricting SSH to the
operator's address, or to Google's IAP range, is part of that configuration and of its review.

Elsewhere (option B on another provider): the same steps in that provider's console, with an
account the owner opens there.

## What is needed from the owner

1. The decision: B, A, C, or not now.
2. For B: the clicks above, on Google Cloud in a new project (about $13 a month), or the same
   at another provider.
3. The DNS record, `relay.agentinboxprotocol.com`, DNS only (step 6 above).
4. Who operates it day to day, and so holds the metadata. The proposal: the project's lead
   seat, with the owner able to see everything the operator sees.

Nothing is set up, and no registration token is issued, before the owner's decision. No
pilot opens before the receipts above are reviewed.
