# For the tests' Python helpers: a helper ends when the test process that started it is gone,
# however that went (it returned, panicked, was killed or interrupted). It looks four times a
# second, by a timer, so also while it waits for something else; the same on Linux and macOS.
# (Linux's parent-death signal would not do: it is sent when the thread that started the helper
# ends, and each test is a thread of its own.)
# tests/support/pty_bridge.py imports this; tests/common/process.rs (`driver`) puts it before
# the text of a helper given with -c.
import atexit
import os
import signal


def end_with(parent, end=lambda: os._exit(1)):
    def look(*_):
        if os.getppid() != parent:
            end()

    signal.signal(signal.SIGALRM, look)
    signal.setitimer(signal.ITIMER_REAL, 0.25, 0.25)
    # Off before Python shuts down: with its handler gone, the signal would end the helper.
    atexit.register(signal.setitimer, signal.ITIMER_REAL, 0)
    look()


