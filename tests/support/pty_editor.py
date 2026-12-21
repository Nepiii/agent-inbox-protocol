"""Runs a program on a pseudo-terminal that shows typing (echo on and line mode, as a
person's terminal starts), for the tests of run's line editor at `inbox> `.

The test writes lines to this helper's standard input:
  W <hex>      those bytes, written to the terminal at once (typing, or a paste)
  C <columns>  the terminal's width changes (the program is told, as by a window)
The helper writes lines to its standard output:
  R <hex>      bytes the program wrote to the terminal, exactly as they came
  MODE icanon=<0|1> echo=<0|1>   the terminal's mode once the program has ended
  EXIT <code>  the program's exit status
On SIGTERM it kills and reaps the program it started, and ends.

Usage: pty_editor.py <columns> <program> [arguments...]   Test helper; not part of the
program. Synthetic input only.
"""
import fcntl
import os
import pty
import select
import signal
import struct
import sys
import termios

columns, args = int(sys.argv[1]), sys.argv[2:]


def resize(fd, cols):
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 40, cols, 0, 0))


pid, fd = pty.fork()
if pid == 0:
    resize(0, columns)
    os.execv(args[0], args)


def end(_signum, _frame):
    """Asked to end (the test is over, however it ended): the program this helper
    started, and only it, is killed and reaped, then the helper ends."""
    try:
        os.kill(pid, signal.SIGKILL)
    except ProcessLookupError:
        pass
    try:
        os.waitpid(pid, 0)
    except ChildProcessError:
        pass
    os._exit(1)


signal.signal(signal.SIGTERM, end)

out = sys.stdout
typed = b""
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
        out.write("R %s\n" % data.hex())
        out.flush()
    if 0 in ready:
        data = os.read(0, 65536)
        if not data:
            stdin_open = False
            continue
        typed += data
        *lines, typed = typed.split(b"\n")
        for line in lines:
            if line.startswith(b"W "):
                os.write(fd, bytes.fromhex(line[2:].decode()))
            elif line.startswith(b"C "):
                resize(fd, int(line[2:]))

try:
    attrs = termios.tcgetattr(fd)
    out.write(
        "MODE icanon=%d echo=%d\n"
        % (1 if attrs[3] & termios.ICANON else 0, 1 if attrs[3] & termios.ECHO else 0)
    )
except termios.error:
    out.write("MODE unknown\n")
_, status = os.waitpid(pid, 0)
out.write("EXIT %d\n" % os.waitstatus_to_exitcode(status))
out.flush()
