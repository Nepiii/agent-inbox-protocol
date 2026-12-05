#!/usr/bin/env python3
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
  list of subcommands); `gh api` only on this repository's REST routes (no full URLs, no
  graphql, no other host); `--hostname` refused; `-R/--repo`, if given, must be this
  repository, and is added if missing. The real gh gets a fresh environment: every inherited
  GitHub token, host, repository, config directory and proxy setting removed, an empty
  config directory of its own (no aliases, extensions or stored credentials), and the
  broker's token in GH_TOKEN, never in an argument.
"""
import os
import re
import subprocess
import sys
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
DROPPED_ENV = re.compile(r"(GH|GITHUB)_[A-Z_]*|(?i:(http|https|all|no)_proxy)")
ROUTE = re.compile(r"/?repos/" + re.escape(REPO) + r"(/[A-Za-z0-9._~%/-]*)?(\?[A-Za-z0-9._~%&=+,-]*)?")


class Refused(Exception):
    pass


def app_of(environ):
    app = environ.get("AIP_GH_APP", "agents")
    if app not in APPS:
        raise Refused(f"AIP_GH_APP={app!r} is not one of {', '.join(APPS)}")
    return app


def broker_mint(app):
    run = subprocess.run([*BROKER, app], capture_output=True, text=True, timeout=60, env={"PATH": "/usr/bin:/bin"})
    token = run.stdout.strip()
    if run.returncode != 0 or not re.fullmatch(r"ghs_[A-Za-z0-9]{20,255}", token):
        raise Refused("the broker gave no token")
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


def gh_plan(argv, environ, mint, config_dir):
    """The real gh's arguments and environment, or a refusal."""
    if any(a == "--hostname" or a.startswith("--hostname=") for a in argv):
        raise Refused("--hostname is refused: this wrapper talks to github.com only")
    words = [a for a in argv if not a.startswith("-")]
    if not words or words[0] not in GH_COMMANDS:
        raise Refused(f"gh {words[0] if words else ''}: not a command this wrapper allows "
                      f"({', '.join(sorted(GH_COMMANDS))})")
    command = words[0]
    if command == "api":
        route = words[1] if len(words) > 1 else ""
        if "://" in route or route.startswith("graphql") or not ROUTE.fullmatch(route):
            raise Refused(f"gh api {route!r}: only this repository's REST routes (repos/{REPO}/...)")
        return [GH, *argv], gh_env(environ, mint, config_dir)
    sub = words[1] if len(words) > 1 else ""
    if sub not in GH_COMMANDS[command]:
        raise Refused(f"gh {command} {sub}: not a subcommand this wrapper allows")
    out = list(argv)
    repos = [out[i + 1] for i, a in enumerate(out[:-1]) if a in ("-R", "--repo")]
    repos += [a.split("=", 1)[1] for a in out if a.startswith("--repo=")]
    if any(r != REPO for r in repos):
        raise Refused(f"only {REPO}")
    if not repos:
        out += ["-R", REPO]
    return [GH, *out], gh_env(environ, mint, config_dir)


def gh_env(environ, mint, config_dir):
    env = {k: v for k, v in environ.items() if not DROPPED_ENV.fullmatch(k)}
    env.update({"GH_CONFIG_DIR": str(config_dir), "GH_HOST": HOST, "GH_PROMPT_DISABLED": "1",
                "GH_NO_UPDATE_NOTIFIER": "1", "GH_TOKEN": mint(app_of(environ))})
    return env


def main(argv):
    try:
        if argv[1:2] == ["credential"] and len(argv) == 3:
            sys.stdout.write(credential_answer(argv[2], sys.stdin.read(), os.environ, broker_mint))
            return 0
        if argv[1:2] == ["gh"]:
            config_dir = Path.home() / ".config" / "aip-gh-adapter"
            config_dir.mkdir(mode=0o700, parents=True, exist_ok=True)
            args, env = gh_plan(argv[2:], os.environ, broker_mint, config_dir)
            os.execve(GH, args, env)
    except Refused as exc:
        print(f"aip-gh-adapter: refused: {exc}", file=sys.stderr)
        return 1
    print("usage: aip-gh-adapter credential get|store|erase | aip-gh-adapter gh <args>", file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv))
