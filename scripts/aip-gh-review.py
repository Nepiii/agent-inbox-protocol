#!/usr/bin/python3 -IS
"""The review seat's narrow GitHub launcher, installed as /usr/local/bin/aip-gh-review (root, 0755).

For a reviewer that runs in a sandbox where sudo cannot work (no_new_privs): the sandbox lets this
one root-owned path run outside it, and this program does exactly three things with the review
App, nothing else:

    aip-gh-review pr <number>                    a pull request's live head, author and state
    aip-gh-review checks <sha>                   the statuses and check runs of a commit
    aip-gh-review post <pr> <sha> <state> <review-row> [--base release/0.2]
                                                 the "independent-review" status on <sha>, only
                                                 while <sha> is the live head of open, non-draft
                                                 pull request <pr> into main, or, with --base,
                                                 into the 0.2 maintenance branch and not into
                                                 main (state: success, failure or pending; the
                                                 description names the review row, a queue ID)

It gets the review App's token by calling the broker (scripts/github-app-token.py) through its
sudo rule, keeps it in memory, and never prints, logs or hands it on. Everything else is fixed:
the App (review), the repository (by its numeric ID, from the broker's root-owned configuration),
the status context, the API host, a cleared environment, no proxy, no redirects, bounded answers.
Every argument is checked before a token is asked for. Output is one JSON object of the fields
named below; a refusal is one line on stderr and exit 1; bad usage exits 2.

The launch chain must be trusted: this program, its interpreter, sudo, the broker and the
configuration are root-owned with no group or other write, along the path as given and along the
path its links resolve to, every directory above included (checked at every start). The launch
policy that lets it run outside a sandbox must start this literal root path itself, with an
environment it controls being clean at that first exec: no `env` or shell wrapper, which would
start with the caller's environment. Loader and interpreter variables act before any code here
runs, so finding one is refused, as a tripwire, not a protection.

The check runs of a commit are read without a token (the repository is public): the review
App's permissions do not include checks, and are not widened for this.

It constrains the operation, not who runs it: every seat of the shared account could run it.
"""
import json
import os
import re
import ssl
import stat
import subprocess
import sys
import urllib.error
import urllib.request
from pathlib import Path

CONFIG = Path("/etc/aip-github/config.json")
LAUNCHER = "/usr/local/bin/aip-gh-review"  # the installed path: the only one it runs as
BROKER = ["/usr/bin/sudo", "-n", "-u", "aip-github", "/usr/local/bin/aip-gh-token", "review"]
API = "https://api.github.com"
CONTEXT = "independent-review"
REVIEW_BOT_ID = 365565307  # agent-inbox-review[bot]: a posted status must be created by it
BASE_BRANCH = "main"  # without --base
MAINTENANCE_BRANCHES = ("release/0.2",)  # only when named with --base; compared exactly
ROW_RE = re.compile(r"qitem-[A-Za-z0-9][A-Za-z0-9-]{0,79}")
PYTHON = "/usr/bin/python3"
SUDO = "/usr/bin/sudo"
BROKER_PROGRAM = "/usr/local/bin/aip-gh-token"
# Variables that act before this program's own code runs; their presence means the caller did not
# start it with an empty environment.
UNSAFE_ENV = re.compile(r"(LD_|PYTHON|DYLD_|GCONV_|MALLOC_)")
TOKEN_RE = re.compile(r"ghs_[A-Za-z0-9._-]{36,2048}")  # the broker's own pattern
PR_RE = re.compile(r"[1-9][0-9]{0,9}")
SHA_RE = re.compile(r"[0-9a-f]{40}")
STATES = ("success", "failure", "pending")
MAX_ANSWER = 1 << 20
USAGE = ("usage: aip-gh-review pr <number> | aip-gh-review checks <sha> | "
         "aip-gh-review post <number> <sha> success|failure|pending <review-row> [--base release/0.2]")


class Refused(Exception):
    pass


class Usage(Exception):
    pass


def read_config(path=CONFIG):
    """The broker's configuration: a root-owned regular file only root can write, opened without
    following links. Returns (api, repo_id)."""
    try:
        fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW)
    except OSError:
        raise Refused("the broker's configuration is unavailable") from None
    try:
        st = os.fstat(fd)
        if not stat.S_ISREG(st.st_mode) or st.st_uid != 0 or st.st_mode & 0o022:
            raise Refused("the broker's configuration must be a root-owned file only root can write")
        data = os.read(fd, 65536)
    finally:
        os.close(fd)
    try:
        config = json.loads(data)
    except ValueError:
        raise Refused("the broker's configuration is not JSON") from None
    repo = config.get("repo_id") if isinstance(config, dict) else None
    if config.get("api") != API or type(repo) is not int or repo <= 0:
        raise Refused("the broker's configuration does not name the API and a repository ID")
    return API, repo


