#!/usr/bin/env python3
"""Exercise the native Linux package layout when ldd resolves the loader."""

from pathlib import Path
import runpy
import subprocess
import tempfile
import unittest
from unittest.mock import patch


class LinuxPackageTest(unittest.TestCase):
    def test_copies_the_interpreter_at_the_elf_requested_path(self):
        checker = runpy.run_path(str(Path(__file__).with_name("check-player-package.py")))
        with tempfile.TemporaryDirectory(prefix="rustia-player-layout-") as directory:
            root = Path(directory)
            actual = root / "aarch64-linux-gnu" / "ld-linux-aarch64.so.1"
            actual.parent.mkdir()
            actual.write_bytes(b"loader")
            requested = root / "ld-linux-aarch64.so.1"
            requested.symlink_to(actual)
            package = root / "package"
            with patch.object(subprocess, "check_output", side_effect=[
                f"      [Requesting program interpreter: {requested}]\n",
                f"        {requested} => {actual} (0x00000001)\n",
            ]):
                checker["linux_libraries"](root / "game", package)

            for loader in (requested, actual):
                installed = package / loader.relative_to("/")
                self.assertEqual(installed.read_bytes(), b"loader")
                self.assertFalse(installed.is_symlink())


if __name__ == "__main__":
    unittest.main()
