#!/usr/bin/python3 -IS
"""How seats use the GitHub App broker (scripts/github-app-token.py): a git credential helper and a
gh wrapper. Installed as /usr/local/bin/aip-gh-adapter by scripts/github-app-broker-install.sh.

    git config (per seat, see the install script):
        [credential "https://github.com"]
            helper =
            helper = !/usr/local/bin/aip-gh-adapter credential
            useHttpPath = true
        [http "https://github.com"]
            followRedirects = false
    gh: a `gh` earlier in the seat's PATH that runs `aip-gh-adapter gh "$@"`.

The App is the seat's: AIP_GH_APP=agents (the default) or review, set for the seat by its launcher.

These adapters protect against accidental misuse only, not against a seat that means harm: any
seat that can run the broker can call GitHub directly with its token, and all seats run as one OS
user today.

- credential: answers only `get` for protocol https, host github.com, path
  Nepiii/agent-inbox-protocol(.git); anything else gets no credential. Never stores or erases
  anything, never logs the token. The empty `helper =` before it drops any inherited helper, so
  an old stored credential cannot win; followRedirects=false stops a redirect taking the request
  (and a credential prompt) elsewhere.
- gh: only a finite set of commands (pr, issue, run, workflow, release, api, each with a fixed
  list of subcommands). Refused: any repository or host option (`-R`, `--repo`, `--hostname`,
  in any spelling; the wrapper adds `-R Nepiii/agent-inbox-protocol` itself) and any argument
  holding a URL (`://`), so a pull request or run cannot be named by another repository's URL.
  `gh api` takes only this repository's REST routes, checked after normalisation: plain
  segments of letters, digits, `.`, `_` and `-`, none of them `.` or `..`, no empty segment, no
  percent-encoding, under exactly repos/Nepiii/agent-inbox-protocol. The real gh runs with
  a small explicit environment, nothing else inherited: PATH, LANG, a HOME and XDG directories
  and GH_CONFIG_DIR in a new empty temporary directory removed afterwards (no aliases,
  extensions, stored credentials or caller TLS settings), GH_HOST=github.com, no prompts, no
  pager, and the broker's token in GH_TOKEN, never in an argument.
"""
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

REPO = "Nepiii/agent-inbox-protocol"
HOST = "github.com"
GH = "/usr/bin/gh"
BROKER = ["/usr/bin/sudo", "-n", "-u", "aip-github", "/usr/local/bin/aip-gh-token"]
APPS = ("agents", "review")
GH_COMMANDS = {
    "pr": {"create", "view", "list", "edit", "merge", "checks", "comment", "diff", "ready", "close", "reopen", "status"},
    "issue": {"create", "view", "list", "edit", "comment", "close", "reopen", "status"},
    "run": {"list", "view", "watch", "download"},
    "workflow": {"list", "view"},
    "release": {"list", "view", "download"},
    "api": None,
}
SEGMENT = re.compile(r"[A-Za-z0-9._-]+")
QUERY = re.compile(r"[A-Za-z0-9_.-]+=[A-Za-z0-9_.,:-]*(&[A-Za-z0-9_.-]+=[A-Za-z0-9_.,:-]*)*")


class Refused(Exception):
    pass


def app_of(environ):
    app = environ.get("AIP_GH_APP", "agents")
    if app not in APPS:
        raise Refused(f"AIP_GH_APP={app!r} is not one of {', '.join(APPS)}")
    return app


# The broker's own check of an installation token (scripts/github-app-token.py, GITHUB_TOKEN_RE).
TOKEN_RE = re.compile(r"ghs_[A-Za-z0-9._-]{36,2048}")

# Why the broker gave no token: its own sentences (scripts/github-app-token.py), whole, and nothing
# else that it or sudo may print. The self-test holds this list against the broker's source.
REASON_RE = re.compile("aip-gh-token: refused: (" + "|".join([
    r"the broker's configuration (?:is not of the expected shape|is unavailable|is not JSON"
    r"|must be a root-owned file only root can write)",
    r"the App's Infisical credential (?:is unavailable|is malformed"
    r"|must be a private regular file the broker owns \(0600\))",
    r"Infisical could not provide the (?:agents|review) App's key",
    r"Infisical's value for the (?:agents|review) App's key is larger than any RSA key",
    r"the App's key (?:is larger than any RSA key it could be|is not a PEM private key"
    r"|could not be handed to openssl in full)",
    r"openssl (?:could not sign the App's JWT|did not sign the App's JWT in time)",
    r"GitHub answered with a redirect \(HTTP [0-9]{3}\); not followed",
    r"GitHub refused the token request \(HTTP [0-9]{3}\)",
    r"GitHub could not be reached for the token",
    r"GitHub answered HTTP [0-9]{3}, not 201 with a bounded answer",
    r"GitHub's answer (?:is not JSON|holds no installation token)",
    r"the token's permissions are not exactly the App's",
    r"the token is not limited to exactly this repository",
]) + ")")


