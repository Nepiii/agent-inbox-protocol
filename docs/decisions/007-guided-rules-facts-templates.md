# Decision 007: writing rules, facts and templates without editing JSON

Status: **proposed**. Design before code, for review by review-security (these files are
the owner's consent) and the Product Lead. Follows Decision 003. Synthetic data only.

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
  only `y` or `yes` writes.
- **The whole file must still load.** The new file is checked with the same loader `run`
  uses, before writing. A command never writes a file `run` would reject.
- **Written atomically, and the old file kept** (the Product Lead, 2026-12-10):
  - The file is rewritten pretty-printed. Every existing entry, and every field in it
    (including fields this version does not know), is kept as it was read: the entries
    are carried as JSON values, not re-built.
  - A file that does not parse as JSON is refused, with nothing written: it is never
    "fixed".
  - The new file is written to a new file of the owner's only (0600), then renamed over
    the old one.
  - The previous file is kept as `<name>.bak` (0600, replaced each time), and the command
    says so in one line.
  - Layout can be lost; data cannot.
- **Duplicates:** a rule for the same (peer, request type, project) already exists: say
  so, show it, and ask whether to replace it, defaulting to no. A template with the same
  ID: the same.
- **`run` reads the files only at start**, so the command ends with `run reads this when it
  starts: restart run (quit, then agent-inbox --dir . run) to use it.`
- **Values typed are the owner's own text.** They are shown inert, never interpreted, and
  never echoed into a shell command.

### 2b. `rule add` (answering side)

1. **Which peer:** chosen from this inbox's pairings by number, shown with the peer's user
   ID and pairing ID (from `state.json`, as `status` reads it). No pairing ID is typed. A
   revoked pairing is not offered.
2. **Which request type:** chosen from the registry, each with its meaning (protocol 6).
3. **Which project:** typed, 1 to 128 bytes, with the projects already named in `facts.json`
   offered as choices.
4. **The decision:**
   - `needs-approval` (offered first): `each answer waits for you to approve it in run`;
   - `auto`: `answers go out without you, from your facts`;
   - `refuse`: `every question is refused` (the same as no rule; useful to state it).
5. **For `auto` only:** `Only from facts you marked reviewed? [Y/n]`, defaulting to yes
   (`requireReviewed`).
6. **The summary** names what it allows and, for `auto`, warns in one line that answers
   leave without the owner. With F5 in mind it also lists the facts that this rule makes
   reachable: the facts of that project whose `answers` include the type.

### 2c. `fact add` (answering side)

1. **The project:** typed, with existing ones offered.
2. **The statement:** one line, at most 4000 characters, shown back inert.
3. **The request types it may answer:** chosen from the registry, one or several. When
   several are chosen, the F5 warning in one line: `a peer can reach this fact through
   whichever of these types has your most permissive rule`. The current rules for that
   project and those types are shown.
4. **The source label:** at most 128 characters, with the warning that it **is sent** with
   every answer: `a label, never content; choose one you are happy to disclose`.
5. **When the source recorded it:** defaults to now, or `YYYY-MM-DD`.
6. **`reviewed`** is set to true: the owner has just typed the fact. **Question for
   review-security:** is that right, or should `reviewed` be its own explicit question?
7. **Synonyms** are optional, comma-separated.
8. The summary, then `Write this fact? [y/N]`.

### 2d. `template add` (asking side)

1. **The ID** (`A-Z a-z 0-9 - _`, 1 to 64), the request type (chosen) and the project.
2. **The question's text**, with placeholders `{name}`. It is checked as T2 and T4 check
   it, with the reason shown.
3. **For each placeholder, its kind:** a choice (its values), a date, an integer (its
   minimum and maximum), or a reference (its maximum length). There is no free text (T1).
4. **How long a question stays valid:** 1 to 10080 minutes, 60 by default.
5. **The summary** shows the question as the peer will read it, with an example value for
   each input, and repeats T3 in one line: `this text is sent to the peer in your words;
   inputs limit the format, not the meaning`. Then `Write this template? [y/N]`.

### 2e. The listings and `remove`

`rules`, `facts` and `templates` print one numbered line per entry, in words, read with the
same loader (entries `run` would reject are listed as rejected, with the reason).
`remove <n>` shows the entry and asks `[y/N]`.

## 3. Trust: what changes and what does not

- **Nothing new leaves the machine.** These commands read and write local files only;
  nothing is sent.
- **Consent stays the owner's, and explicit:**
  - every write follows a summary in words and a `y`;
  - the commands run at the owner's terminal only, so neither an agent through the bridge
    nor anything on standard input can add a rule, a fact or a template;
  - an agent running as the owner can still write the JSON files directly (configuration C,
    no isolation): that is unchanged and stated in the docs.
- **The safer choice is the default:**
  - `needs-approval` is offered first, and `auto` comes with its warning;
  - `requireReviewed` defaults to on under `auto`;
  - F5 is shown when it applies.
- **Questions for review-security:**
  1. Is the default-yes `requireReviewed` under `auto` right, or should `auto` be offered
     only after an explicit "answers leave without you" confirmation?
  2. `reviewed: true` for a fact the owner typed (2c, 6)?
  3. Should the listings show the facts' statements, or only their project, types and
     label? They are the owner's own data, shown on the owner's terminal.

## 4. Tests

- Each command driven at a pseudo-terminal:
  - a full happy path writes exactly the entry expected, and `run` loads it;
  - each refused answer is asked again with its reason;
  - `n`, an empty line or end of input writes nothing;
  - a duplicate asks before replacing;
  - a file `run` would reject after the change is refused, with nothing written.
- Standard input, `--json` and `--non-interactive` are refused.
- An atomic write that is interrupted leaves the old file whole.
- The F5 warning, the `auto` warning and the T3 line appear when they apply.

## 5. Order of work

1. This note, reviewed and agreed.
2. PR 1: `rule add`, `fact add`, the listings and `remove` (the answering side), with tests
   and `docs/cli.md`.
3. PR 2: `template add` and its listing.
4. The guide and the quickstarts (build-web), and an evaluation like 006 and 007.
