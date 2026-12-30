"""After the tests: is a program or helper that they started in this checkout still running?

Looks at the processes of this user for the built programs under this checkout's target folder
(a test program, agent-inbox) and for the tests' helpers (tests/support/). Whatever it finds
after a short wait it lists, and it exits 1. It ends nothing itself: a program you started by
hand from target/ is listed as well, and is yours to stop. The list has process IDs and one of
two fixed words, never a command line or a path: logs of these checks can be public.

A program that goes on after its test keeps asking the port its relay had, which by then may be
another program's.

Usage: python3 -I scripts/leftovers-check.py [target folder]
"""
import os
import pathlib
import subprocess
import sys
import time

ROOT = pathlib.Path(__file__).resolve().parent.parent
WAIT = 10  # seconds: what is ending may end


def running():
    """(pid, parent, command line) of each process of this user that has not ended."""
    out = subprocess.run(["ps", "-ww", "-U", str(os.getuid()), "-o", "pid=,ppid=,stat=,command="],
                         stdout=subprocess.PIPE, check=True).stdout.decode("utf-8", "replace")
    for line in out.splitlines():
        pid, parent, state, command = (line.split(None, 3) + [""])[:4]
        if not state.startswith("Z"):
            yield int(pid), int(parent), command


def left(target):
    programs, helpers = f"{target}/", f"{ROOT}/tests/support/"
    found = []
    for pid, parent, command in running():
        # A program by its path; a helper as the script that Python was given.
        if command.startswith(programs) or helpers in command.split(" -c ", 1)[0] and "ython" in command.split(None, 1)[0]:
            found.append((pid, parent, "program" if command.startswith(programs) else "test helper"))
    return found


def main():
    target = pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else os.environ.get("CARGO_TARGET_DIR") or "target")
    target = (ROOT / target).resolve()
    end = time.monotonic() + WAIT
    while (found := left(target)) and time.monotonic() < end:
        time.sleep(0.5)
    if found:
        print("leftovers: these were started from this checkout and still run:", file=sys.stderr)
        for pid, parent, kind in found:
            print(f"  {pid} (started by {parent}): {kind}", file=sys.stderr)
        sys.exit(1)
    print("leftovers: none")


if __name__ == "__main__":
    main()
