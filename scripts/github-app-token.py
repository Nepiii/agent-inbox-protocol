#!/usr/bin/python3 -IS
"""The GitHub App token broker: one short-lived installation token for this repository, for one
of the team's two GitHub Apps, without the App's private key ever reaching a seat.

Installed by root as /usr/local/bin/aip-gh-token (0755, root-owned) and run only through sudo as
the account aip-github (scripts/github-app-broker-install.sh). A seat runs

    sudo -n -u aip-github /usr/local/bin/aip-gh-token agents     # or: review

and gets the token on standard output, valid for one hour. Nothing else is printed or logged.

The two Apps and what their tokens may do (fixed here, so that review sees them):
- agents (the lead and the builders): contents, pull requests, issues and workflows write;
  actions and checks read. No statuses, administration, secrets or actions write.
- review (review-security): statuses write; contents, pull requests and issues read.
Every token is limited to this one repository.

The interpreter is the system Python, isolated (-I) and without site packages (-S), named by
absolute path in the first line, so nothing from the caller's environment shapes its startup.
Before any credential is read:
  1. the environment is reduced to a fixed minimal set;
  2. the configuration (/etc/aip-github/config.json) must be a root-owned regular file that only
     root can write, of exactly the expected shape: the API host https://api.github.com, the
     repository ID, and for each App its App ID, installation ID and Infisical coordinates;
  3. the App's Infisical credential must be a private regular file owned by aip-github
     (/var/lib/aip-github/infisical-token-<app>, 0600), opened without following links.
Then the App's private key is fetched from Infisical into memory only; a nine-minute JWT is
signed through openssl, the key passed on an inherited pipe (never a file or an argument); and
GitHub (verified TLS, no proxy, no redirects, exact HTTP 201, a bounded answer) is asked for an
installation token for this repository with exactly the App's permissions. The answer must say
exactly those permissions and exactly this repository, or nothing is printed.

The adapters that seats use (scripts/github-app-adapters.py) only protect against accidental
misuse: a seat that can run this broker can call GitHub directly with its token. And all seats
run as one OS user today, so any seat can ask for either App's token: review independence is
policy and audit, not enforcement, until review-security runs under its own account.

Exit 0 a token printed; 1 refused (nothing printed); 2 usage.
"""
import base64
import json
import os
import re
import ssl
import stat
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.request
from pathlib import Path

CONFIG = Path("/etc/aip-github/config.json")
STATE = Path("/var/lib/aip-github")
INFISICAL = "/usr/bin/infisical"
INFISICAL_DOMAIN = "https://app.infisical.com"
OPENSSL = "/usr/bin/openssl"
API = "https://api.github.com"
SAFE_ENV = {"PATH": "/usr/bin:/bin", "LANG": "C.UTF-8"}
PERMISSIONS = {
    "agents": {"contents": "write", "pull_requests": "write", "issues": "write", "workflows": "write",
               "actions": "read", "checks": "read", "metadata": "read"},
    "review": {"statuses": "write", "contents": "read", "pull_requests": "read", "issues": "read",
               "metadata": "read"},
}
SECRET = {"agents": "AIP_AGENTS_APP_KEY", "review": "AIP_REVIEW_APP_KEY"}
INFISICAL_TOKEN_RE = re.compile(r"[A-Za-z0-9._-]{20,4096}")
# An installation token: ghs_ and then, since GitHub's 2026 format, a JWT-based body of about 520
# characters with '.', '-' and '_' (GitHub's own suggested check is ghs_[A-Za-z0-9._-]{36,}); the
# older 40-character tokens match too. Bounded, and nothing a header or credential line could not
# carry (no space, no line break, no '/').
GITHUB_TOKEN_RE = re.compile(r"ghs_[A-Za-z0-9._-]{36,2048}")
MAX_KEY = 16384  # an RSA key of up to 8192 bits fits
SIGN_SECONDS = 30  # one deadline for handing over the key and signing
PEM_RE = re.compile(r"-----BEGIN (RSA )?PRIVATE KEY-----\n[A-Za-z0-9+/=\n]+-----END (RSA )?PRIVATE KEY-----\n?")


class Refused(Exception):
    pass


