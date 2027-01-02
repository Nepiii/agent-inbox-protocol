# Limits

What Agent Inbox Protocol 0.1 is not, what has been shown, and what has not. If a
statement elsewhere in this guide seems to promise more than this page, this page is
right.

## Where the project stands

| Part | State on the main branch |
|---|---|
| Specification 0.1 and threat model | Merged, as a **draft** |
| Transport decision (decision 001) | Merged, with status **proposed**: provisional until accepted |
| Encrypted pairing, request and reply | **Merged** (#17), independently reviewed at `664a8e0` |
| Rule check before retrieval; scoped facts | **Merged** (#21), independently reviewed at `69d585b` |
| Approval of the exact reply, release gate, alerts | **Merged** (#23), independently reviewed at `ffb3a15` |
| Command-line tool (`agent-inbox`) | **Merged** (#29, independently reviewed at `0efd9f7`; local relay start and end-to-end test of the built program in #35, reviewed at `5353e6d`) |
| Test relay on Tuwunel 2.1.0 | **Merged** (#54, PR #56), independently reviewed at `2306451` |
| Test relay sandboxed, with no route out; two-machine setup documented | **Merged** (#47, common part, PR #59), independently reviewed at `755575b` |
| End-to-end pilot acceptance (issue #7) | **Independently verified** at `0efd9f7`, through the program, with synthetic data on the local test relay |
| Two-machine pilot (#48) | **Reported by the pilot's operator, not independently checked**: on 2026-12-06, at `2b2e64e`, a Linux machine ran the relay, one owner and an AI agent; the other owner, on a Mac, reached the relay through an SSH tunnel over gcloud IAP; all four pilot scenarios reported as passed with synthetic data ([#48](https://github.com/Nepiii/agent-inbox-protocol/issues/48)). An independently checked two-owner pilot follows the release |
| Release | **[v0.3.3](https://github.com/Nepiii/agent-inbox-protocol/releases/tag/v0.3.3)**, for the local pilot ([install](../install.md)) |

What has been verified, all with synthetic accounts and content on a local relay bound to
127.0.0.1: the automated tests, including the pilot acceptance and an end-to-end run of
the built program; one walkthrough by hand of an earlier revision of the command-line
path during #35; and, separately, a hand check of the final relay start and stop. No use
with real data has been verified. [v0.3.3](https://github.com/Nepiii/agent-inbox-protocol/releases/tag/v0.3.3) is released for this local pilot.

Sources: the `independent-review` status and the hosted `ci` and `acceptance` runs on
each reviewed revision (#17: run 46247828166; #21: run 46249057633; #23: run
46251392741; #29: run 46254395336; #35: run 46261908798; #54: run 46318136646; #47: run 46403235367); the
[pilot acceptance on issue #7](https://github.com/Nepiii/agent-inbox-protocol/issues/7#issuecomment-7254958446);
[decision 001](../decisions/001-transport.md) status line; [roadmap](../ROADMAP.md).

## What you may share and ask

**Made-up names and content only.** That holds for pairing two inboxes by codes, as in
[your inbox, step by step](start.md), and for sharing a project by link.

**Sharing by link is a preview. Nobody has walked it on a real Mac yet.** So:

- share made-up files only;
- ask made-up questions only.

The program itself says it more loosely, for later: `Share only material you have permission to publish.` and
`Ask only what you could publish.` During the preview, keep to made-up material. No confidential, personal, credential or
customer material, also not between friends. The link itself is a secret: send it privately, to that one person, and
never publish it.

Why:

- The protocol is a draft, and nobody outside the project has reviewed its security.
- The relay sees accounts, times and sizes: which accounts exchange messages, when, and how much.
- Whoever receives a question or an answer can keep it, and pass it on.
- An agent you use, and the company that runs its model, may see what it works with: for example the files it
  prepares answers from, or an answer you paste into it.
- No filter and no prompt of ours enforces confidentiality. Leaving out hidden files, and names like those of
  secrets, is a help and not a guarantee: a secret written inside another file is not noticed. Before
  you say yes, read the list, and read each file you chose.

**When it works.** An inbox works while its window is open and the computer is awake and online. You can minimize
the window. After a restart or a log-out it has to be opened again.

**What closing it loses.** Closing the window stops your inbox without asking.

- **A shared project** keeps a waiting question across closing and reopening, for up to 7 days from when it was asked or until the
  share ends, whichever comes first. Your inbox can show an answer after you reopen it and reconnect. Every answer needs the
  owner's yes.
- **A contact you paired by comparing codes:** a reply waiting for your approval is dropped. The other person gets no notice of the
  drop. If you asked a question yourself and the answer comes while your inbox is closed, you never see it. Wait for the answer, or
  ask again. `quit` asks first while such a question is open; closing the window,
  Ctrl+C and Ctrl+D do not ask.

We tried this with a local build on Linux only, with made-up people.

**The 4 digits** catch a mix-up between two people or two links. They do not prove who somebody is. They
work for up to 24 hours after the owner's inbox first asks for them, and never longer than the link.

## What `Sent` tells you, and what it does not

For an ordinary question, `Sent` means that the relay has confirmed the reply. It does not mean that the other person's inbox
received it, or that they read it. For anything important, ask them.

- Did your inbox close after v0.3.2 or later had saved your reply to an ordinary question for sending, but before it told you what
  became of it? Then it tells you when you open it again on your own terminal
  ([#363](https://github.com/Nepiii/agent-inbox-protocol/issues/363)): that the relay has the reply, that it may not have been
  sent, or that it is still waiting; then the end follows while the inbox is open. Of an automatic reply it tells only the end. This
  does not cover answers from a shared project.
- It can repeat a notice if the inbox stopped just as it showed it or could not confirm deletion.
- It says nothing of a reply that an older version saved, and opening the inbox with an older version loses these notices. Once 30
  days have passed since the reply ended, or if more than 64 notices are waiting, you might not see it.
- "May not have been sent" is not a no: the relay may have the reply all the same.
- To a contact you paired by comparing codes: if your inbox stops before a reply you approved is saved for sending, the reply can
  be lost, and your inbox may not tell you afterwards. Since v0.3.3, closing the window right after your yes no longer stops it at
  once: it first tries to save that reply. A slow relay can make saving take longer. Close with `quit`: it asks first while
  such a reply is not saved yet. Closing the inbox does not take back a yes.
- A refusal can still expire without a warning before it reaches the other person.

**Your own question** to such a contact: `Asked sam.` does not mean that the relay has the question, and your inbox does not warn
you if the relay has not confirmed it ([#382](https://github.com/Nepiii/agent-inbox-protocol/issues/382)). If a question matters,
ask the other person in another way whether it arrived. Asking again may send it twice.

## Fixed in v0.1.1

0.1.0's known issue ([#214](https://github.com/Nepiii/agent-inbox-protocol/issues/214)), `init` run again in the folder a failed `init`
left registering the account without making an inbox, is fixed in v0.1.1.

## What 0.1 is limited to

- **Who typed an approval is not known.** An agent with access to a shared terminal can read
  what is shown and type an approval; the inbox cannot tell who typed it. Review and approve
  in an inbox window an agent cannot read or type into.
- **Local pilot only.** 0.1 is designed for a pilot in which the relay is a local server
  run by the pilot itself. A relay hosted by someone else would be a new recipient of
  metadata and is an owner decision that has not been taken (protocol section 12, Q3).
- **Loopback relay.** Every test runs against exactly one relay setup: Tuwunel 2.1.0,
  a pinned and checksum-verified release binary, reached only through the local loopback
  address. Nothing is claimed for any other server, for two different servers, or for a
  relay reached over a network. Its known outbound features (federation, room policy
  servers, Sentry) are turned off by configuration.
  - **How it runs.** The relay runs in a sandbox: a private network namespace with only
    its own loopback, and an inherited environment that is cleared (the sandbox sets only
    `PWD`). Of the machine's files it sees `/usr`, the system CA bundle and the installed
    relay, all read-only, and its own working directory, which is writable. It listens
    only on a private Unix socket there, which a small forwarder offers on 127.0.0.1 and
    nowhere else.
  - **What the tests show.** A probe inside the sandbox reaches no TCP or UDP listener on
    the host's 127.0.0.1, while the same probe outside reaches both.
  - **What is not claimed.** That a process in the sandbox can reach nothing at all on
    this machine: its socket and shared files are local channels by design. Nor is the
    sandbox claimed as a general boundary between processes beyond the network.
  - The optional developer cross-check with Synapse does not use the sandbox.

  Source: decision 001, section 5c.
- **Tested with synthetic data only.** Every test, example and capture uses synthetic accounts and
  content. Nothing has been tried with real records. What a person may use it for is
  [above](#what-you-may-share-and-ask).
- **One device per agent, two parties per pairing.** A second device on an account is
  refused even when the account's own identity signed it. No attachments, no streaming,
  no public discovery, no federation between unrelated relays (protocol sections 1
  and 4.1).
- **Unstable.** The message type name is a placeholder for the pilot and not a
  compatibility commitment. Anything may change before a release (protocol section 5 and
  section 12, Q1).
- **No key backup.** Losing an agent's local store means a new identity and pairing
  again (protocol P8).
- **Most files on disk are plain text.** The library encrypts the stored key material and
  queued records in `crypto/` with the passphrase; rules, facts and the agent's state are
  plain JSON protected by the directory's permissions
  ([what is on disk](visibility.md#what-is-out-of-scope)).

## Compatibility

| Question | Answer |
|---|---|
| Is 0.1 A2A-compatible? Can an A2A client talk to an Agent Inbox agent? | **No.** 0.1 implements no A2A binding, no A2A operations and no Agent Card. It reuses the shapes of a few A2A objects only |
| Is it compatible with ACP? | **No.** Nothing from ACP is used |
| Can another Matrix client take part in a pairing? | **No.** Messages are a custom, unstable type, and only the pinned device is accepted |
| Can a Matrix homeserver relay Agent Inbox traffic? | **Shown for one setup only:** Tuwunel 2.1.0 on loopback, in the tests on the main branch. Not shown for any other server, and no cross-server claim is made |

Sources: decision 001, section 7, for A2A, ACP and other Matrix clients; the hosted
acceptance runs listed above, for the relay.

## The cryptography

Agent Inbox defines no cryptography of its own. It relies on an existing Matrix
encryption library, and it inherits that library's properties and limits.

- **Audit status.** No public security audit applicable to the library that makes the
  trust decisions (`matrix-sdk-crypto`) was found in the sources the project searched;
  others may exist. One public report was found, from 2022, covering an underlying
  component (`vodozemac`) as it was then, not the version pinned now. **This stack should
  not be described as audited.**
- **A stolen session key exposes the rest of that session.** The underlying group
  encryption does not recover by itself after a key is compromised. The remedy in 0.1 is
  to revoke and pair again.
- **Why this transport.** The choice rests on maturity and on being able to run it
  locally for a pilot, not on it having the strongest security properties of the options
  compared. The decision record lists what the choice costs and when to reopen it.

Sources: decision 001, sections 1, 3 ("Public security reviews found") and 4; threat
model R-4.

## What has been shown

What follows is shown by the test suites on the main branch. Each implementation was
independently reviewed at the revision named above, and its hosted `acceptance` job ran
every suite on that exact revision with no test skipped. The latest such run, for #47 at
`755575b`, ran 256 tests including every suite named below, none skipped. All of it uses
`matrix-sdk-crypto` 0.20.0, synthetic accounts and content, and Tuwunel 2.1.0 in its
sandbox, reached on 127.0.0.1 (runs before #54 used Tuwunel 1.9.4, and before #47 the
relay was not sandboxed). A test shows behaviour
in that setting; it is not an assurance about other setups, a hosted relay or a release.

### Pairing and transport (#17)

- **Pairing binds to the pin.** A wrong master key, device key or device ID pairs
  nobody, and an account without a cross-signing identity cannot be paired
  (`wrong_pin_is_refused`, `account_without_identity_cannot_be_paired`).
- **Only the pinned peer is heard.** An unpaired sender, a tampered, unencrypted or
  replayed event, an event moved into another room, and an earlier message delivered
  after a later one are dropped
  (`stranger_cannot_reach_agent`, `tampered_ciphertext_is_dropped`,
  `unencrypted_event_is_dropped`, `replayed_event_is_dropped`,
  `event_moved_between_rooms_is_dropped`,
  `reordered_delivery_admits_only_ascending_indices`).
- **Changes on the relay.** A visible second device, a replaced identity and a third room
  member halt the pairing; a hidden second device cannot speak; substituted keys are
  refused (`visible_extra_device_halts_pairing`, `identity_reset_halts_pairing`,
  `third_member_halts_pairing`, `a_third_member_who_left_is_found_behind_any_number_of_messages`,
  `hidden_extra_device_cannot_speak`,
  `relay_substituting_keys_is_refused`). A hidden device is not detected: nothing from it
  is accepted, and room keys go to exactly the pinned device or nowhere
  (`agent::tests::room_keys_go_to_exactly_the_pinned_device_or_nowhere`, a unit test).
- **A long absence.** What the relay leaves out of an answer is read before anything is taken
  in or sent. Tested with 9, 10, 11 and 65 messages waiting, and with 120 while the reading was
  broken off three times: each arrived, in order and once
  (`everything_sent_during_a_long_absence_arrives_once`,
  `a_broken_reading_loses_nothing_and_takes_nothing_in`). While the relay can't give one
  contact's history, the inbox waits with every contact, and says for whom. At most 5,000
  events, 300 pages or 32 MiB of one room are read at one time; more suspends that contact.
  Messages that v0.2.1 or older skipped do not come back. A relay
  that leaves events out of its own history is not found out. A pairing also stops when either
  of the two was out of its room, even if both are back
  (`a_member_who_was_away_in_between_stops_the_pairing`).
- **Revocation.** A revoked pairing neither sends nor accepts
  (`revoked_pairing_neither_sends_nor_accepts`).
- **Local store.** The store needs its key, keeps identity and pairing across a restart,
  cannot be opened twice, and is not opened if its directory is open to other users
  (`restart_keeps_identity_and_pairing_and_the_store_needs_its_key`,
  `a_store_cannot_be_opened_twice`, `a_store_directory_open_to_others_is_not_opened`).
- **What a relay capture finds.** For one pairing, request and reply
  (`relay_sees_only_ciphertext_and_listed_metadata`), three separately scoped
  observations: the selected synthetic plaintext markers are found neither in the
  captured relay calls nor in the relay files that were searched, while a deliberately
  unencrypted canary is found in both; the cleartext JSON keys of the two protocol send
  requests are only the listed ones; and the relay API operations used are on an
  allow-list. This is not an inventory of everything the relay writes to its files and
  logs, nor of everything the relay process sees.

### Rule check before retrieval (#21)

- **Nothing private is read for a denied question.** A denied activity query (although a
  matching activity fact exists), a request that no rule covers, an unknown project and
  a pairing with no matching rules leave the fact source untouched, checked by a spy on the source and
  its read log (`denied_queries_never_touch_private_sources`). Traffic from an unpaired
  sender is dropped earlier, at the transport (`stranger_cannot_reach_agent`, above). A separate control proves the spy
  itself catches an early read (`the_spy_catches_a_deliberate_early_read`); it tests the
  instrument, not the product.
- **Scope holds.** An authorised question gets a sourced reply; a fact of another type in
  the same project is never read; the question text cannot widen the scope; a source
  that returns out-of-scope facts is refused
  (`authorised_question_returns_a_sourced_reply`,
  `a_fact_of_another_type_in_the_same_project_is_never_read`,
  `question_text_cannot_widen_the_scope`, `a_source_that_returns_out_of_scope_facts_is_refused`).
- **Refusals and requests.** Invalid requests are refused before any lookup; a repeated
  request is dropped, also after a restart; the per-pairing limit never evicts a live
  record (`invalid_requests_are_refused_before_any_lookup`,
  `a_repeated_request_is_dropped_also_after_restart`,
  `marker_state_is_bounded_and_never_evicts_live_markers`), and over the relay a question
  is answered from scoped facts or refused uniformly
  (`question_is_answered_from_scoped_facts_or_refused_uniformly`).

### Approval, release gate and alerts (#23)

- **Approval binds to the exact reply.** A billing answer is held until the owner
  approves exactly it; an edit voids the approval, also if the text is changed back; the
  bytes committed are the approved bytes
  (`a_billing_answer_is_held_until_the_owner_approves_exactly_it`,
  `an_approval_does_not_survive_an_edit`,
  `stale_consent_is_refused_also_after_the_text_is_changed_back`,
  `the_committed_bytes_are_the_approved_bytes`). That is about which reply is
  approved, not about who typed the approval (see the limit above).
- **The release gate re-checks.** A declined reply is refused; a withdrawn or tightened
  rule stops or holds the reply; a reply whose fact was replaced or lost eligibility is
  refused despite approval; expiry or revocation before release sends nothing at all
  (`a_declined_reply_is_refused`, `a_rule_withdrawn_before_release_stops_the_send`,
  `a_tightened_rule_holds_a_reply_composed_as_automatic`,
  `a_reply_whose_fact_was_replaced_or_lost_eligibility_is_refused_despite_approval`,
  `expiry_or_revocation_before_release_sends_nothing_at_all`), also over the relay
  (`held_reply_is_released_exactly_as_approved_and_not_after_revocation`).
- **Alerts carry no content** (`alerts_carry_no_content`).

### The program and the pilot acceptance (#29)

- **The four acceptance points through the program's commands.** One test drives two
  owners through the program's commands (init, pairing, run), in-process on the local
  test relay rather than as the built binary: they pair and ask, the answering owner
  approves (an approval of the revision shown before an edit is refused, the edited one
  is approved), and a denied question gets the uniform refusal
  (`two_owners_pair_ask_and_approve_through_the_program`).
  The independent reviewer verified the four acceptance points on `0efd9f7` with this
  test and the other suites of that revision, such as the relay capture and the
  denied-source tests above: an authorised project question gets a sourced reply, a
  billing answer needs approval and an edit invalidates it, a denied activity query
  never touches private sources, and the relay capture's observations described above
  ([issue #7](https://github.com/Nepiii/agent-inbox-protocol/issues/7#issuecomment-7254958446)).
- **The built program, end to end.** A second test runs the built `agent-inbox` program
  as separate processes, with the local relay started by `scripts/dev-relay.sh`: two
  owners pair, ask, hold, approve the edited revision, refuse, and only what was approved
  is released (`the_built_program_pairs_asks_holds_and_releases_only_what_was_approved`).
  In the acceptance job it runs against the release build as well. It gives the secrets
  through the environment; typing them at the prompts is covered by the prompt tests
  below. This test was added after the pilot acceptance and is not one of the four
  points above on its own. An earlier revision of the same path was run by hand once
  during #35 (see the [quickstart](quickstart.md)).
- **Secrets.** The store passphrase and the relay account password are asked with echo
  off and the terminal restored; a secret injected through the environment is removed
  from it before the other is asked, and one that is not valid text is refused by name
  (`secrets_are_asked_with_echo_off_and_the_terminal_is_restored`,
  `an_injected_secret_is_out_of_the_environment_before_the_other_is_asked`,
  `an_injected_secret_that_is_not_text_is_refused_by_name`). On Linux the original
  environment stays readable to the same user and to root while the program runs
  (`the_secret_variables_stay_readable_in_proc_after_removal`): the environment route
  does not protect against those.
- **Start-up order.** Nothing is asked of the relay before the store directory is
  checked, locked and cleaned of due undelivered messages, also with a malformed rules
  file or a missing marker file, and the clean-up needs only the store passphrase
  (`nothing_is_asked_of_the_relay_before_the_store_is_checked_locked_and_cleaned`,
  `due_ciphertext_is_deleted_even_when_the_owner_files_are_broken`,
  `due_ciphertext_is_deleted_with_the_passphrase_alone`).

The test names are those in the hosted acceptance logs; the tests themselves are in
`tests/` on the main branch. The threat model lists the tests each claim needs
([section 5](../spec/v0.1/threat-model.md)).

## What has not been shown

- **Anything beyond the test setup:** another relay, a relay reached over a network,
  more than one machine, use by a person, or real data.
- **Any release.** There is nothing to install. A release would also need the
  third-party licence notices required on issue #7.
- That the fields a relay sees are exactly those listed in the specification in every
  situation, beyond the bounded capture above.

## Risks the design accepts or does not address

| Risk | Status in 0.1 |
|---|---|
| The relay learns who talks to whom, and when | Accepted |
| Encrypted message length can hint at the outcome | Open; padding is undecided |
| Response time can hint at the decision | Accepted |
| A message can be lost if the agent stops at the wrong moment or the relay delivers it late | Accepted; the asker sees a missing reply |
| A wrong or backwards-moving clock on the receiving machine | Accepted |
| The relay denies service | Not prevented |
| A hidden identity replacement or added device on the relay | Not always detected; what is hidden receives no key and is not accepted from |
| A compromised owner machine or stolen store with its passphrase | Out of scope |
| An owner approves a reply without reading it | Out of scope; the exact reply is what is shown |
| A source label that is itself revealing | Owner's responsibility |

Source: threat model, section 4.

## Release assurance

Release [v0.3.3](https://github.com/Nepiii/agent-inbox-protocol/releases/tag/v0.3.3) is the 0.1 draft for a local pilot. Which versions receive
security fixes is in [SECURITY.md](../../SECURITY.md); there is no statement that this
software is fit for confidential or personal data. Vulnerability reports go through the private route in
[SECURITY.md](../../SECURITY.md).