def path_parts(text, absolute):
    """A path's components, taken literally: no normalisation, and none of '', '.' or '..'
    (collapsing '..' across a link could skip a component the kernel would use)."""
    if not isinstance(text, str) or absolute != text.startswith("/"):
        raise Refused(f"the launch chain has an unexpected path: {text!r}")
    parts = text.split("/")[1:] if absolute else text.split("/")
    if not parts or any(p in ("", ".", "..") for p in parts):
        raise Refused(f"the launch chain has a path with an empty, '.' or '..' component: {text!r}")
    return parts


def root_only(path, lstat=os.lstat, readlink=os.readlink, owner=0):
    """Walks an absolute path one component at a time from /, the way the kernel resolves it:
    every directory must be owned by `owner` (root) with no group or other write; every link must
    be owned by root, and its target, taken literally, is walked the same way (from / if absolute,
    from the link's directory if relative) before going on. So every hop and every directory above
    every hop is checked. Paths and targets with '', '.' or '..' components are refused, never
    normalised. Returns the resolved path. `lstat`, `readlink` and `owner` exist for the tests."""
    def checked(q, link_ok):
        try:
            st = lstat(q)
        except OSError:
            raise Refused(f"the launch chain is incomplete: {q} is missing") from None
        is_link = stat.S_ISLNK(st.st_mode)
        if st.st_uid != owner or (not is_link and st.st_mode & 0o022) or (is_link and not link_ok):
            raise Refused(f"the launch chain is not root-controlled: {q}")
        return is_link

    def walk(start, parts, depth):
        if depth > 16:
            raise Refused(f"the launch chain has too many links: {path}")
        current = start
        for part in parts:
            nxt = f"{current.rstrip('/')}/{part}"
            if checked(nxt, True):
                target = readlink(nxt)
                if target.startswith("/"):
                    checked("/", False)
                    current = walk("/", path_parts(target, True), depth + 1)
                else:
                    current = walk(current, path_parts(target, False), depth + 1)
            else:
                current = nxt
        return current

    checked("/", False)
    return Path(walk("/", path_parts(str(path), True), 0))


def trusted_launch(program, environ, lstat=os.lstat, readlink=os.readlink, owner=0):
    """This program is the installed launcher itself: started by its literal path, a regular
    root-owned file (not a link) only root can write. It, its interpreter, sudo, the broker and the
    configuration are root-controlled, every link hop included, and the environment holds nothing
    that acts before Python code runs. All but `program` and `environ` exist for the tests only."""
    if program != LAUNCHER:  # literally: no normalisation of what the caller gave
        raise Refused(f"must be started as {LAUNCHER}, not {program}")
    try:
        st = lstat(LAUNCHER)
    except OSError:
        raise Refused(f"{LAUNCHER} is missing") from None
    if not stat.S_ISREG(st.st_mode) or st.st_uid != owner or st.st_mode & 0o022:
        raise Refused(f"{LAUNCHER} must be a regular root-owned file only root can write, not a link")
    for path in (LAUNCHER, PYTHON, SUDO, BROKER_PROGRAM, str(CONFIG)):
        root_only(path, lstat, readlink, owner)
    clean_environment(environ)


def clean_environment(environ):
    """Nothing in the environment that acts before Python code runs."""
    unsafe = sorted(k for k in environ if UNSAFE_ENV.match(k))
    if unsafe:
        raise Refused("started with loader or interpreter variables in its environment (" + ", ".join(unsafe)
                      + "): the caller must start it with an empty environment")


def mint(broker=BROKER):
    """The review App's token from the broker, in memory only."""
    try:
        run = subprocess.run(broker, capture_output=True, text=True, timeout=60, env={"PATH": "/usr/bin:/bin"},
                             stdin=subprocess.DEVNULL)
    except (OSError, subprocess.TimeoutExpired):
        raise Refused("the broker could not be run") from None
    token = run.stdout.strip()
    if run.returncode != 0 or len(run.stdout) > 8192 or not TOKEN_RE.fullmatch(token):
        raise Refused("the broker gave no review token")
    return token


class _NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        raise Refused(f"GitHub answered with a redirect (HTTP {code}); not followed")


def opener():
    """Verified TLS, no proxy, no redirects."""
    return urllib.request.build_opener(urllib.request.ProxyHandler({}), _NoRedirect(),
                                       urllib.request.HTTPSHandler(context=ssl.create_default_context())).open


