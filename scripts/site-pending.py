#!/usr/bin/env python3
"""How many commits on main wait for a site deploy, and what deploying them would cost.
Read-only: it reads local git, asks the Git remote for main's current commit, and GETs public
pages of the site. It uses no credential and no GitHub API request, changes nothing, and
authorises nothing: the deploy helper (docs/website-deploy-helper.md) decides what is published.

Two limits make a deploy fail: the helper publishes at most 25 commits in one run, and GitHub
answers 60 API requests an hour without a login. One run costs 3 requests, plus one for each
commit from main's head back to the live commit, plus one for each commit it publishes.

The live commit is not public; the live bytes only fit some commits' manifests. So:
- with --receipts, it is the commit of the last deploy recorded there as confirmed, and the
  live files must be exactly that commit's. If they are not, if the last attempt has no
  recorded result, or if the recorded deploys could not have followed each other (backwards,
  or more than 25 commits at once), the answer is "unknown"; the public files alone never move
  it forward;
- without, there is only an estimate: every commit whose manifest the live files match could
  be the live one, and the oldest gives the most commits that can be waiting. An estimate is
  never enough to call a deploy ready.
A receipts file has one line per event: "<UTC time> attempt|confirmed|nothing <full commit>".
"attempt" is written before the helper runs; then "confirmed" once it exited 0 and the
post-deploy check passed, or "nothing" once it exited 1 or 2 (nothing was published). The
first two lines are the anchor: a deploy known from the helper's own success and a live check.

Usage: site-pending.py [--receipts FILE] [--target COMMIT] [--origin ORIGIN]
Exit 0 fewer than 15 commits wait; 1 from 15 to 25; 2 more than 25, or no run is possible;
3 unknown, or only an estimate (no --receipts): do not call a deploy ready.
"""
import argparse
import hashlib
import importlib.util
import json
import re
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

