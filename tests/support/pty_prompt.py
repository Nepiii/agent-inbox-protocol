"""Drives the agent-inbox binary under a pseudo-terminal with synthetic input.

Usage: pty_prompt.py <binary> <dir> <relay-url>
Prints one JSON object: whether echo was off when each prompt appeared, whether a
typed secret came back on the terminal, and whether echo was on again afterwards.
Synthetic values only. Test helper; not part of the program.
"""
import json
import os
import pty
import select
import sys
import termios
import time

binary, directory, relay = sys.argv[1:4]
passphrase = b"synthetic-typed-passphrase"
password = b"synthetic-typed-password"
env = {k: v for k, v in os.environ.items() if not k.startswith("AGENT_INBOX_")}

pid, fd = pty.fork()
if pid == 0:
    os.execve(binary, [binary, "--dir", directory, "init", "--relay", relay, "--user", "synthetic"], env)

seen = b""


def read_until(marker, seconds=20):
    global seen
    deadline = time.time() + seconds
    while marker not in seen and time.time() < deadline:
        ready, _, _ = select.select([fd], [], [], 0.1)
        if ready:
            try:
                seen += os.read(fd, 4096)
            except OSError:
                break
    return marker in seen


def echo_on():
    return bool(termios.tcgetattr(fd)[3] & termios.ECHO)


result = {}
result["prompt1"] = read_until(b"Store passphrase: ")
result["echo_at_prompt1"] = echo_on()
os.write(fd, passphrase + b"\n")
result["prompt2"] = read_until(b"Relay account password: ")
result["echo_at_prompt2"] = echo_on()
os.write(fd, password + b"\n")
# The program now contacts the relay, which never answers; give it a moment.
time.sleep(1.0)
read_until(b"\x00", 1)
result["echo_after"] = echo_on()
result["secret_shown"] = passphrase in seen or password in seen
os.kill(pid, 9)
os.waitpid(pid, 0)
print(json.dumps(result))
