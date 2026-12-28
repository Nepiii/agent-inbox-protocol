"""Tests of scripts/leftovers-check.py, in a synthetic checkout with synthetic programs.

Run: python3 -I scripts/leftovers-check-test.py
"""
import contextlib
import importlib.util
import io
import pathlib
import shutil
import subprocess
import sys
import tempfile
import unittest

HERE = pathlib.Path(__file__).resolve().parent


class Leftovers(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = pathlib.Path(folder.name).resolve()
        for name in ("checkout", "other"):
            (self.root / name / "scripts").mkdir(parents=True)
            shutil.copy(HERE / "leftovers-check.py", self.root / name / "scripts")

    def start(self, checkout, path, helper=False, words=()):
        """A synthetic program (a copy of the shell), or a Python helper, at this path. Not a copy
        of sleep: on some systems that is one program for many commands, which goes by its name."""
        at = self.root / checkout / path
        at.parent.mkdir(parents=True, exist_ok=True)
        if helper:
            at.write_text("import sys\nprint('ready', flush=True)\nsys.stdin.read()\n")
            words = [sys.executable, "-I", at, *words]
        else:
            shutil.copy("/bin/sh", at)
            words = [at, "-c", "echo ready; read -r line; :"]
        started = subprocess.Popen(words, stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        for end in (started.stdin, started.stdout):
            self.addCleanup(end.close)
        self.addCleanup(started.wait)
        self.addCleanup(started.kill)
        self.assertEqual(started.stdout.readline(), b"ready\n", "it runs")
        return started

    def check(self, wait=0.3):
        spec = importlib.util.spec_from_file_location("check", self.root / "checkout/scripts/leftovers-check.py")
        check = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(check)
        check.WAIT, kept, sys.argv = wait, sys.argv, ["leftovers-check.py", "target"]
        said = io.StringIO()
        try:
            with contextlib.redirect_stderr(said), contextlib.redirect_stdout(said):
                check.main()
            return 0, said.getvalue()
        except SystemExit as e:
            return e.code, said.getvalue()
        finally:
            sys.argv = kept

    def test_none(self):
        self.start("other", "target/debug/agent-inbox")
        self.start("checkout", "elsewhere/agent-inbox")
        self.assertEqual(self.check(), (0, "leftovers: none\n"))

    def test_a_program_and_a_helper_are_listed_and_not_ended(self):
        for started in (self.start("checkout", "target/debug/agent-inbox"),
                        self.start("checkout", "tests/support/pty_bridge.py", helper=True)):
            code, said = self.check()
            self.assertEqual(code, 1)
            self.assertIn(f"  {started.pid} (started by ", said)
            self.assertIsNone(started.poll())

    def test_the_output_has_no_command_line_and_no_path(self):
        started = self.start("checkout", "tests/support/pty_bridge.py", True, ["synthetic-sentinel"])
        ran = subprocess.run([sys.executable, "-I", self.root / "checkout/scripts/leftovers-check.py", "target"],
                             env={"PATH": "/usr/bin:/bin"}, capture_output=True, text=True)
        self.assertEqual((ran.returncode, ran.stdout), (1, ""))
        self.assertRegex(ran.stderr, r"\Aleftovers: these were started from this checkout and still run:\n"
                                     rf"  {started.pid} \(started by \d+\): test helper\n\Z")

    def test_a_program_whose_file_is_gone(self):
        started = self.start("checkout", "target/debug/agent-inbox")
        shutil.rmtree(self.root / "checkout/target")
        code, said = self.check()
        self.assertEqual(code, 1)
        self.assertIn(str(started.pid), said)

    def test_what_is_ending_may_end(self):
        started = self.start("checkout", "target/debug/agent-inbox")
        killer = subprocess.Popen(["sh", "-c", f"sleep 1; kill {started.pid}"])
        self.assertEqual(self.check(wait=10)[0], 0)
        killer.wait()


if __name__ == "__main__":
    unittest.main()
