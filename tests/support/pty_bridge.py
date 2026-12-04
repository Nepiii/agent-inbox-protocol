"""Runs a program on a pseudo-terminal, which becomes its controlling terminal, for the
tests (#71). What the test writes to this bridge's standard input is written to that
terminal, with echo off; what the program writes to the terminal is copied to this
bridge's standard output, with carriage returns removed. SIGTERM and SIGINT sent to the
bridge are passed on to the program, and the bridge ends with the program's exit status.

What a test driven this way shows, and what it does not: the input arrives on the
program's controlling terminal, the channel the program reads owner decisions from. It
does not show that a person typed it; nothing a program can check shows that.

Usage: pty_bridge.py <program> [arguments...]   Test helper; not part of the program.
"""
import os
import pty
import select
import signal
import sys
import termios

args = sys.argv[1:]
pid, fd = pty.fork()
if pid == 0:
    attrs = termios.tcgetattr(0)
    attrs[3] &= ~termios.ECHO
    termios.tcsetattr(0, termios.TCSANOW, attrs)
    os.execv(args[0], args)


def forward(signum, _frame):
    try:
        os.kill(pid, signum)
    except ProcessLookupError:
        pass


signal.signal(signal.SIGTERM, forward)
signal.signal(signal.SIGINT, forward)

stdin_open = True
while True:
    watched = [fd] + ([0] if stdin_open else [])
    try:
        ready, _, _ = select.select(watched, [], [], 0.5)
    except InterruptedError:
        continue
    if fd in ready:
        try:
            data = os.read(fd, 4096)
        except OSError:
            data = b""
        if not data:
            break
        sys.stdout.buffer.write(data.replace(b"\r", b""))
        sys.stdout.buffer.flush()
    if 0 in ready:
        data = os.read(0, 4096)
        if data:
            os.write(fd, data)
        else:
            stdin_open = False

_, status = os.waitpid(pid, 0)
code = os.waitstatus_to_exitcode(status)
sys.exit(code if code >= 0 else 128 - code)