def no_token(stderr):
    """What is said when there is no token: with the broker's reason if it gave exactly one line."""
    reason = REASON_RE.fullmatch(stderr.removesuffix("\n"))
    why = f": {reason[1]}" if reason else ""
    return Refused(f"the broker gave no token{why}. The helper supplied no token.")


def broker_mint(app):
    try:
        run = subprocess.run([*BROKER, app], capture_output=True, text=True, timeout=60, env={"PATH": "/usr/bin:/bin"})
    except (OSError, subprocess.SubprocessError, UnicodeError):
        raise no_token("") from None
    token = run.stdout.strip()
    if run.returncode != 0 or not TOKEN_RE.fullmatch(token):
        raise no_token(run.stderr)
    return token


def credential_answer(action, text, environ, mint):
    """git's credential protocol: the answer to print (empty: no credential)."""
    if action != "get":
        return ""  # store and erase: nothing is ever kept
    fields = {}
    for line in text.splitlines():
        if "=" in line:
            key, value = line.split("=", 1)
            fields[key] = value
    path = fields.get("path", "")
    if (fields.get("protocol") != "https" or fields.get("host") != HOST
            or path not in (REPO, REPO + ".git")):
        return ""
    token = mint(app_of(environ))
    return f"username=x-access-token\npassword={token}\n"


def route_ok(route):
    """This repository's REST route, normalised: plain segments only, under repos/<owner>/<repo>."""
    path, _, query = route.lstrip("/").partition("?")
    if query and not QUERY.fullmatch(query):
        return False
    segments = path.split("/")
    return (segments[:3] == ["repos", *REPO.split("/")]
            and all(SEGMENT.fullmatch(s) and s not in (".", "..") for s in segments))


def gh_plan(argv, environ, mint, home):
    """The real gh's arguments and environment, or a refusal. `home` is a new empty directory."""
    for a in argv:
        if a in ("-R", "--repo", "--hostname") or a.startswith(("-R", "--repo=", "--hostname=")):
            raise Refused(f"{a}: repository and host options are refused; this wrapper adds -R {REPO}")
        if "://" in a:
            raise Refused(f"{a!r}: an argument holding a URL is refused (name pull requests and runs by number)")
    words = [a for a in argv if not a.startswith("-")]
    if not words or words[0] not in GH_COMMANDS:
        raise Refused(f"gh {words[0] if words else ''}: not a command this wrapper allows "
                      f"({', '.join(sorted(GH_COMMANDS))})")
    command = words[0]
    if command == "api":
        route = words[1] if len(words) > 1 else ""
        if not route_ok(route):
            raise Refused(f"gh api {route!r}: only this repository's REST routes (repos/{REPO}/...)")
        return [GH, *argv], gh_env(environ, mint, home)
    sub = words[1] if len(words) > 1 else ""
    if sub not in GH_COMMANDS[command]:
        raise Refused(f"gh {command} {sub}: not a subcommand this wrapper allows")
    return [GH, *argv, "-R", REPO], gh_env(environ, mint, home)


def gh_env(environ, mint, home):
    """A small explicit environment: nothing of the caller's but the App choice and a terminal width."""
    home = Path(home)
    env = {"PATH": "/usr/bin:/bin", "LANG": "C.UTF-8", "HOME": str(home),
           "XDG_CONFIG_HOME": str(home / "config"), "XDG_CACHE_HOME": str(home / "cache"),
           "XDG_STATE_HOME": str(home / "state"), "XDG_DATA_HOME": str(home / "data"),
           "GH_CONFIG_DIR": str(home / "gh"), "GH_HOST": HOST, "GH_PROMPT_DISABLED": "1",
           "GH_NO_UPDATE_NOTIFIER": "1", "GH_PAGER": "cat", "PAGER": "cat", "NO_COLOR": "1",
           "GH_TOKEN": mint(app_of(environ))}
    if re.fullmatch(r"[0-9]{1,4}", environ.get("COLUMNS", "")):
        env["COLUMNS"] = environ["COLUMNS"]
    return env


def main(argv):
    try:
        if argv[1:2] == ["credential"] and len(argv) == 3:
            sys.stdout.write(credential_answer(argv[2], sys.stdin.read(), os.environ, broker_mint))
            return 0
        if argv[1:2] == ["gh"]:
            with tempfile.TemporaryDirectory(prefix="aip-gh-") as home:
                args, env = gh_plan(argv[2:], os.environ, broker_mint, home)
                return subprocess.run(args, env=env, cwd=os.getcwd()).returncode
    except Refused as exc:
        print(f"aip-gh-adapter: refused: {exc}", file=sys.stderr)
        return 1
    print("usage: aip-gh-adapter credential get|store|erase | aip-gh-adapter gh <args>", file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv))
