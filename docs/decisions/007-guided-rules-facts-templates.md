# Decision 007: writing rules, facts and templates without editing JSON

Status: **accepted** (2026-12-10): review-security's design GO at 05bc734d, and the
Product Lead's agreement. Follows Decision 003. Synthetic data only.

## 1. The problem

After pairing (the guide's step 4) and connecting an agent (step 6), nothing can be asked
or answered until the owner writes JSON by hand:

- **`rules.json`** (the answering side): which peer may ask which request type about which
  project, and whether the answer goes out automatically, after the owner's approval, or
  never (protocol 8.1). It names a pairing ID, which differs on each side.
- **`facts.json`** (the answering side): what can be answered, with its project, the request
  types it may answer, and its provenance label (protocol 7).
- **`templates.json`** (the asking side): the questions the owner's agent may fill in, with
  fixed-kind inputs (agent requester 5.1).

The guide and the quickstarts send people to copy and edit example files. Evaluation 007
copied them. That is the next wall after connecting an agent.

**The goal:** a person writes a rule, a fact and a template by answering questions at the
terminal, one at a time, each checked as `setup` checks its answers, and sees in plain
words what each one allows before it is written.

**What must not change:**
- The file formats and their semantics (protocol 7 and 8.1, agent requester 5.1); scripts
  keep writing JSON.
- The loaders: `run` reads the files at start and rejects what it rejects today.
- These files are the owner's consent:
  - a rule's decision is what may be answered without the owner;
  - a fact's `answers` list is what reaches it (F3, F5);
  - a template's text is what the agent may send in the owner's words (T3).

  A guided command may make these choices easier to make, never easier to make by accident.

## 2. Proposal

Three commands, at the owner's terminal only (like `approve`): no `--json`, no
`--non-interactive`, and no answers read from standard input. Scripts write the files.

```
agent-inbox --dir . rule add
agent-inbox --dir . fact add
agent-inbox --dir . template add
agent-inbox --dir . rules        # lists, one line each, in words
agent-inbox --dir . facts
agent-inbox --dir . templates
agent-inbox --dir . rule remove <n>   (and fact remove, template remove)
```

### 2a. What every one of them does the same way

- **One question at a time.** Each answer is checked when it is given, and asked again with
  the reason, as `setup` does.
- **Nothing is written until the end.** Then a summary in words, `Write this rule? [y/N]`;
  only `y` or `yes` writes. This confirmation is about writing the file. Automatic disclosure
  has its own confirmation (2b, 2c), and this one never stands in for it.
- **`run` must be stopped.** A command opens the inbox as every command does: the checked
  private store directory (`Claimed::new`) and its owner lock, `agent.lock`. While `run`
  holds the lock, the command refuses with `run is using this inbox: quit it first`. The
  lock is held from the first read to the end of the write, so no other `agent-inbox`
  process changes the files meanwhile.
- **The owning terminal is a gate for the person, not isolation.** Any process running as
  the owner can still write these files directly (configuration C), and the commands do
  not change that.
- **What the owner reviewed is what is changed.** The command keeps the exact bytes it
  read. Immediately before the write, still under the lock, it reads the file again. If the
  bytes differ, it refuses and writes nothing (`rules.json changed while you were answering;
  nothing was written: run the command again`). For `remove <n>` and for a replace, the
  entry at that number must also still be the one shown.
- **Reading a file:**
  - A file that does not parse as JSON is refused, with nothing written. So is a file with
    a repeated key in any object, checked on the bytes before the file becomes a JSON value,
    because a round trip would silently keep only one of the two. A file is never "fixed".
  - Every existing entry, and every field in it (including fields this version does not
    know), is carried as the JSON value read: nothing is re-built, dropped or repaired.
- **The whole file must still load, with nothing rejected that was not rejected before.**
  The new file is checked with the same loaders `run` uses. `rules.json` fails as a whole.
  `facts.json` and `templates.json` load entry by entry and can reject an entry without a
  file-level error, so the gate is explicit:
  - the new entry must be accepted;
  - every entry accepted before must still be accepted;
  - entries already rejected stay as they were, are listed, and are never removed or
    repaired by an add.
- **Writing** (the Product Lead, 2026-12-10, and review-security):
  - The file is rewritten pretty-printed; layout can be lost, data cannot.
  - The previous file's exact bytes go to `<name>.bak`.
  - Then the new file is written. Both are written as the store writes its private files:
    created in the checked directory without following links (`O_NOFOLLOW`, exclusive
    creation of a temporary name), mode 0600, flushed and synced, then renamed into place,
    and the directory synced.
  - The command says in one line that the previous file is kept as `<name>.bak`.
  - If the backup cannot be written, nothing else is: the command stops before touching
    the file.
- **After a crash** at any point, the file is either the old one or the new one, never a
  mix. If the crash came after the backup and before the rename, `<name>.bak` holds the
  same bytes as the file, and a temporary file may be left behind; the next command
  removes it under the lock.
- **Duplicates:** a rule for the same (peer, request type, project) already exists: say
  so, show it, and ask whether to replace it, defaulting to no. A template with the same
  ID: the same.
- **When an edit takes effect:** `run` reads the files only at start, so a change takes
  effect when `run` next starts. The command ends with `run reads this when it starts:
  start run again (agent-inbox --dir . run) to use it.`
  - Writing a rule or a fact sends nothing.
  - Writing a template sends nothing and grants nothing. An agent uses a template only
    through a grant, so after a restart it needs a new grant (`grant`) in that run.
- **Stored text is shown inert.** Values typed, IDs, labels, statements, template text and
  every validation message quoting them are printed with control and escape characters
  shown as visible escapes, never interpreted, and never echoed into a shell command.

### 2b. `rule add` (answering side)

1. **Which peer:** chosen from this inbox's pairings by number, shown with the peer's user
   ID and pairing ID (from `state.json`, as `status` reads it). No pairing ID is typed. A
   revoked pairing is not offered.
2. **Which request type:** chosen from the registry, each with its meaning (protocol 6).
3. **Which project:** typed, 1 to 128 bytes, with the projects already named in `facts.json`
   offered as choices.
4. **The decision:**
   - `needs-approval` (the default, offered first): `each answer waits for you to approve
     it in run`;
   - `auto`: `answers go out without you, from your facts`;
   - `refuse`: `every question is refused` (the same as no rule; useful to state it).
5. **For `auto`, the disclosure it allows, then its own confirmation:**
   - `requireReviewed` is on: only facts whose source the owner checked are used. Turning
     it off is a separate question, `Also answer from facts you have NOT checked against
     their source? [y/N]`, defaulting to no.
   - Shown before confirming:
     - the exact peer (user ID and pairing ID), project and request type;
     - **eligible today:** each fact this rule would answer from automatically, by its
       entry number and source label, with whether it is checked;
     - **in scope but not eligible:** the facts of that project and type that are
       unchecked (while `requireReviewed` is on);
     - what each answer discloses besides the answer itself: the source label and when the
       source recorded it;
     - one line: `any fact you add later for this project and type is answered
       automatically too`.
   - Then `Let answers to this peer leave without you? [y/N]`, defaulting to no. Without
     `y` the rule is not written as `auto`: the command offers `needs-approval` instead, or
     stops.
6. **The summary** names what it allows, then `Write this rule? [y/N]`.

### 2c. `fact add` (answering side)

1. **The project:** typed, with existing ones offered.
2. **The statement:** one line, at most 4000 characters, shown back inert.
3. **The request types it may answer:** chosen from the registry, one or several. When
   several are chosen, the F5 warning in one line: `a peer can reach this fact through
   whichever of these types has your most permissive rule`.
4. **The source label:** at most 128 characters. It **is sent** with every answer: `a
   label, never content; choose one you are happy to disclose`.
5. **When the source recorded it:** the date the source recorded the statement, not
   today's date. Typed as `YYYY-MM-DD`; there is no default. It is sent with every answer
   too, and the question says so.
6. **Checked against its source:** `Have you checked this statement against its source?
   [y/N]`, defaulting to no. Typing a fact is not checking it. `reviewed` is set only on
   `y`.
7. **Synonyms** are optional, comma-separated.
8. **What this fact becomes reachable through, before it is written:**
   - For the chosen project and types, the existing rules, by peer and decision.
   - If an `auto` rule would answer from this fact **after the next start of `run`** (an
     `auto` rule with `requireReviewed` and a checked fact, or an `auto` rule without
     `requireReviewed`, whether or not the fact is checked), the command names each such
     peer. It then asks `This fact will be answered to <peer> without you. Continue?
     [y/N]`, defaulting to no.
9. The summary, then `Write this fact? [y/N]`.

### 2d. `template add` (asking side)

1. **The ID** (`A-Z a-z 0-9 - _`, 1 to 64), the request type (chosen) and the project.
2. **The question's text**, with placeholders `{name}`. It is checked as T2 and T4 check
   it, with the reason shown.
3. **For each placeholder, its kind:** a choice (its values), a date, an integer (its
   minimum and maximum), or a reference (its maximum length). There is no free text (T1).
4. **How long a question stays valid:** 1 to 10080 minutes, 60 by default.
5. **The summary** shows the question as the peer will read it, with an example value for
   each input. It repeats T3 in one line: `this text is sent to the peer in your words;
   inputs limit the format, not the meaning: a choice, a reference or a number can still
   carry something sensitive`. Then `Write this template? [y/N]`.

### 2e. The listings and `remove`

- `rules`, `facts` and `templates` print one numbered line per entry, read with the same
  loaders. Entries `run` would reject are listed as rejected, with the reason, shown
  inert.
- **`facts` lists metadata only:** the entry number, the project, the allowed request
  types, the source label and whether it is checked. Statements are never printed in a
  bulk listing or a validation message.
- `remove <n>` shows that one entry and asks `[y/N]`. For a fact, its statement is shown
  for that confirmation only, inert, on the owner's terminal. The entry at `<n>` must
  still be the one shown when the file is written (2a).
- No listing or `remove` is reachable through `--json`, the bridge or the machine
  channel.

## 3. Trust: what changes and what does not

- **Nothing new leaves the machine.** These commands read and write local files only;
  nothing is sent.
- **Consent stays the owner's, and explicit:**
  - every write follows a summary in words and a `y`;
  - automatic disclosure has its own default-no confirmation, after the exact disclosure is
    shown: for a new `auto` rule, and for a new fact an existing `auto` rule would answer
    from. Answering from unchecked facts needs a further default-no answer;
  - the commands run at the owner's terminal only, so neither an agent through the bridge
    nor anything on standard input can add a rule, a fact or a template;
  - that terminal is a gate for the person, not isolation: an agent running as the owner
    can still write the JSON files directly (configuration C, no isolation). That is
    unchanged and stated in the docs.
- **The safer choice is the default:**
  - `needs-approval` is the default and offered first;
  - `requireReviewed` is on under `auto`;
  - a typed fact is unchecked unless the owner says it was checked against its source;
  - F5 and T3 are shown when they apply.
- **Answered by review-security (2026-12-10):**
  1. Keep `requireReviewed` on by default, and add a separate default-no confirmation for
     automatic disclosure (2b, 5).
  2. Typing is not checking: `reviewed` is its own default-no question (2c, 6).
  3. Listings show fact metadata only (2e).

- **For the implementation** (review-security, with the design GO):
  - Consent covers every input of what was shown, not only the file being changed. Under
    the lock, just before the write, the command checks again:
    - for `rule add`: the pairings in `state.json` and `facts.json`;
    - for `fact add`: `rules.json`.

    If any of them changed while a question was open, the command stops, writes nothing,
    and asks again from the start.
  - The line about facts added later appears only when such facts would be answered
    automatically. With `requireReviewed` on, that means only facts marked checked.
  - A replace or a `remove` asks about the entries it changes, and no others.
  - Cleanup after a crash removes only temporary files that are unambiguously the
    command's own.
  - The source label and the date are shown exactly as they will be written and sent.

## 4. Tests

- Each command driven at a pseudo-terminal:
  - a full happy path writes exactly the entry expected, and `run` loads it;
  - each refused answer is asked again with its reason;
  - `n`, an empty line or end of input writes nothing;
  - a duplicate asks before replacing;
  - a file `run` would reject after the change is refused, with nothing written.
- Standard input, `--json` and `--non-interactive` are refused. With `run` holding the
  lock, every command refuses.
- **Stale target:** the file changed between reading and writing, and the entry at `<n>`
  replaced, for `remove` and for a replace. Each is refused with nothing written.
- **Preservation:** unknown fields and already rejected entries survive an add, byte for
  byte as JSON values. A file with a repeated key is refused. `<name>.bak` holds the exact
  previous bytes.
- **Failures:** the backup cannot be written, so the file is untouched; a symlink at the
  file, the backup or the temporary name is not followed; an interrupted write leaves the
  old file or the new one whole.
- **Automatic disclosure:**
  - `auto` without its confirmation is not written;
  - unchecked facts need their own `y`;
  - a fact an existing `auto` rule would answer is named, and needs its `y`, including
    under an `auto` rule without `requireReviewed`.
- **A changed dependency:** a pairing, fact or rule changes while a question is open, and
  the command writes nothing and asks again.
- Statements never appear in `facts` or in a validation message. Stored text with control
  characters is printed inert.
- The F5 warning and the T3 line (with its sensitive-meaning clause) appear when they
  apply.

## 5. Order of work

1. This note, reviewed and agreed.
2. PR 1: `rule add`, `fact add`, the listings and `remove` (the answering side), with tests
   and `docs/cli.md`.
3. PR 2: `template add` and its listing.
4. The guide and the quickstarts (build-web), and an evaluation like 006 and 007.