def check_config(config):
    """The configuration's exact shape; every value checked."""
    coords = re.compile(r"[A-Za-z0-9_/-]{1,128}")
    ok = (isinstance(config, dict) and set(config) == {"api", "repo_id", "apps"}
          and config["api"] == API
          and type(config["repo_id"]) is int and config["repo_id"] > 0
          and isinstance(config["apps"], dict) and set(config["apps"]) == set(PERMISSIONS))
    if ok:
        for app in config["apps"].values():
            ok = ok and (isinstance(app, dict) and set(app) == {"app_id", "installation_id", "infisical"}
                         and type(app["app_id"]) is int and app["app_id"] > 0
                         and type(app["installation_id"]) is int and app["installation_id"] > 0
                         and isinstance(app["infisical"], dict)
                         and set(app["infisical"]) == {"project_id", "environment", "path"}
                         and all(isinstance(v, str) and coords.fullmatch(v) for v in app["infisical"].values()))
    if not ok:
        raise Refused("the broker's configuration is not of the expected shape")
    return config


def read_config(path=CONFIG):
    """A root-owned regular file that only root can write, opened without following links."""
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
        return check_config(json.loads(data))
    except ValueError:
        raise Refused("the broker's configuration is not JSON") from None


def private_file(path, uid):
    """A credential file: regular, single link, owned by `uid`, no group or other permissions."""
    try:
        fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW)
    except OSError:
        raise Refused("the App's Infisical credential is unavailable") from None
    try:
        st = os.fstat(fd)
        if not stat.S_ISREG(st.st_mode) or st.st_uid != uid or st.st_mode & 0o077 or st.st_nlink != 1:
            raise Refused("the App's Infisical credential must be a private regular file the broker owns (0600)")
        data = os.read(fd, 8192)
    finally:
        os.close(fd)
    value = data.decode("ascii", "replace").strip()
    if not INFISICAL_TOKEN_RE.fullmatch(value):
        raise Refused("the App's Infisical credential is malformed")
    return value


def infisical_key(app, config, state=STATE, uid=None):
    """The App's private key, from Infisical, into memory only."""
    token = private_file(state / f"infisical-token-{app}", os.getuid() if uid is None else uid)
    coords = config["apps"][app]["infisical"]
    command = [INFISICAL, "secrets", "get", SECRET[app], "--projectId", coords["project_id"], "--domain", INFISICAL_DOMAIN,
               "--env", coords["environment"], "--path", coords["path"], "--expand=false", "--include-imports=false",
               "--secret-overriding=false", "--plain", "--silent"]
    try:
        # A fixed working directory the broker owns: no seat's repository configuration
        # (an .infisical.json, for example) can become an input.
        result = subprocess.run(command, check=True, capture_output=True, text=True, timeout=30, cwd=state,
                                env={**SAFE_ENV, "HOME": str(state), "INFISICAL_TOKEN": token,
                                     "INFISICAL_DISABLE_TELEMETRY": "1", "INFISICAL_DISABLE_UPDATE_CHECK": "true"})
    except (OSError, subprocess.SubprocessError):
        raise Refused(f"Infisical could not provide the {app} App's key") from None
    if len(result.stdout.encode()) > MAX_KEY:
        raise Refused(f"Infisical's value for the {app} App's key is larger than any RSA key")
    return result.stdout


def b64url(data):
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode("ascii")


