# Decision 006: where the public pilot relay runs

Status: **proposed**, for the owner's decision, after review by review-security. Roadmap 0.2,
issue #173. Synthetic data only.

This card is the hosting decision alone. How the program reaches a relay over HTTPS
([Decision 004](https://github.com/Nepiii/agent-inbox-protocol/pull/177)) is separate client
work, and goes ahead whatever is chosen here. Approving the client change does not approve
running a public relay.

## Why it matters

Whoever runs the relay sees its metadata: which accounts exist, which talk to which, when,
how often and how much ([who sees what](../guide/visibility.md)). It never sees the content,
which stays end-to-end encrypted. So the choice of host decides who holds that metadata.

## The options

| | A. The team's VM, behind a Cloudflare Tunnel | **B. A separate small server, run by the project** | C. A managed Matrix host |
|---|---|---|---|
| Cost | None extra | About €6 a month (a small EU cloud server; price confirmed at order) | From about $5 a month (a 2023 price; to confirm) |
| Who sees the metadata | The project; **and Cloudflare**, which ends TLS at its edge, so it also sees the account logins and tokens in clear | The project; the cloud provider can reach the server, as with any rented machine | The hosting company, on its own terms |
| The relay | The pinned, sandboxed relay the tests use | The pinned, sandboxed relay the tests use, with TLS on the server itself | The company's server software and settings, not ours |
| Risk | A public entry point on the machine where the team's agents and credentials are | Isolated: the server holds nothing but the pilot relay | Retention, registration and logs set by someone else |

## Recommendation: B

B is a separate small server, run by the project. It keeps the metadata with the project and
no third party in the TLS path. It also runs exactly the relay the tests run, and keeps a
public service away from the machine the team works on. A is cheaper, but it puts Cloudflare
inside the connection and a public door on the team's machine. C hands the metadata, and the
rules below, to another company.

## How it would run (B)

- **Who can register:** only people given a registration token by the operator, one per
  person, not open registration. Federation off: it talks to no other server.
- **What it keeps, and for how long:** accounts, devices, room state, and the end-to-end
  encrypted messages until delivered. Data is deleted at the end of each pilot round, and at
  the latest after 30 days. There are no backups by design: the data is synthetic, and a lost
  relay means pairing again. Server logs keep connection addresses and times for 7 days.
- **Abuse:** registration by token only, a rate limit per account, a size limit per message,
  and the operator can remove an account. A pilot round can be stopped at any time.
- **Shutdown:** stop the relay, delete its data, remove the DNS name, delete the server.
- **What the pages say:** the threat model and [who sees what](../guide/visibility.md) name
  the operator and the 7-day and 30-day limits before anyone registers.

Still to confirm on the pinned relay (Tuwunel 2.1.0) before anything is built:
- registration tokens;
- the per-account rate limit;
- the message size limit;
- deleting data without stopping the service.

Anything it cannot do changes this section, and comes back for review.

## What is needed from the owner

1. The decision: B, A, C, or not now.
2. For B: an account at a cloud provider, which can be his existing one, and a server of the
   smallest size in an EU region (about €6 a month).
3. A DNS record, `relay.agentinboxprotocol.com`, pointing at that server.
4. Who operates it day to day, and so holds the metadata. The proposal: the project's lead
   seat, with the owner able to see everything the operator sees.

Nothing is set up, and no registration token is issued, before the owner's decision and
review-security's review of the running configuration.
