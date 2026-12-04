"""Tests for scripts/relay-forward.py's port file: it is written into a fresh private
temporary file and renamed into place, never into an existing file, and a failure leaves
no temporary file behind. Synthetic files only, in a disposable directory.

Usage: python3 -I scripts/relay-forward-test.py
"""

import importlib.util
import os
import stat
import sys
import tempfile
import unittest
from unittest import mock

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location(
    "relay_forward", os.path.join(HERE, "relay-forward.py")
)
relay_forward = importlib.util.module_from_spec(spec)
spec.loader.exec_module(relay_forward)


def mode(path):
    return stat.S_IMODE(os.lstat(path).st_mode)


class Announce(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.port_file = os.path.join(self.dir.name, "forward.port")

    def tearDown(self):
        self.dir.cleanup()

    def entries(self):
        return sorted(os.listdir(self.dir.name))

    def test_a_fresh_port_file_is_private_and_whole(self):
        relay_forward.announce(self.port_file, 4242)
        with open(self.port_file) as f:
            self.assertEqual(f.read(), "4242\n")
        self.assertEqual(mode(self.port_file), 0o600)
        self.assertEqual(self.entries(), ["forward.port"])

    def test_existing_files_are_never_reused_or_changed(self):
        # A world-readable file where the port file goes, and files with the names a
        # predictable temporary file might have: none is written into.
        old_port = os.open(self.port_file, os.O_WRONLY | os.O_CREAT, 0o644)
        os.write(old_port, b"9999\n")
        os.close(old_port)
        os.chmod(self.port_file, 0o644)
        old_inode = os.lstat(self.port_file).st_ino
        bystanders = {}
        for name in ("forward.port.partial", ".forward-port-", "forward.port.tmp"):
            path = os.path.join(self.dir.name, name)
            with open(path, "w") as f:
                f.write("synthetic bystander\n")
            os.chmod(path, 0o644)
            bystanders[path] = os.lstat(path)
        relay_forward.announce(self.port_file, 4242)
        # The published file is a new, private file with the whole value.
        with open(self.port_file) as f:
            self.assertEqual(f.read(), "4242\n")
        self.assertEqual(mode(self.port_file), 0o600)
        self.assertNotEqual(os.lstat(self.port_file).st_ino, old_inode)
        # Every bystander is exactly as it was.
        for path, before in bystanders.items():
            after = os.lstat(path)
            self.assertEqual((after.st_ino, after.st_mtime_ns, stat.S_IMODE(after.st_mode)),
                             (before.st_ino, before.st_mtime_ns, 0o644), path)
            with open(path) as f:
                self.assertEqual(f.read(), "synthetic bystander\n")
        # No temporary file is left.
        self.assertEqual(len(self.entries()), 1 + len(bystanders))

    def test_a_failure_leaves_no_temporary_file(self):
        with mock.patch.object(relay_forward.os, "replace", side_effect=OSError("synthetic")):
            with self.assertRaises(OSError):
                relay_forward.announce(self.port_file, 4242)
        self.assertEqual(self.entries(), [])


if __name__ == "__main__":
    result = unittest.main(exit=False, verbosity=1).result
    sys.exit(0 if result.wasSuccessful() else 1)
