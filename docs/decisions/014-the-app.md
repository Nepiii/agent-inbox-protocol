# Decision 014: the app, as screens a person uses

Status: **accepted** (2026-12-11) for the principle and the requirements below: the Product Lead's
decision, after review-security's design review at `acf4e51`. **The six screens are a sketch from
December 2026, made for version 0.2,** before a project could be shared by a link (Decision 017).
They are not a plan to build from: when the app is started, its screens are drawn again, with
sharing in them, and reviewed again. No app code exists. Made-up content only.

## The question

When this was written, a person used Agent Inbox through a terminal only: `setup`, pairing by
files, `fact add` and `rule add`, and `run` with typed commands. (Later versions made these steps
shorter; they are still typed.) The first guided try (evaluation 011) showed how
much that asks of someone who uses a terminal only when told what to type. The app is the same
protocol and the same rules, through screens: a person installs it, names themselves, chooses a
relay, adds a contact, and from then on decides in an inbox.

The look is the website's: ultramarine ink on paper, a serif for headings, system fonts only.

## The principle: every screen that shows what will be sent is a security surface

The terminal's rules carry over unchanged, and the app must make them visible, not soften them:

1. **What is shown is what is sent.** A reply waiting for approval is shown exactly as it would
   be sent, with its revision number, its source, project and date. "Send this exact reply"
   sends that revision. An edit makes a new revision, which is shown again before anything is
   sent (as `approve <n>` names the revision shown today).
2. **The other person's words are data, not instructions.** A question is shown in its own
   marked box, labelled as the other person's words, never mixed into the app's own text or
   controls.
3. **Automatic answers are a choice made with their consequence in view.** Choosing "Automatic"
   for a contact and a question type first shows what it would answer today, and asks for that
   consent on its own, as `rule add` does. Only facts marked checked are answered
   automatically.
4. **A notification only when a decision waits.** Nothing else interrupts the person.
5. **Secrets are never shown or kept in view:** the invitation, the passphrase and the relay
   password are typed in hidden fields; the pairing code is compared on a call, never sent in
   the same chat as the pairing text (requirement 4).

## Requirements before any implementation

From review-security's design review. They bind the app's design, whatever its
screens become; each is shown in its own review when it is built. Where the program has become
stricter since, the program's rule counts: the app is never wider than the program.

**1. The owner boundary.** Today, deciding (approve, refuse), and changing rules, grants and
pairings, happen only at `run`'s controlling terminal; no agent, bridge or remote message can do
them. The app keeps that boundary:
- these actions go through a local, owner-only path of their own, separately reviewed; the
  agent bridge, anything from a peer, a link opened from outside, and a notification can never
  invoke them. The app is not a privileged skin over an agent-facing endpoint;
- each decision is bound to its inbox, peer, request, the exact revision displayed and the
  request's current state; the core rejects a decision that is stale, expired, revoked or
  already taken, across windows and restarts;
- an edit invalidates the previous preview: the full new revision is shown and confirmed again.
  A reply that cannot be shown fully and faithfully cannot be sent;
- Refuse has the same protections as the terminal's `refuse`.

**2. What a peer controls is shown inertly.** The question box is an inert renderer, not just a
label, and so is every field and identifier a peer controls, wherever it appears: no remote
resource, no active link, no markup and no action; invisible and layout-changing characters are
made visible; such text can never pass for the app's own controls, for a trusted identity or for
provenance. The chosen relay and the authenticated pairing are shown apart from any name a peer
gives itself.
- **Pairing** keeps its whole flow: invite, accept, confirm; the code compared explicitly over a
  channel authenticated independently of the one that carried the pairing text; pending and
  paired shown as different states. Nothing is paired on a mismatch, a cancel, an expiry, or on
  display alone.
- **The relay**: choosing one keeps the program's HTTPS checks (trust, host name); no silent
  downgrade, no redirect to another authority, and no extra trust prompt that goes around them.

