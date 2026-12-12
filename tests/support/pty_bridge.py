"""Runs a program on a pseudo-terminal, which becomes its controlling terminal, for the
tests (#71). SIGTERM and SIGINT sent to the bridge are passed on to the program; a second one
kills the program (SIGKILL). The bridge ends with the program's exit status. The terminal has echo off.

Two modes:
- default: the terminal is also the program's standard input and output. What the test
  writes to this bridge's standard input is written to the terminal; what the program
  writes to the terminal is copied to this bridge's standard output (carriage returns
  removed).
- PTY_BRIDGE_SEPARATE=1: the program's standard input and standard output are two pipes
  of their own, apart from the terminal. The test writes lines "T <text>" (to the
  terminal), "M <text>" (to the program's standard input), "M-RAW <text>" (the same,
  written in full with no newline, the pipe left open), "M-EOF" (closes it) and
  "O-PAUSE" (stops reading the program's standard output, so that its pipe fills, as
  when the reader of a program's output stalls). Lines for standard input that the pipe
  cannot take at once are dropped. The bridge prints the terminal's lines as
  "T| <line>" and standard output's as "O| <line>", so a test can tell which channel
  each line came on.

What a test driven this way shows, and what it does not: the input arrives on the
program's controlling terminal (or on its standard input), the channels the program
tells apart. It does not show that a person typed anything; nothing a program can check
shows that.

Usage: pty_bridge.py <program> [arguments...]   Test helper; not part of the program.
"""
import os
import pty
import select
import signal
import sys
import termios

args = sys.argv[1:]
separate = os.environ.get("PTY_BRIDGE_SEPARATE") == "1"
in_w = None
if separate:
    in_r, in_w = os.pipe()
    out_r, out_w = os.pipe()

pid, fd = pty.fork()
if pid == 0:
    attrs = termios.tcgetattr(0)
    attrs[3] &= ~termios.ECHO
    termios.tcsetattr(0, termios.TCSANOW, attrs)
    if separate:
        os.dup2(in_r, 0)
        os.dup2(out_w, 1)
        for extra in (in_r, in_w, out_r, out_w):
            os.close(extra)
    os.environ.pop("PTY_BRIDGE_SEPARATE", None)
    os.execv(args[0], args)

paused = False
if separate:
    os.close(in_r)
    os.close(out_w)
    os.set_blocking(in_w, False)


signals = 0


def forward(signum, _frame):
    """Passes the signal on to the program. A second one (SIGTERM or SIGINT) kills the
    program: the tests' last resort for a program that does not stop, confined to the one
    process this bridge forked."""
    global signals
    signals += 1
    try:
        os.kill(pid, signal.SIGKILL if signals > 1 else signum)
    except ProcessLookupError:
        pass


signal.signal(signal.SIGTERM, forward)
signal.signal(signal.SIGINT, forward)


def emit(prefix, pending, data):
    """Copies complete lines of `data` (after `pending`) out, prefixed; returns the rest."""
    pending += data.replace(b"\r", b"")
    if not prefix:
        sys.stdout.buffer.write(pending)
        sys.stdout.buffer.flush()
        return b""
    *lines, rest = pending.split(b"\n")
    for line in lines:
        sys.stdout.buffer.write(prefix + line + b"\n")
    sys.stdout.buffer.flush()
    return rest


sources = {fd: b"T| " if separate else b""}
if separate:
    sources[out_r] = b"O| "
pending = {source: b"" for source in sources}
stdin_open = True
typed = b""
while fd in sources:
    watched = [s for s in sources if not (paused and s != fd)] + ([0] if stdin_open else [])
    try:
        ready, _, _ = select.select(watched, [], [], 0.5)
    except InterruptedError:
        continue
    for source in [s for s in ready if s in sources]:
        try:
            data = os.read(source, 4096)
        except OSError:
            data = b""
        if not data:
            if pending[source] and sources[source]:
                sys.stdout.buffer.write(sources[source] + pending[source] + b"\n")
                sys.stdout.buffer.flush()
            del sources[source]
            continue
        pending[source] = emit(sources[source], pending[source], data)
    if 0 in ready:
        data = os.read(0, 4096)
        if not data:
            stdin_open = False
        elif not separate:
            os.write(fd, data)
        else:
            typed += data
            *lines, typed = typed.split(b"\n")
            for line in lines:
                if line.startswith(b"T "):
                    os.write(fd, line[2:] + b"\n")
                elif line.startswith(b"M ") and in_w is not None:
                    try:
                        os.write(in_w, line[2:] + b"\n")
                    except BlockingIOError:
                        pass
                elif line.startswith(b"M-RAW ") and in_w is not None:
                    # The text with no newline after it, written in full (blocking until
                    # the program has read it), the pipe left open.
                    os.set_blocking(in_w, True)
                    os.write(in_w, line[6:])
                    os.set_blocking(in_w, False)
                elif line == b"O-PAUSE":
                    paused = True
                elif line == b"M-EOF" and in_w is not None:
                    os.close(in_w)
                    in_w = None

# The program has closed its terminal; copy what is left on its standard output.
if separate and out_r in sources and not paused:
    rest = b""
    while True:
        try:
            data = os.read(out_r, 4096)
        except OSError:
            break
        if not data:
            break
        rest += data
    if rest or pending[out_r]:
        emit(b"O| ", pending[out_r], rest + b"\n")

_, status = os.waitpid(pid, 0)
code = os.waitstatus_to_exitcode(status)
if os.environ.get("PTY_BRIDGE_REPORT_MODE") == "1":
    # The terminal's input mode as the program left it (read from this side of the pair).
    try:
        lflag = termios.tcgetattr(fd)[3]
        sys.stdout.write("TTY-MODE icanon=%d\n" % (1 if lflag & termios.ICANON else 0))
    except termios.error:
        sys.stdout.write("TTY-MODE unknown\n")
    sys.stdout.flush()
sys.exit(code if code >= 0 else 128 - code)