def signed_jwt(app_id, key_pem, now=None, openssl=OPENSSL):
    """An RS256 JWT for the App, valid nine minutes. The key goes to openssl on an inherited pipe
    (/dev/fd/N), the data on standard input: never a file, never an argument."""
    if len(key_pem.encode()) > MAX_KEY:
        raise Refused("the App's key is larger than any RSA key it could be")
    if not PEM_RE.fullmatch(key_pem.strip() + "\n"):
        raise Refused("the App's key is not a PEM private key")
    now = int(time.time()) if now is None else now
    head = b64url(json.dumps({"alg": "RS256", "typ": "JWT"}, separators=(",", ":")).encode())
    body = b64url(json.dumps({"iat": now - 60, "exp": now + 540, "iss": app_id}, separators=(",", ":")).encode())
    data = f"{head}.{body}".encode()
    # openssl starts first, holding the pipe's read end; a writer thread streams the key into
    # it while openssl reads, and one deadline covers the whole exchange. The key is either
    # written in full and signed with, or the signing is refused: no write can block forever,
    # whatever the pipe's size.
    key = key_pem.encode()
    read_end, write_end = os.pipe()
    deadline = time.monotonic() + SIGN_SECONDS
    written = threading.Event()

    def feed():
        try:
            view = memoryview(key)
            while view:
                view = view[os.write(write_end, view):]
            written.set()
        except OSError:
            pass
        finally:
            os.close(write_end)
    try:
        proc = subprocess.Popen([openssl, "dgst", "-sha256", "-sign", f"/dev/fd/{read_end}"],
                                stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                pass_fds=(read_end,), env=SAFE_ENV)
    except OSError:
        os.close(read_end)
        os.close(write_end)
        raise Refused("openssl could not sign the App's JWT") from None
    os.close(read_end)
    writer = threading.Thread(target=feed, daemon=True)
    writer.start()
    try:
        out, _ = proc.communicate(data, timeout=max(0.1, deadline - time.monotonic()))
    except subprocess.TimeoutExpired:
        proc.kill()
        proc.communicate()
        raise Refused("openssl did not sign the App's JWT in time") from None
    finally:
        if proc.poll() is None:
            proc.kill()
    # openssl has exited: a writer still blocked gets EPIPE now; wait for it within the deadline.
    writer.join(max(0.1, deadline - time.monotonic()))
    if writer.is_alive() or not written.is_set():
        raise Refused("the App's key could not be handed to openssl in full")
    run = subprocess.CompletedProcess(proc.args, proc.returncode, out)
    if run.returncode != 0 or not run.stdout:
        raise Refused("openssl could not sign the App's JWT")
    return f"{head}.{body}.{b64url(run.stdout)}"


class _NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        raise Refused(f"GitHub answered with a redirect (HTTP {code}); not followed")


def opener(context=None):
    """Verified TLS, no proxy, no redirects."""
    return urllib.request.build_opener(urllib.request.ProxyHandler({}), _NoRedirect(),
                                       urllib.request.HTTPSHandler(context=context or ssl.create_default_context()))


def mint(app, config, key_pem, api=None, open_url=None, now=None):
    """The installation token, checked: exactly this repository, exactly the App's permissions."""
    if app not in PERMISSIONS:
        raise Refused(f"no App {app!r}")
    entry = config["apps"][app]
    jwt = signed_jwt(entry["app_id"], key_pem, now)
    url = f"{api or config['api']}/app/installations/{entry['installation_id']}/access_tokens"
    body = json.dumps({"repository_ids": [config["repo_id"]], "permissions": PERMISSIONS[app]}).encode()
    request = urllib.request.Request(url, data=body, method="POST", headers={
        "Authorization": f"Bearer {jwt}", "Accept": "application/vnd.github+json",
        "X-GitHub-Api-Version": "2022-11-28", "User-Agent": "aip-gh-token", "Content-Type": "application/json"})
    try:
        with (open_url or opener().open)(request, timeout=30) as resp:
            status, data = resp.status, resp.read(65537)
    except urllib.error.HTTPError as exc:
        raise Refused(f"GitHub refused the token request (HTTP {exc.code})") from None
    except (urllib.error.URLError, OSError, ValueError):
        raise Refused("GitHub could not be reached for the token") from None
    if status != 201 or len(data) > 65536:
        raise Refused(f"GitHub answered HTTP {status}, not 201 with a bounded answer")
    try:
        answer = json.loads(data)
    except ValueError:
        raise Refused("GitHub's answer is not JSON") from None
    token = answer.get("token") if isinstance(answer, dict) else None
    if not isinstance(token, str) or not GITHUB_TOKEN_RE.fullmatch(token):
        raise Refused("GitHub's answer holds no installation token")
    if answer.get("permissions") != PERMISSIONS[app]:
        raise Refused("the token's permissions are not exactly the App's")
    repos = answer.get("repositories")
    if (answer.get("repository_selection") != "selected" or not isinstance(repos, list)
            or [r.get("id") if isinstance(r, dict) else None for r in repos] != [config["repo_id"]]):
        raise Refused("the token is not limited to exactly this repository")
    return token


def main(argv):
    os.environ.clear()
    os.environ.update(SAFE_ENV)
    if len(argv) != 2 or argv[1] not in PERMISSIONS:
        print("usage: aip-gh-token agents|review", file=sys.stderr)
        return 2
    app = argv[1]
    try:
        config = read_config()
        token = mint(app, config, infisical_key(app, config))
    except Refused as exc:
        print(f"aip-gh-token: refused: {exc}", file=sys.stderr)
        return 1
    sys.stdout.write(token + "\n")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
