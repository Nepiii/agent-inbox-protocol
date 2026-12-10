# Decision 010: how someone says they would pay for a hosted relay

Status: **proposed**, for review by review-security and the Product Lead's decision. Issue
#216; roadmap "A hosted relay, later"; goes live with the v0.1.1 announcement (#215).

## The question

The protocol, the program and the relay software are free, and anyone can run their own relay
([Decision 008](008-your-own-relay.md), when merged). A managed relay, run by the project for
a fee, may come later. Before any of it is built, the project wants to know whether people
want it: one clear place on the site where someone can say "I would pay for a relay run for
me", which the project can count and answer.

The site's footer says: "This site sets no cookies, runs no analytics and loads nothing from
third parties." That stays true whatever is chosen.

## The options

| | **A. A pinned GitHub issue** | **B. A project email address** | **C. A form on the site's own Worker** |
|---|---|---|---|
| The person gives | a 👍 reaction, or a comment, from their GitHub account | an email, from their address | an email address and a line of text |
| Who can see it | everyone: it is public | whoever reads the project's mailbox | whoever can read the Worker's storage |
| How long it is kept | until they remove it, or the issue is deleted | as the mailbox keeps it | a retention the project states and enforces (for example 12 months) |
| The project counts it | reactions and comments, through the GitHub API | by hand | from its storage |
| The project writes back | in the issue, in public | by email, in private | by email, in private |
| Needs | nothing new: the repository already has issues | a mailbox, and its credentials, which the project does not have | storage on the Worker, a way to read it, deletion, spam handling without a third-party script, a privacy note, and its security review |
| The site | links to the issue; the visitor leaves the site only by clicking | shows an address | gains a form that posts a visitor's data to the project |

GitHub Discussions would work like A, but are not enabled on the repository; turning them on is
a setting change, so A uses an issue.

## Recommendation: A

A pinned issue, "A hosted relay: would you pay for one?", and one short paragraph that links to
it, on the home page and in the v0.1.1 announcement post (#93), with the same line added to
`docs/ROADMAP.md`:

> A relay run for you, for a fee, may come later. If you would pay for one, say so on
> [issue #N](https://github.com/Nepiii/agent-inbox-protocol/issues/N): a 👍 is enough. It is
> public, and needs a GitHub account; the project counts the reactions and answers there.

Why A:

- **Nothing new is collected or kept by the project.** The person decides what is public, and
  can take it back. The site gains a link, not a form; the footer stays true word for word.
- **It is countable and answerable today**, with no new account, credential or service.
- **It is honest about its limit:** it reaches people with a GitHub account who are willing to
  say so in public. For this project's first users, people who run an agent and a terminal,
  that is most of them.

A private route (B or C) is a later step, if A shows interest but people say they want to ask
in private. B needs a mailbox the project does not have; C needs storage, retention and a
security review of its own. Either is the Product Lead's call when the time comes.

## What is counted, and what is not

- The count is the issue's 👍 reactions, and its comments that say they would pay. Neither is
  a commitment: it is a signal, not a list of customers.
- The project does not copy the accounts that react anywhere else, and does not write to them
  except in the issue.

## Done

- The issue exists and is pinned; the home page, the announcement and the roadmap link to it,
  live with the v0.1.1 announcement.
- The count is read with `gh api repos/Nepiii/agent-inbox-protocol/issues/N/reactions`.
- The footer and the visibility page are unchanged and still true.