def call(open_url, method, url, token, body=None, want=(200,)):
    """One request; with token None, none is sent (a public read)."""
    data = json.dumps(body).encode() if body is not None else None
    request = urllib.request.Request(url, data=data, method=method, headers={
        **({"Authorization": f"Bearer {token}"} if token is not None else {}), "Accept": "application/vnd.github+json",
        "X-GitHub-Api-Version": "2022-11-28", "User-Agent": "aip-gh-review",
        **({"Content-Type": "application/json"} if data is not None else {})})
    try:
        with open_url(request, timeout=30) as resp:
            status, answer = resp.status, resp.read(MAX_ANSWER + 1)
    except urllib.error.HTTPError as exc:
        raise Refused(f"GitHub answered HTTP {exc.code}") from None
    except (urllib.error.URLError, OSError):
        raise Refused("GitHub could not be reached") from None
    if status not in want:
        raise Refused(f"GitHub answered HTTP {status}")
    if len(answer) > MAX_ANSWER:
        raise Refused("GitHub's answer is larger than expected")
    try:
        return json.loads(answer)
    except ValueError:
        raise Refused("GitHub's answer is not JSON") from None


def field(value, kind, what):
    if not isinstance(value, kind) or isinstance(value, bool) is not (kind is bool):
        raise Refused(f"GitHub's answer has no valid {what}")
    return value


def read_pr(base, number, token, open_url):
    pr = call(open_url, "GET", f"{base}/pulls/{number}", token)
    if not isinstance(pr, dict) or not isinstance(pr.get("head"), dict) or not isinstance(pr.get("user"), dict) \
            or not isinstance(pr.get("base"), dict):
        raise Refused("GitHub's answer is not a pull request")
    head = field(pr["head"].get("sha"), str, "head SHA")
    if not SHA_RE.fullmatch(head):
        raise Refused("GitHub's answer has no valid head SHA")
    base_repo = pr["base"].get("repo")
    return {"number": field(pr.get("number"), int, "number"), "state": field(pr.get("state"), str, "state"),
            "draft": field(pr.get("draft"), bool, "draft flag"), "head_sha": head,
            "base_ref": field(pr["base"].get("ref"), str, "base branch"),
            "base_repo_id": field(base_repo.get("id") if isinstance(base_repo, dict) else None, int, "base repository"),
            "author_login": field(pr["user"].get("login"), str, "author"),
            "author_id": field(pr["user"].get("id"), int, "author ID")}


def op_pr(base, number, token, open_url):
    return read_pr(base, number, token, open_url)


def op_checks(base, sha, token, open_url):
    # Not the combined /status: its statuses do not say who posted them.
    posted = call(open_url, "GET", f"{base}/commits/{sha}/statuses?per_page=100", token)
    # No token: the review App has no checks permission, and the repository's check runs are public.
    runs = call(open_url, "GET", f"{base}/commits/{sha}/check-runs?per_page=100", None)
    if not isinstance(posted, list):
        raise Refused("GitHub's answer has no statuses")
    if len(posted) >= 100:
        raise Refused("GitHub's answer may not have all the statuses on one page")
    if not isinstance(runs, dict) or not isinstance(runs.get("check_runs"), list) \
            or runs.get("total_count") != len(runs["check_runs"]):
        raise Refused("GitHub's answer has not all the check runs on one page")
    # Newest first, every status ever posted: the first of a context is the one that counts.
    # GitHub does not tell contexts apart by upper and lower case.
    statuses, contexts = [], set()
    for s in posted:
        creator = s.get("creator") if isinstance(s, dict) else None
        if not isinstance(creator, dict):
            raise Refused("a status in GitHub's answer has no creator")
        context = field(s.get("context"), str, "status context")
        if context.lower() in contexts:
            continue
        contexts.add(context.lower())
        statuses.append({"context": context,
                         "state": field(s.get("state"), str, "status state"),
                         "creator_login": field(creator.get("login"), str, "status creator"),
                         "creator_id": field(creator.get("id"), int, "status creator ID")})
    check_runs = []
    for r in runs["check_runs"]:
        app = r.get("app") if isinstance(r, dict) else None
        conclusion = r.get("conclusion") if isinstance(r, dict) else None
        check_runs.append({"name": field(r.get("name") if isinstance(r, dict) else None, str, "check name"),
                           "status": field(r.get("status"), str, "check status"),
                           "conclusion": conclusion if conclusion is None else field(conclusion, str, "check conclusion"),
                           "app_slug": field(app.get("slug") if isinstance(app, dict) else None, str, "check app")})
    return {"sha": sha, "statuses": statuses, "check_runs": check_runs}


