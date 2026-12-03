"""Unit tests of occt_source.py on a small git repository (ADR-0043)."""

from __future__ import annotations

import gzip
import io
import json
import os
import subprocess
import sys
import tarfile
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))

import occt_source as oc  # noqa: E402

ENV = {
    **os.environ,
    "GIT_AUTHOR_NAME": "t", "GIT_AUTHOR_EMAIL": "t@example.invalid",
    "GIT_COMMITTER_NAME": "t", "GIT_COMMITTER_EMAIL": "t@example.invalid",
    "GIT_AUTHOR_DATE": "2026-01-02T03:04:05Z", "GIT_COMMITTER_DATE": "2026-01-02T03:04:05Z",
    "GIT_CONFIG_NOSYSTEM": "1", "GIT_CONFIG_GLOBAL": os.devnull,
}


def sh(repo: Path, *args: str) -> str:
    return subprocess.run(["git", "-C", str(repo), *args], check=True, capture_output=True, text=True, env=ENV).stdout


def make_repo(root: Path, attributes: str = "*.bat eol=crlf\n") -> tuple[Path, str]:
    repo = root / "occt"
    repo.mkdir()
    sh(repo, "init", "-q", "-b", "main")
    (repo / ".gitattributes").write_text(attributes)
    (repo / "LICENSE_LGPL_21.txt").write_text("GNU LESSER GENERAL PUBLIC LICENSE 2.1\n")
    (repo / "src").mkdir()
    (repo / "src" / "TKernel.cxx").write_text("// kernel\n")
    (repo / "adm").mkdir()
    (repo / "adm" / "build.bat").write_bytes(b"@echo off\nrem build\n")
    tool = repo / "adm" / "gendoc"
    tool.write_text("#!/bin/sh\necho doc\n")
    tool.chmod(0o755)
    sh(repo, "add", "-A")
    sh(repo, "commit", "-q", "-m", "V8_0_1")
    return repo, sh(repo, "rev-parse", "HEAD").strip()


def quiet(fn, *args, **kw):
    out, err = io.StringIO(), io.StringIO()
    with redirect_stdout(out), redirect_stderr(err):
        code = fn(*args, **kw)
    return code, out.getvalue(), err.getvalue()


