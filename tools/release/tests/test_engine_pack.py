"""The engine pack as a release file, in latest.json, and a release's required files (ADR-0043)."""

from __future__ import annotations

import io
import json
import shutil
import tempfile
import unittest
import zipfile
from contextlib import redirect_stdout
from pathlib import Path
from unittest import mock

from _support import FIXTURES, INSTALLER

import engine_pack
import manifest
import release

REPO = "MHughesDev/refab"
NOTES = "- notes\n"
ALLOWED = {"aliceVision_cameraInit", "aliceVision_hardwareResources"}


def write_pack(folder: Path, build: str = "refab", problems: list | None = None,
               exes: tuple[str, ...] = ("aliceVision_cameraInit", "aliceVision_hardwareResources")) -> Path:
    (folder / "bin").mkdir(parents=True, exist_ok=True)
    (folder / "licenses" / "cuda").mkdir(parents=True, exist_ok=True)
    (folder / "engine.json").write_text(json.dumps(
        {"name": "alicevision", "version": "3.3.7", "build": build, "programs_dir": "bin", "licences_dir": "licenses"}))
    (folder / "licences.json").write_text(json.dumps({"files": [], "problems": problems or []}))
    for name in exes:
        (folder / "bin" / f"{name}.exe").write_bytes(b"MZ" + name.encode())
    (folder / "bin" / "aliceVision_numerical.dll").write_bytes(b"MZ dll")
    (folder / "licenses" / "cuda" / "EULA.txt").write_text("EULA")
    return folder