DUE, HOLD, MAX_RANGE = 15, 20, 25   # MAX_RANGE is the helper's own limit
QUOTA, OVERHEAD = 60, 3             # requests an hour; the repository, main's ref and one tree
MANIFEST = "site/dist-manifest.json"
EVENT = re.compile(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ (attempt|confirmed|nothing) ([0-9a-f]{40})")

_spec = importlib.util.spec_from_file_location("site_postdeploy_check",
                                               Path(__file__).resolve().parent / "site-postdeploy-check.py")
check = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(check)


class Unknown(Exception):
    """The number cannot be stated."""


def git(*args, stdin=None):
    done = subprocess.run(["git", *args], input=stdin, capture_output=True, text=True, timeout=60)
    if done.returncode != 0:
        raise Unknown(f"git {args[0]} failed")
    return done.stdout


def history():
    """main's first-parent commits, newest first: complete, and as the remote has them now."""
    if git("rev-parse", "--is-shallow-repository").strip() != "false":
        raise Unknown("this clone's history is incomplete (shallow)")
    chain = git("rev-list", "--first-parent", "origin/main").split()
    if git("ls-remote", "origin", "refs/heads/main").split()[:1] != chain[:1]:
        raise Unknown("origin/main is not main's current commit: run git fetch origin main")
    return chain


def manifests(chain):
    """The manifest's blob ID at each commit (None where there is none)."""
    out = git("cat-file", "--batch-check=%(objectname) %(objecttype)",
              stdin="".join(f"{c}:{MANIFEST}\n" for c in chain)).splitlines()
    if len(out) != len(chain):
        raise Unknown("the manifests could not be read")
    return [line.split()[0] if line.endswith(" blob") else None for line in out]


class Live:
    """The live files, each fetched at most once."""
    def __init__(self, origin):
        self.origin, self.seen = origin, {}

    def has(self, rel, digest):
        if rel not in self.seen:
            path, want = (check.MISSING, 404) if rel == "404.html" else (check.route(rel), 200)
            try:
                status, _, body = check.fetch(self.origin, path)
            except (OSError, check.http.client.HTTPException) as exc:
                raise Unknown(f"the live site could not be read ({type(exc).__name__})") from None
            self.seen[rel] = hashlib.sha256(body).hexdigest() if status == want else None
        return self.seen[rel] == digest

    def matches(self, blob):
        """Whether every file of this manifest is live exactly as listed."""
        try:
            reviewed = json.loads(git("cat-file", "blob", blob))
        except ValueError:
            reviewed = None
        if check.manifest_problem(reviewed):
            return False
        # The two that nearly every change alters come first, so most manifests cost no request.
        first = [rel for rel in ("index.html", "llms-full.txt") if rel in reviewed]
        if not all(self.has(rel, reviewed[rel]) for rel in first):
            return False
        with ThreadPoolExecutor(8) as pool:
            return all(pool.map(lambda item: self.has(*item), reviewed.items()))


def last_confirmed(text, chain):
    """The place in the chain of the last confirmed deploy in a receipts file. Each confirmed
    deploy must be one the helper could have made after the one before it."""
    open_attempt = confirmed = None
    for number, line in enumerate(text.splitlines(), 1):
        event = EVENT.fullmatch(line)
        if not event:
            raise Unknown(f"receipts line {number} is malformed")
        kind, commit = event.groups()
        if (kind == "attempt") != (open_attempt is None) or (kind != "attempt" and commit != open_attempt):
            raise Unknown(f"receipts line {number} does not follow from the line before it")
        open_attempt = commit if kind == "attempt" else None
        if kind == "confirmed":
            if commit not in chain:
                raise Unknown(f"receipts line {number}: {commit[:12]} is not on main's first-parent history")
            at = chain.index(commit)
            if confirmed is not None and not 0 <= confirmed - at <= MAX_RANGE:
                raise Unknown(f"receipts line {number}: the helper cannot have gone from {chain[confirmed][:12]} to "
                              f"{commit[:12]} in one run, so a deploy is missing or wrong")
            confirmed = at
    if open_attempt:
        raise Unknown(f"the attempt for {open_attempt[:12]} has no recorded result")
    if confirmed is None:
        raise Unknown("the receipts hold no confirmed deploy")
    return confirmed


def live_positions(chain, live, receipts):
    """The places in the chain where the live commit can be, newest first; a commit's place is
    the number of commits that wait after it. With receipts there is exactly one."""
    blobs = manifests(chain)
    if receipts is not None:
        at = last_confirmed(receipts, chain)
        if blobs[at] is None or not live.matches(blobs[at]):
            raise Unknown(f"the live files are not those of the last confirmed deploy, {chain[at][:12]}")
        return [at]
    verdict = {blob: live.matches(blob) for blob in dict.fromkeys(blobs) if blob}
    fits = [i for i, blob in enumerate(blobs) if verdict.get(blob)]
    if not fits:
        raise Unknown("the live files match no commit's manifest on main")
    return fits


def cost(walk, publish):
    """GitHub requests of one run: `walk` commits back to the live one, `publish` of them published."""
    return OVERHEAD + walk + publish


def runs(walk, publish):
    """The fewest runs, each within one full hour's quota and the helper's limit; None if impossible."""
    count = 0
    while publish > 0:
        most = min(MAX_RANGE, QUOTA - cost(walk, 0))
        if most <= 0:
            return None
        step = min(most, publish)
        walk, publish, count = walk - step, publish - step, count + 1
    return count


def main(argv):
    parser = argparse.ArgumentParser(description="Commits waiting for a site deploy, and what it costs.")
    parser.add_argument("--receipts", type=Path)
    parser.add_argument("--target", help="a commit on main other than its head")
    parser.add_argument("--origin", default=check.ORIGIN)
    args = parser.parse_args(argv)
    try:
        receipts = None
        if args.receipts:
            try:
                receipts = args.receipts.read_text(encoding="ascii")
            except (OSError, ValueError):
                raise Unknown("the receipts file could not be read") from None
        chain = history()
        places = live_positions(chain, Live(args.origin), receipts)
        waiting = places[-1]
        target = args.target or chain[0]
        if target not in chain:
            raise Unknown("the target is not a full commit ID on main's first-parent history")
        publish = waiting - chain.index(target)
        if publish < 0:
            raise Unknown("the target is older than the live commit")
    except (Unknown, subprocess.TimeoutExpired) as exc:
        print(f"site-pending: UNKNOWN: {exc}. Do not call a deploy ready.")
        return 3
    if receipts is None:
        print(f"site-pending: ESTIMATE from the public files alone, which fit {len(places)} commit(s): at most {waiting} "
              f"commit(s) wait (main {chain[0][:12]}, oldest fit {chain[waiting][:12]})")
        if waiting - publish >= places[0]:
            print(f"site-pending: whether {target[:12]} is already live is unknown")
        else:
            print(f"site-pending: if the oldest fit is the live one, publishing {target[:12]} is {publish} commit(s)")
        print("site-pending: for the cost, and before calling a deploy ready, use --receipts")
        return 3
    print(f"site-pending: live {chain[waiting][:12]} (last confirmed deploy), main {chain[0][:12]}: {waiting} commit(s) wait")
    needed = runs(waiting, publish)
    if not publish:
        print(f"site-pending: {target[:12]} is already live; nothing to publish")
    elif needed is None:
        print(f"site-pending: IMPOSSIBLE: the walk back alone uses the hour's {QUOTA} requests; tell the lead")
    elif needed == 1:
        print(f"site-pending: publishing {target[:12]}: {publish} commit(s), 1 run, {cost(waiting, publish)} of "
              f"{QUOTA} GitHub requests (read the quota left before starting)")
    else:
        print(f"site-pending: publishing {target[:12]}: {publish} commit(s), at least {needed} runs about an hour "
              f"apart; the first may publish at most {min(MAX_RANGE, QUOTA - cost(waiting, 0))}")
    if waiting > MAX_RANGE or needed is None:
        return 2
    if waiting >= HOLD:
        print(f"site-pending: from {HOLD}, hold merges the release does not need; {MAX_RANGE} is the most one run takes")
    elif waiting >= DUE:
        print(f"site-pending: from {DUE}, deploy now, to the newest commit whose pages show only released words")
    return 1 if waiting >= DUE else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
