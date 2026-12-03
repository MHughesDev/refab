"""Unit tests of lemon_source.py on a fake clone, with `hg` stood in for (P1-15)."""

from __future__ import annotations

import hashlib
import io
import sys
import tempfile
import unittest
import zipfile
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))

import lemon_source as ls  # noqa: E402

REV = "ed2c21cbd6ef"


class FakeHg:
    """Answers `hg id -i` and `hg files -r REV --print0` for the clone."""

    def __init__(self, ident: str, files: list[str]):
        self.ident, self.files, self.calls = ident, files, []

    def __call__(self, repo: Path, *args: str) -> str:
        self.calls.append(args)
        if args == ("id", "-i"):
            return self.ident + "\n"
        if args == ("files", "-r", REV, "--print0"):
            return "".join(f + "\0" for f in self.files)
        raise AssertionError(f"unexpected hg {args}")


class LemonSource(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        root = Path(self.tmp.name)
        self.repo = root / "clone"
        (self.repo / "lemon").mkdir(parents=True)
        (self.repo / ".hg").mkdir()
        (self.repo / "CMakeLists.txt").write_text("project(LEMON)\n")
        (self.repo / "LICENSE").write_text("Boost Software License\n")
        (self.repo / "lemon" / "core.h").write_text("// core\n")
        (self.repo / ".hg" / "store").write_text("not in the archive")
        (self.repo / "untracked.txt").write_text("not in the archive")
        self.files = ["lemon/core.h", "LICENSE", "CMakeLists.txt"]
        self.out = root / "dl" / f"lemon-{REV}.zip"

    def tearDown(self):
        self.tmp.cleanup()

    def run_main(self, hg, out=None):
        argv = ["--repo", str(self.repo), "--rev", REV, "--out", str(out or self.out)]
        stdout, stderr = io.StringIO(), io.StringIO()
        with redirect_stdout(stdout), redirect_stderr(stderr):
            code = ls.main(argv, run=hg)
        return code, stdout.getvalue().strip(), stderr.getvalue()

    def test_archive_holds_exactly_the_tracked_files_and_prints_its_sha512(self):
        code, sha, err = self.run_main(FakeHg(REV, self.files))
        self.assertEqual(code, 0, err)
        self.assertEqual(sha, hashlib.sha512(self.out.read_bytes()).hexdigest())
        with zipfile.ZipFile(self.out) as z:
            self.assertEqual(
                z.namelist(),
                [f"lemon-{REV}/CMakeLists.txt", f"lemon-{REV}/LICENSE", f"lemon-{REV}/lemon/core.h"],
            )
            self.assertEqual(z.read(f"lemon-{REV}/lemon/core.h"), b"// core\n")
            self.assertTrue(all(i.compress_type == zipfile.ZIP_STORED for i in z.infolist()))
            self.assertTrue(all(i.date_time == ls.FIXED_TIME for i in z.infolist()))

    def test_same_changeset_gives_the_same_bytes(self):
        first = self.run_main(FakeHg(REV, self.files))[1]
        # Another clone, other file times, files listed in another order.
        for f in self.files:
            (self.repo / f).touch()
        second = self.run_main(FakeHg(REV, list(reversed(self.files))), self.out.with_name("again.zip"))[1]
        self.assertEqual(first, second)

    def test_a_clone_at_another_changeset_or_with_local_changes_fails(self):
        for ident in ("0123456789ab", f"{REV}+", ""):
            code, _, err = self.run_main(FakeHg(ident, self.files))
            self.assertEqual(code, 1)
            self.assertIn("expected exactly", err)
        self.assertFalse(self.out.exists())

    def test_a_rev_that_is_not_a_changeset_id_fails(self):
        hg = FakeHg(REV, self.files)
        with self.assertRaisesRegex(ls.SourceError, "12-digit changeset ID"):
            ls.tracked_files(self.repo, "tip", run=hg)
        self.assertEqual(hg.calls, [])

    def test_an_unsafe_path_fails(self):
        code, _, err = self.run_main(FakeHg(REV, ["CMakeLists.txt", "../outside"]))
        self.assertEqual(code, 1)
        self.assertIn("unsafe path", err)



class RealHgCall(unittest.TestCase):
    def test_hg_runs_from_inside_the_clone(self):
        """`hg files` prints paths relative to the current folder, so hg must
        run with the clone as its folder or every path gains a prefix."""
        seen = {}

        def fake_run(cmd, **kw):
            seen.update(kw, cmd=cmd)

            class R:
                returncode, stdout, stderr = 0, "", ""

            return R()

        real = ls.subprocess.run
        ls.subprocess.run = fake_run
        try:
            ls.hg(Path("/x/clone"), "files", "-r", REV, "--print0")
        finally:
            ls.subprocess.run = real
        self.assertEqual(seen["cwd"], str(Path("/x/clone")))
        self.assertEqual(seen["cmd"][:3], ["hg", "--repository", str(Path("/x/clone"))])

    def test_paths_with_a_prefix_are_refused(self):
        repo = Path("/x/clone")
        hg = FakeHg(REV, ["../clone/CMakeLists.txt", "../clone/lemon/core.h"])
        with self.assertRaises(ls.SourceError):
            ls.tracked_files(repo, REV, run=hg)


if __name__ == "__main__":
    unittest.main()