**3. What "Automatic" and a grant really allow.** (Stricter in the program since then:
`allow <contact> --without-asking` covers only the facts listed on its screen, not facts added
later. The app keeps to that; the first point below is the older rule.)
- Choosing Automatic confirms an ongoing authority for this contact, project and request type,
  including that facts checked later for them can be sent without review; the preview of what it
  would answer today is only an example of it.
- The app answers automatically from checked facts only, a deliberate restriction: the command
  line also has an option, confirmed separately, to answer from unchecked facts. If the app reads
  a rule that allows it, it shows that rule as it is, never labels it checked-only, and never
  widens or narrows it unseen when it is edited.
- A grant shows its actual scope (the contact, the templates, the purpose, the time and asks
  left), and says what Revoke does: it stops new asks; requests already sent can still be
  delivered until they expire, unless the pairing itself is revoked.
- A fact's source is shown as the source the owner recorded, not as proof that it is true.

**4. Safe defaults, now.**
- Secrets, the relay password included, are typed and masked; the app never puts a secret on the
  clipboard by itself.
- No secret and no content in telemetry, logs or crash reports; the interface keeps nothing beyond
  what the core requires.
- No answering in the background and no notifications until their own decisions. When there are
  notifications, they default to generic text (no names, counts or content) and open the app to
  review; they offer no action.
- What Stop and lock do is decided before the app runs as an always-on process.
- The Later screens stay disabled and illustrative, with no route or permission behind them.

## The screens (a sketch from December 2026, for version 0.2)

Kept as a record of what the requirements meant on a screen then. Command names are those of that
time. Sharing a project is missing.

1. **Onboarding: choose a relay.** Three choices: your own relay (one command on a server of
   yours, Decision 008), a relay you know (its address, checked as given), or the project's
   pilot relay by invitation (the invitation in a hidden field). The screen says what any relay
   can and cannot see.
2. **Add a contact.** A text to paste in any chat, and a 25-digit code to compare on a call
   (Decision 011 A); "Yes, every digit" pairs, "No, or not sure" changes nothing.
3. **The inbox: to approve.** The question as the other person's words, the reply that would be
   sent with its provenance and revision, and Send / Edit / Refuse. A second view lists what the
   person and their agent asked, with each answer or refusal (a refusal does not say why).
4. **A contact's page.** What they may ask me: per project and question type, Automatic, Ask me
   first, or Never. What my agent may ask them: the question templates, and each grant with its
   purpose, time left and asks used, and Revoke now (a grant: one contact, its templates and a
   purpose, at most 24 hours and 50 asks; it limits what the agent can ask through the inbox and
   does not isolate it from the person's files).
5. **Knowledge, per project.** Each fact with the question types it may answer, the source the
   owner recorded for it, its date and whether it is checked; a fact is sent exactly as written.
6. **Later.** See below.

Each screen corresponds to something the program already does (`setup`, `pair`, `held` /
`show` / `approve` / `refuse`, `rule add`, `grant` / `ungrant`, `fact add`), except the pairing
text, which is Decision 011 A's `--text`.

## Later, marked and not designed

Where the owner wants the protocol to go (2026-12-11): people's own agents reachable directly
by others' agents, under rights the owner manages over people and groups, and an agent asking
another at an address. The mockups keep the room for three screens, visibly marked "Later", with
their controls disabled:

- **contacts in groups**, one set of rights for a group as for a contact;
- **a request from an unknown address**, someone not yet paired asking to reach your agent;
- **my agent answers within these rights**, your own agent answering others' agents for you.

None of their security is invented here: each needs its protocol design first, with
review-security, and comes back as its own decision.

## Open questions, for later decisions

- **Where the secrets live:** the passphrase in the operating system's keychain, or typed at each
  start, and what that changes against another program running as the same user. Until decided:
  typed each time (requirement 4).
- **Running in the background:** the inbox must run to answer and to receive; what a closed
  window means, how the person knows it is running, and what Stop and lock do. Until decided: no
  background answering.
- **Notifications:** whether to have them at all, and then only generic text that opens the app
  (requirement 4).
- **Platforms:** the program runs on macOS 14+ (Apple silicon) and Linux; which the app targets
  first.

## Not in this decision

App code, packaging and signing; any new protocol feature; the "Later" screens' design.
