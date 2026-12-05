"""Unit tests of smoke.py's exit-code reading (the programs themselves run only on Windows CI)."""

from __future__ import annotations

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

import smoke  # noqa: E402


class Classify(unittest.TestCase):
    def test_help_exits_are_ok(self):
        self.assertIsNone(smoke.classify(0))
        self.assertIsNone(smoke.classify(1))

    def test_loader_errors_are_named(self):
        self.assertEqual(smoke.classify(0xC0000135), "STATUS_DLL_NOT_FOUND")
        self.assertEqual(smoke.classify(-1073741515), "STATUS_DLL_NOT_FOUND")  # the same, signed
        self.assertEqual(smoke.classify(0xC0000139), "STATUS_ENTRYPOINT_NOT_FOUND")

    def test_other_codes_fail(self):
        self.assertEqual(smoke.classify(3), "exit code 0x3")

    def test_clean_env_puts_the_pack_first(self):
        env = smoke.clean_env(Path("pack"))
        self.assertTrue(env["PATH"].startswith(str(Path("pack") / "bin")))
        self.assertEqual(env["ALICEVISION_ROOT"], "pack")


if __name__ == "__main__":
    unittest.main()