class Make(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.repo, self.commit = make_repo(self.root)

    def tearDown(self):
        self.tmp.cleanup()

    def make(self, out: str, **kw):
        return oc.make(self.repo, self.commit, "8.0.1", "V8_0_1", self.root / out, **kw)

    def test_archive_holds_every_file_under_the_tag_folder_with_the_note(self):
        rec = self.make("a")
        archive = self.root / "a" / "occt-8.0.1-source.tar.gz"
        self.assertEqual(rec["file"], archive.name)
        self.assertEqual(rec["files"], 5)
        self.assertEqual(rec["commit"], self.commit)
        with tarfile.open(archive) as tar:
            names = tar.getnames()
            self.assertEqual(names[0], "REFAB-SOURCE.txt")
            self.assertEqual(sorted(names[1:]), sorted(f"OCCT-V8_0_1/{n}" for n in (
                ".gitattributes", "LICENSE_LGPL_21.txt", "src/TKernel.cxx", "adm/build.bat", "adm/gendoc")))
            note = tar.extractfile("REFAB-SOURCE.txt").read().decode()
            self.assertIn(self.commit, note)
            self.assertIn("no patches", note)
            # The checkout's line endings, from the repository's own attributes.
            self.assertEqual(tar.extractfile("OCCT-V8_0_1/adm/build.bat").read(), b"@echo off\r\nrem build\r\n")
            self.assertEqual(tar.extractfile("OCCT-V8_0_1/src/TKernel.cxx").read(), b"// kernel\n")
            self.assertEqual(tar.getmember("OCCT-V8_0_1/adm/gendoc").mode, 0o755)
            for m in tar.getmembers():
                self.assertEqual((m.uid, m.gid, m.uname, m.gname), (0, 0, "", ""))
        self.assertEqual(json.loads((self.root / "a" / "occt-source.json").read_text()), rec)

    def test_same_commit_same_bytes_and_the_pin_holds(self):
        first = self.make("a")
        again = self.make("b", pin=first["tar_sha256"])
        self.assertEqual(first["tar_sha256"], again["tar_sha256"])
        self.assertEqual((self.root / "a" / first["file"]).read_bytes(), (self.root / "b" / again["file"]).read_bytes())
        with gzip.open(self.root / "a" / first["file"]) as f:
            self.assertEqual(len(f.read()) % 10240, 0)

    def test_a_different_source_fails_the_pin_and_leaves_no_file(self):
        with self.assertRaisesRegex(oc.SourceError, "pins"):
            self.make("a", pin="0" * 64)
        self.assertFalse((self.root / "a" / "occt-8.0.1-source.tar.gz").exists())
        self.assertFalse((self.root / "a" / "occt-source.json").exists())

    def test_wrong_commit_or_a_changed_file_is_refused(self):
        with self.assertRaisesRegex(oc.SourceError, "expected exactly"):
            oc.make(self.repo, "1" * 40, "8.0.1", "V8_0_1", self.root / "a")
        with self.assertRaisesRegex(oc.SourceError, "40-digit"):
            oc.make(self.repo, "b8f597c", "8.0.1", "V8_0_1", self.root / "a")
        (self.repo / "src" / "TKernel.cxx").write_text("// patched\n")
        with self.assertRaisesRegex(oc.SourceError, "changed tracked files"):
            self.make("a")

    def test_export_attributes_are_refused(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        repo, commit = make_repo(Path(tmp.name), "*.bat eol=crlf\ndox export-ignore\n")
        with self.assertRaisesRegex(oc.SourceError, "export-ignore"):
            oc.make(repo, commit, "8.0.1", "V8_0_1", Path(tmp.name) / "out")

    def test_main_prints_the_record(self):
        code, out, err = quiet(oc.main, ["make", "--repo", str(self.repo), "--commit", self.commit, "--version", "8.0.1",
                                         "--tag", "V8_0_1", "--out", str(self.root / "m")])
        self.assertEqual(code, 0, err)
        self.assertEqual(json.loads(out)["version"], "8.0.1")
        code, out, err = quiet(oc.main, ["make", "--repo", str(self.repo), "--commit", self.commit, "--version", "8.0.1",
                                         "--tag", "V8_0_1", "--out", str(self.root / "n"), "--tar-sha256", "f" * 64])
        self.assertEqual(code, 1)
        self.assertIn("pins", err)


class Verify(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        repo, commit = make_repo(self.root)
        self.dir = self.root / "out"
        self.rec = oc.make(repo, commit, "8.0.1", "V8_0_1", self.dir)
        self.pin = self.rec["tar_sha256"]

    def tearDown(self):
        self.tmp.cleanup()

    def test_good_folder_passes(self):
        self.assertEqual(oc.verify(self.dir, "8.0.1", self.pin)["commit"], self.rec["commit"])

    def test_other_pin_version_or_bytes_fail(self):
        with self.assertRaisesRegex(oc.SourceError, "pins"):
            oc.verify(self.dir, "8.0.1", "0" * 64)
        with self.assertRaisesRegex(oc.SourceError, "built from 8.0.2"):
            oc.verify(self.dir, "8.0.2", self.pin)
        archive = self.dir / self.rec["file"]
        archive.write_bytes(archive.read_bytes() + b"x")
        with self.assertRaisesRegex(oc.SourceError, "does not match"):
            oc.verify(self.dir, "8.0.1", self.pin)

    def test_missing_record_fails(self):
        (self.dir / "occt-source.json").unlink()
        with self.assertRaisesRegex(oc.SourceError, "cannot read"):
            oc.verify(self.dir, "8.0.1", self.pin)


if __name__ == "__main__":
    unittest.main()
