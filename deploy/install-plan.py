#!/usr/bin/python3 -I
"""The decisions deploy/install.sh makes about the owner configuration and the deployment state,
kept here so they can be tested without root. It validates records with the helper's own
checks (deploy/aip-site-deploy, loaded from the same clone). It only reads, or writes the file
named as its output; install.sh installs that file with the right owner and mode.

  plan CONFIG STATE ACCOUNT_EXISTS(0|1)
      Prints 'fresh' or 'update', or refuses. Fresh: no account, no configuration and no state.
      Update: a well-formed configuration and a well-formed state. Anything else refuses before
      install.sh changes anything. A missing state on an existing install is never treated as
      'never deployed'.
  config OUT EXISTING|- REPO REPO_ID TEAM_IDS COMMIT UPLOADER_SHA256 PROJECT_ID
      Writes the configuration. Fresh (EXISTING '-'): the baseline is COMMIT. Update: everything
      is kept except the uploader digest; the Infisical project must be unchanged.
  state OUT
      Writes the initial state of a fresh install.
  recover CONFIG STATE ACCOUNT_EXISTS(0|1) LIVE_COMMIT OUT
      For an existing install whose state was lost: writes a state confirming LIVE_COMMIT, the
      commit the owner verified as live in the Cloudflare dashboard (each version's message names
      its commit). Refuses unless the configuration is well formed, the account exists and the
      state is absent.
"""
import importlib.machinery
import importlib.util
import json
import os
import re
import sys
from pathlib import Path


def helper():
    path = Path(__file__).resolve().parent / "aip-site-deploy"
    loader = importlib.machinery.SourceFileLoader("aip_site_deploy", str(path))
    spec = importlib.util.spec_from_loader("aip_site_deploy", loader)
    module = importlib.util.module_from_spec(spec)
    loader.exec_module(module)
    return module


def stop(message):
    print(f"install-plan: STOPPED: {message}", file=sys.stderr)
    sys.exit(1)


def read_json(path):
    try:
        return json.loads(Path(path).read_text())
    except (OSError, ValueError):
        return None


def write(out, record):
    Path(out).write_text(json.dumps(record, indent=1) + "\n")


def plan(config, state, account):
    h = helper()
    exists = [Path(config).exists(), Path(state).exists(), account == "1"]
    if not any(exists):
        return print("fresh")
    if not all(exists):
        stop("this is a partial install (some of the account, configuration and state exist); nothing was changed. "
             "If only the state is missing, recover it (the guide, 'Lost state'); otherwise fix by hand first")
    if not h.valid_config(read_json(config)):
        stop(f"{config} is malformed; nothing was changed")
    if not h.valid_state(read_json(state)):
        stop(f"{state} is malformed; nothing was changed")
    print("update")


def config_out(out, existing, repo, repo_id, team, commit, uploader, project):
    h = helper()
    if existing == "-":
        record = {"repo": repo, "repo_id": int(repo_id), "team_user_ids": [int(t) for t in team.split(",")],
                  "baseline_commit": commit, "uploader_sha256": uploader,
                  "infisical": {"project_id": project, "environment": "dev", "path": "/site-deploy"}}
    else:
        record = read_json(existing)
        if not h.valid_config(record):
            stop(f"{existing} is malformed; nothing was changed")
        if record["infisical"]["project_id"] != project:
            stop("the Infisical project ID differs from the installed configuration; nothing was changed")
        record = {**record, "uploader_sha256": uploader}
    if not h.valid_config(record):
        stop("the new configuration would not be well formed; nothing was changed")
    write(out, record)


def state_out(out):
    write(out, helper().record_of(None))


def recover(config, state, account, live, out):
    h = helper()
    if account != "1" or not h.valid_config(read_json(config)):
        stop("recovery needs an existing install with a well-formed configuration")
    if Path(state).exists():
        stop(f"{state} exists; recovery only replaces a lost state")
    if not re.fullmatch(r"[0-9a-f]{40}", live):
        stop("the live commit must be a 40-hex commit SHA")
    write(out, h.record_of(live))


def main(argv):
    commands = {"plan": (plan, 3), "config": (config_out, 8), "state": (state_out, 1), "recover": (recover, 5)}
    if not argv or argv[0] not in commands or len(argv) - 1 != commands[argv[0]][1]:
        stop("usage: see the docstring")
    func, _ = commands[argv[0]]
    func(*argv[1:])


if __name__ == "__main__":
    os.umask(0o077)
    main(sys.argv[1:])