class Check(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.tmp = Path(self._tmp.name)

    def tearDown(self) -> None:
        self._tmp.cleanup()

    def test_the_programs_come_from_pack_toml(self) -> None:
        listed = engine_pack.programs()
        self.assertIn("aliceVision_hardwareResources", listed)
        self.assertIn("aliceVision_meshing", listed)

    def test_artifact_name_comes_from_engine_pack_yml(self) -> None:
        self.assertRegex(engine_pack.artifact_name(), r"^refab-engine-pack-alicevision-v\d+\.\d+\.\d+-cuda-\d+\.\d+\.\d+$")

    def test_a_pack_not_built_by_refab_fails(self) -> None:
        pack = write_pack(self.tmp / "p", build="upstream")
        with self.assertRaisesRegex(engine_pack.PackError, "not Refab's build"):
            engine_pack.check(pack, ALLOWED)

    def test_licence_problems_fail(self) -> None:
        pack = write_pack(self.tmp / "p", problems=["GPL in x.dll"])
        with self.assertRaisesRegex(engine_pack.PackError, "licences.json lists 1 problem"):
            engine_pack.check(pack, ALLOWED)

    def test_a_program_the_firewall_list_lacks_fails(self) -> None:
        pack = write_pack(self.tmp / "p", exes=("aliceVision_cameraInit", "netcat"))
        with self.assertRaisesRegex(engine_pack.PackError, r"netcat.exe is not a program"):
            engine_pack.check(pack, ALLOWED)

    def test_the_zip_has_the_files_at_its_top_and_is_reproducible(self) -> None:
        pack = write_pack(self.tmp / "p")
        a = engine_pack.make(pack, "0.1.0", self.tmp / "a", ALLOWED)
        b = engine_pack.make(pack, "0.1.0", self.tmp / "b", ALLOWED)
        self.assertEqual(a, b)
        self.assertEqual(a["file"], "Refab_0.1.0_engine-pack.zip")
        self.assertEqual(a["version"], "3.3.7")
        with zipfile.ZipFile(self.tmp / "a" / a["file"]) as z:
            self.assertIn("engine.json", z.namelist())
            self.assertIn("bin/aliceVision_cameraInit.exe", z.namelist())
            self.assertFalse(any(n.startswith(("p/", "/")) for n in z.namelist()))
        record = json.loads((self.tmp / "a" / engine_pack.JSON_NAME).read_text())
        self.assertEqual(record["size"], (self.tmp / "a" / a["file"]).stat().st_size)
        self.assertEqual(record["sha256"], manifest.sha256(self.tmp / "a" / a["file"]))

    def test_two_gib_or_more_fails(self) -> None:
        pack = write_pack(self.tmp / "p")
        with self.assertRaisesRegex(engine_pack.PackError, "under 2 GiB"):
            engine_pack.make(pack, "0.1.0", self.tmp / "a", ALLOWED, max_size=10)
        self.assertFalse((self.tmp / "a" / "Refab_0.1.0_engine-pack.zip").exists())

    def test_a_release_fails_without_a_pack_and_a_dry_run_warns(self) -> None:
        with mock.patch.object(engine_pack, "fetch", return_value=None):
            with self.assertRaisesRegex(release.ReleaseError, "A release has the engine pack"):
                release.cmd_engine_pack("0.1.0", self.tmp / "o", None, self.tmp / "f", "o/r", True)
            with redirect_stdout(io.StringIO()) as out:
                self.assertIsNone(release.cmd_engine_pack("0.1.0", self.tmp / "o", None, self.tmp / "f", "o/r", False))
            self.assertIn("::warning::", out.getvalue())

    def test_fetch_downloads_the_picked_run(self) -> None:
        name = engine_pack.artifact_name()
        listing = {"artifacts": [{"name": name, "expired": False, "created_at": "2026-12-01T00:00:00Z",
                                  "workflow_run": {"id": 9, "head_branch": "main", "repository_id": 7,
                                                   "head_repository_id": 7}}]}
        calls = []

        def run(*args: str) -> str:
            calls.append(args)
            if args[0] == "api":
                return json.dumps(listing)
            write_pack(Path(args[args.index("--dir") + 1]))
            return ""
        folder, run_id = engine_pack.fetch(self.tmp / "f", "o/r", run=run)
        self.assertEqual(run_id, 9)
        self.assertTrue((folder / "engine.json").is_file())
        self.assertEqual(calls[1][:3], ("run", "download", "9"))

    def test_github_output_gets_file_size_and_sha256(self) -> None:
        pack = write_pack(self.tmp / "p")
        out = self.tmp / "gh-out"
        with mock.patch.object(engine_pack, "programs", return_value=ALLOWED), redirect_stdout(io.StringIO()):
            self.assertEqual(release.main(["engine-pack", "--version", "0.1.0", "--out", str(self.tmp / "o"),
                                           "--pack", str(pack), "--github-output", str(out)]), 0)
        lines = dict(line.split("=", 1) for line in out.read_text().splitlines())
        self.assertEqual(lines["file"], "Refab_0.1.0_engine-pack.zip")
        self.assertEqual(int(lines["size"]), (self.tmp / "o" / lines["file"]).stat().st_size)
        self.assertRegex(lines["sha256"], r"^[0-9a-f]{64}$")


class InTheRelease(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.dir = Path(self._tmp.name) / "dist"
        self.dir.mkdir()
        for name in (INSTALLER, INSTALLER + ".sig"):
            shutil.copy(FIXTURES / name, self.dir / name)
        self.pubkey = (FIXTURES / "updater-test.pub").read_text().strip()
        pack = write_pack(Path(self._tmp.name) / "pack")
        self.packed = Path(self._tmp.name) / "packed"
        self.record = engine_pack.make(pack, "0.1.0", self.packed, ALLOWED)
        shutil.copy(self.packed / self.record["file"], self.dir / self.record["file"])
        (self.dir / "occt-8.0.1-source.tar.gz").write_bytes(b"source stand-in")

    def tearDown(self) -> None:
        self._tmp.cleanup()

    def build(self, with_pack: bool = True) -> dict:
        release.cmd_manifest(self.dir, "0.1.0", REPO, NOTES, "2026-12-03T12:00:00Z",
                             self.packed / engine_pack.JSON_NAME if with_pack else None)
        manifest.write_sums(self.dir)
        return json.loads((self.dir / "latest.json").read_text())

    def test_latest_json_names_the_pack_and_verifies(self) -> None:
        m = self.build()
        self.assertEqual(m["engine_pack"], {
            "file": "Refab_0.1.0_engine-pack.zip",
            "url": f"https://github.com/{REPO}/releases/download/v0.1.0/Refab_0.1.0_engine-pack.zip",
            "size": self.record["size"], "sha256": self.record["sha256"], "version": "3.3.7"})
        report = manifest.verify_release(self.dir, "0.1.0", self.pubkey, REPO, release=True)
        self.assertTrue(any("matches latest.json's engine_pack" in line for line in report))
        self.assertTrue(any("occt-8.0.1-source.tar.gz" in line for line in report))

    def test_a_changed_pack_fails(self) -> None:
        self.build()
        with (self.dir / self.record["file"]).open("ab") as f:
            f.write(b"!")
        manifest.write_sums(self.dir)
        with self.assertRaisesRegex(manifest.ManifestError, "does not match latest.json's engine_pack"):
            manifest.verify_release(self.dir, "0.1.0", self.pubkey, REPO)

    def test_a_pack_without_its_entry_fails(self) -> None:
        self.build(with_pack=False)
        with self.assertRaisesRegex(manifest.ManifestError, "no engine_pack"):
            manifest.verify_release(self.dir, "0.1.0", self.pubkey, REPO)

    def test_a_release_without_the_pack_or_the_source_fails(self) -> None:
        (self.dir / self.record["file"]).unlink()
        self.build(with_pack=False)
        manifest.verify_release(self.dir, "0.1.0", self.pubkey, REPO)  # a dry run may lack it
        with self.assertRaisesRegex(manifest.ManifestError, "a release has the engine pack"):
            manifest.verify_release(self.dir, "0.1.0", self.pubkey, REPO, release=True)
        shutil.copy(self.packed / self.record["file"], self.dir / self.record["file"])
        (self.dir / "occt-8.0.1-source.tar.gz").unlink()
        self.build()
        with self.assertRaisesRegex(manifest.ManifestError, "occt-<version>-source.tar.gz"):
            manifest.verify_release(self.dir, "0.1.0", self.pubkey, REPO, release=True)

    def test_bad_engine_pack_entries_are_refused(self) -> None:
        good = self.build()
        cases = {
            "extra key": lambda p: p.update(extra=1),
            "other file": lambda p: p.update(file="Refab_9.9.9_engine-pack.zip"),
            "http": lambda p: p.update(url=p["url"].replace("https", "http")),
            "size": lambda p: p.update(size=0),
            "sha256": lambda p: p.update(sha256="xyz"),
            "version": lambda p: p.update(version="latest"),
        }
        for name, change in cases.items():
            with self.subTest(name):
                m = json.loads(json.dumps(good))
                change(m["engine_pack"])
                with self.assertRaises(manifest.ManifestError):
                    manifest.validate(m)


if __name__ == "__main__":
    unittest.main()