def op_post(base, repo, number, sha, state, row, branch, token, open_url):
    """The status, only on the live head of an open, non-draft pull request into `branch` of this
    repository, re-read just before writing. The read and the write are not atomic: a push in
    between leaves the status on the old commit, never on the new one. A status belongs to the
    commit, not to the base: a pull request that is given another base afterwards keeps it, so
    whoever merges reads the base again."""
    pr = read_pr(base, number, token, open_url)
    problems = []
    if pr["state"] != "open":
        problems.append(f"it is {pr['state']}")
    if pr["draft"]:
        problems.append("it is a draft")
    if pr["base_ref"] != branch or pr["base_repo_id"] != repo:
        problems.append(f"it targets {pr['base_ref']!r} of repository {pr['base_repo_id']}, not {branch!r} of {repo}")
    if pr["head_sha"] != sha:
        problems.append(f"its head is {pr['head_sha']}, not {sha}")
    if problems:
        raise Refused(f"pull request #{number}: " + "; ".join(problems) + "; nothing was posted")
    description = f"Independent review, row {row}"
    answer = call(open_url, "POST", f"{base}/statuses/{sha}", token,
                  {"state": state, "context": CONTEXT, "description": description}, want=(201,))
    creator = answer.get("creator") if isinstance(answer, dict) else None
    if not isinstance(creator, dict) or answer.get("context") != CONTEXT or answer.get("state") != state:
        raise Refused("GitHub's answer is not the status that was posted")
    if creator.get("id") != REVIEW_BOT_ID:
        raise Refused(f"the status was posted, but by {creator.get('login')!r} (ID {creator.get('id')}), "
                      f"not the review App's bot (ID {REVIEW_BOT_ID})")
    return {"pr": int(number), "sha": sha, "base_ref": branch, "state": state, "context": CONTEXT, "description": description,
            "creator_login": field(creator.get("login"), str, "status creator"), "creator_id": REVIEW_BOT_ID}


def parse(argv):
    """The operation and its checked arguments, or Usage."""
    args = argv[1:]
    if len(args) == 2 and args[0] == "pr" and PR_RE.fullmatch(args[1]):
        return "pr", args[1:]
    if len(args) == 2 and args[0] == "checks" and SHA_RE.fullmatch(args[1]):
        return "checks", args[1:]
    if len(args) in (5, 7) and args[0] == "post" and PR_RE.fullmatch(args[1]) and SHA_RE.fullmatch(args[2]) \
            and args[3] in STATES and ROW_RE.fullmatch(args[4]):
        if len(args) == 5:
            return "post", [*args[1:], BASE_BRANCH]
        if args[5] == "--base" and args[6] in MAINTENANCE_BRANCHES:
            return "post", [*args[1:5], args[6]]
    raise Usage()


def run(argv, *, config=None, broker=BROKER, open_url=None, trust=True):
    """The command line's work. `config` (api, repo_id), `broker`, `open_url` and `trust` exist
    for the tests only: nothing on the command line or in the environment reaches them."""
    try:
        op, args = parse(argv)
    except Usage:
        print(USAGE, file=sys.stderr)
        return 2
    try:
        if trust:
            trusted_launch(argv[0], os.environ)
        api, repo = config if config is not None else read_config()
        base = f"{api}/repositories/{repo}"
        token = mint(broker)
        open_url = open_url or opener()
        if op == "pr":
            out = op_pr(base, args[0], token, open_url)
        elif op == "checks":
            out = op_checks(base, args[0], token, open_url)
        else:
            out = op_post(base, repo, *args, token, open_url)
    except Refused as exc:
        print(f"aip-gh-review: refused: {exc}", file=sys.stderr)
        return 1
    print(json.dumps(out, sort_keys=True))
    return 0


def launch(program, argv, environ, **seams):
    """The production entry point: the launch chain and environment checked for the path the
    program was started by (not a resolved one), then the environment cleared, then the work.
    `seams` (lstat, readlink, owner) exist for the tests only."""
    try:
        trusted_launch(program, environ, **seams)
    except Refused as exc:
        print(f"aip-gh-review: refused: {exc}", file=sys.stderr)
        return 1
    environ.clear()
    environ.update({"PATH": "/usr/bin:/bin", "LANG": "C.UTF-8"})
    return run([LAUNCHER, *argv[1:]], trust=False)


def main():
    # __file__ is the path the program was started by, as given: never resolved before the check.
    return launch(__file__, sys.argv, os.environ)


if __name__ == "__main__":
    sys.exit(main())
