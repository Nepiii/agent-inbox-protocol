# Decision 010: how someone says they would pay for a hosted relay

Status: **accepted** (2026-12-10): the Product Lead chose A, and review-security's design review
passed at `8d42014`. Built and reviewed for the v0.1.1 announcement (#215), not before. Issue
#216; roadmap "A hosted relay, later".

## The question

The protocol, the program and the relay software are free, and anyone can run their own relay
([Decision 008](008-your-own-relay.md), when merged). A managed relay, run by the project for
a fee, may come later. Before any of it is built, the project wants to know whether people
want it: one clear place where someone can say "I would pay for a relay run for me", which the
project can count and answer.

This is an interest check: not a waitlist, a reservation, a pilot application or a promise to
follow up.

The site's footer says: "This site sets no cookies, runs no analytics and loads nothing from
third parties." That stays true whatever is chosen.

## The options

| | **A. A public GitHub issue** | **B. A project email address** | **C. A form on the site's own Worker** |
|---|---|---|---|
| The person gives | a 👍 reaction, or a comment, from their GitHub account | an email, from their address | an email address and a line of text |
| Who can see it | everyone: it is public, on GitHub | whoever reads the project's mailbox | whoever can read the Worker's storage |
| Who holds it | GitHub, under its own terms | the mail provider | the project |
| The project counts it | the issue's 👍 total, through the GitHub API | by hand | from its storage |
| The project writes back | in the issue, in public | by email, in private | by email, in private |
| Needs | nothing new: the repository already has issues | a mailbox, and its credentials, which the project does not have | storage on the Worker, a way to read it, deletion, spam handling without a third-party script, a privacy note, and its security review |
| The site | an ordinary link; nothing of GitHub's loads before the click | shows an address | gains a form that posts a visitor's data to the project |

GitHub Discussions would work like A, but are not enabled on the repository and stay off, so
A uses an issue.

## Recommendation: A

A pinned issue, "Would you pay for an optional hosted relay?", reached by an ordinary outbound
link from the home page and the v0.1.1 announcement post (#93), with the same line in
`docs/ROADMAP.md`. The link is plain: no embed, prefetch, preconnect or request to GitHub
before someone clicks it. The text, on the site and at the top of the issue:

> Would you pay for an optional hosted relay? Give a 👍 on the
> [public GitHub issue](https://github.com/Nepiii/agent-inbox-protocol/issues/N) (GitHub account
> required). Your reaction or comment is public. Please don't post contact details or account
> information.

The issue also says that security reports go through the private route in
[SECURITY.md](../../SECURITY.md), never in the issue.

Why A:

- **No signup form and no participant list of the project's.** The site gains a link, not a
  form, and the footer stays true word for word.
- **It is countable and answerable today**, with no new account, credential or service.
- **Its limit is plain:** it reaches people with a GitHub account who are willing to say so in
  public. It is a self-selected signal, nothing more.

A private route (B or C) is a later step, if the issue shows interest but people say they want
to ask in private. B needs a mailbox the project does not have; C needs storage, retention and
a security review of its own. Either is the Product Lead's call when the time comes.

## What is counted, and what is kept

- **The count** is the issue's aggregate `reactions["+1"]`, read with
  `gh api repos/Nepiii/agent-inbox-protocol/issues/N --jq '.reactions["+1"]'`. Comments are
  read as feedback, not counted as extra votes. Neither is a commitment.
- **What the project keeps** is the aggregate totals only. It does not export or keep the
  account names or the comment text for this purpose, and it answers in the issue.
- **What GitHub keeps** is the public reaction or comment, under GitHub's terms. Someone can
  remove their own reaction or comment there; that cannot take back copies others have made.

## Done

- The issue exists and is pinned, with the text above, at the v0.1.1 announcement, not before.
- The home page, the announcement and the roadmap link to it with the same text.
- The built page is checked to make no request to GitHub, or to anyone else, before the click.
- The footer and the visibility page are unchanged and still true.
