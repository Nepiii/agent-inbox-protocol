"""Drives the agent-inbox binary under a pseudo-terminal with synthetic input.

Usage: pty_prompt.py <binary> <dir> <relay-url> <mode> <stty-wrapper-dir>
Modes:
  both-prompted      no secret in the environment; both are typed
  password-injected  the account password is in the environment; the passphrase is typed
  invalid-passphrase the passphrase variable holds bytes that are not valid text
  empty-passphrase   only Enter is typed at the passphrase prompt
  pair-accept        `pair accept`: the line to paste is asked for by name, first
Prints one JSON object. Synthetic values only. Test helper; not part of the program.
"""
import json
import os
import pty
import select
import sys
import termios
import time

sys.dont_write_bytecode = True  # the checkout stays as it is
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from parent import end_with  # noqa: E402

end_with(os.getppid())
binary, directory, relay, mode, wrapper = sys.argv[1:6]
passphrase = b"synthetic-typed-passphrase"
password = b"synthetic-typed-password"
injected_password = b"synthetic-injected-password"
env = {k: v for k, v in os.environb.items() if not k.startswith(b"AGENT_INBOX_")}
env[b"PATH"] = wrapper.encode() + b":" + env.get(b"PATH", b"/usr/bin:/bin")
if mode == "password-injected":
    env[b"AGENT_INBOX_ACCOUNT_PASSWORD"] = injected_password
elif mode == "invalid-passphrase":
    env[b"AGENT_INBOX_STORE_PASSPHRASE"] = b"synthetic-\xff\xfe-not-text"

pid, fd = pty.fork()
if pid == 0:
    if mode == "pair-accept":
        os.execve(binary, [binary, "--dir", directory, "pair", "accept"], env)
    os.execve(binary, [binary, "--dir", directory, "init", "--relay", relay, "--user", "synthetic"], env)

seen = b""


def read_until(marker, seconds=20):
    global seen
    deadline = time.time() + seconds
    while marker not in seen and time.time() < deadline:
        ready, _, _ = select.select([fd], [], [], 0.1)
        if ready:
            try:
                chunk = os.read(fd, 4096)
            except OSError:
                break
            if not chunk:
                break
            seen += chunk
    return marker in seen


def echo_on():
    try:
        return bool(termios.tcgetattr(fd)[3] & termios.ECHO)
    except termios.error:
        return None


result = {"mode": mode}
if mode == "pair-accept":
    result["asked"] = read_until(b"Paste the invite, then press Enter:")
    result["secret_prompt_first"] = b"passphrase (not shown): " in seen or b"password: " in seen
    os.write(fd, b"not an invite\n")
    result["refused"] = read_until(b"that is not an invite")
elif mode == "empty-passphrase":
    result["prompt1"] = read_until(b"Your inbox's passphrase (not shown): ")
    os.write(fd, b"\n")
    result["refused"] = read_until(b"nothing was typed for your inbox's passphrase")
    read_until(b"\x00", 1)
    result["prompt2"] = b"Password for your relay account (not shown): " in seen
    result["echo_after"] = echo_on()
elif mode == "invalid-passphrase":
    read_until(b"\x00", 5)
    result["prompted"] = b"passphrase (not shown): " in seen or b"password: " in seen
    result["named"] = b"AGENT_INBOX_STORE_PASSPHRASE" in seen
    result["value_shown"] = b"\xff\xfe" in seen or b"not-text" in seen
else:
    result["prompt1"] = read_until(b"Your inbox's passphrase (not shown): ")
    result["echo_at_prompt1"] = echo_on()
    os.write(fd, passphrase + b"\n")
    if mode == "both-prompted":
        result["prompt2"] = read_until(b"Password for your relay account (not shown): ")
        result["echo_at_prompt2"] = echo_on()
        os.write(fd, password + b"\n")
    else:
        result["prompt2"] = read_until(b"Password for your relay account (not shown): ", 2)
    time.sleep(1.0)
    read_until(b"\x00", 1)
    result["echo_after"] = echo_on()
    result["secret_shown"] = any(s in seen for s in (passphrase, password, injected_password))
try:
    os.kill(pid, 9)
except ProcessLookupError:
    pass
os.waitpid(pid, 0)
print(json.dumps(result))
