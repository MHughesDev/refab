"""latest.json, the updater signature and SHA256SUMS."""

from __future__ import annotations

import json
import shutil
import tempfile
import unittest
from pathlib import Path

from _support import FIXTURES, INSTALLER

import manifest
import minisign
import release

REPO = "MHughesDev/refab"
NOTES = "- First test builds.\n- Second line.\n- 3\n- 4\n- 5\n- 6 (not in latest.json)\n"


class ReleaseFolder(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.dir = Path(self._tmp.name)
        for name in (INSTALLER, INSTALLER + ".sig"):
            shutil.copy(FIXTURES / name, self.dir / name)
        (self.dir / "Refab_0.1.0.apk").write_bytes(b"apk stand-in")
        (self.dir / "THIRD-PARTY-NOTICES.txt").write_text("notices\n")
        self.pubkey = (FIXTURES / "updater-test.pub").read_text().strip()

    def tearDown(self) -> None:
        self._tmp.cleanup()

    def build(self) -> dict:
        release.cmd_manifest(self.dir, "0.1.0", REPO, NOTES, "2026-12-03T12:00:00Z")
        manifest.write_sums(self.dir)
        return json.loads((self.dir / "latest.json").read_text())

    def test_latest_json_matches_tauri_format_and_signature_verifies(self) -> None:
        m = self.build()
        # The Tauri updater's static JSON format, exactly.
        self.assertEqual(set(m), {"version", "notes", "pub_date", "platforms"})
        self.assertEqual(m["version"], "0.1.0")
        self.assertEqual(m["pub_date"], "2026-12-03T12:00:00Z")
        self.assertEqual(m["notes"].splitlines(), ["- First test builds.", "- Second line.", "- 3", "- 4", "- 5"])
        self.assertEqual(list(m["platforms"]), ["windows-x86_64"])
        entry = m["platforms"]["windows-x86_64"]
        self.assertEqual(set(entry), {"signature", "url"})
        self.assertEqual(
            entry["url"],
            f"https://github.com/{REPO}/releases/download/v0.1.0/{INSTALLER}",
        )
        self.assertEqual(entry["signature"], (self.dir / (INSTALLER + ".sig")).read_text().strip())
        # The signature, made by the real `tauri signer`, verifies.
        report = manifest.verify_release(self.dir, "0.1.0", self.pubkey, REPO)
        self.assertEqual(len(report), 3)
        self.assertIn("updater signature verifies", report[1])
        sig = minisign.verify_file(self.dir / INSTALLER, entry["signature"], self.pubkey)
        self.assertEqual(sig.algorithm, b"ED")
        self.assertEqual(sig.fields()["file"], INSTALLER)
        self.assertEqual(sig.fields()["version"], "0.1.0")
        # SHA256SUMS lists every other file, in sha256sum's format.
        sums = (self.dir / "SHA256SUMS").read_text().splitlines()
        self.assertEqual(
            [line.split("  ")[1] for line in sums],
            sorted(["Refab_0.1.0.apk", INSTALLER, INSTALLER + ".sig", "THIRD-PARTY-NOTICES.txt", "latest.json"]),
        )

    def test_a_changed_installer_fails(self) -> None:
        self.build()
        with (self.dir / INSTALLER).open("ab") as f:
            f.write(b"!")
        manifest.write_sums(self.dir)  # even with fresh sums
        with self.assertRaisesRegex(manifest.ManifestError, "does not verify"):
            manifest.verify_release(self.dir, "0.1.0", self.pubkey, REPO)

    def test_the_wrong_key_fails(self) -> None:
        self.build()
        other = (FIXTURES / "other-test.pub").read_text().strip()
        with self.assertRaisesRegex(manifest.ManifestError, "made with key"):
            manifest.verify_release(self.dir, "0.1.0", other, REPO)

    def test_a_forged_trusted_comment_fails(self) -> None:
        sig_text = (self.dir / (INSTALLER + ".sig")).read_text()
        import base64

        inner = base64.b64decode(sig_text).decode().replace("version:0.1.0", "version:0.2.0")
        forged = base64.b64encode(inner.encode()).decode()
        with self.assertRaisesRegex(minisign.SignatureError, "trusted comment does not verify"):
            minisign.verify_file(self.dir / INSTALLER, forged, self.pubkey)

    def test_a_signature_for_another_version_fails(self) -> None:
        shutil.copy(FIXTURES / INSTALLER, self.dir / "Refab_0.2.0_x64-setup.exe")
        shutil.copy(FIXTURES / (INSTALLER + ".sig"), self.dir / "Refab_0.2.0_x64-setup.exe.sig")
        for name in (INSTALLER, INSTALLER + ".sig"):
            (self.dir / name).unlink()
        release.cmd_manifest(self.dir, "0.2.0", REPO, NOTES, "2026-12-03T12:00:00Z")
        manifest.write_sums(self.dir)
        with self.assertRaisesRegex(manifest.ManifestError, "names 'Refab_0.1.0_x64-setup.exe'"):
            manifest.verify_release(self.dir, "0.2.0", self.pubkey, REPO)

    def test_sums_must_cover_every_file_and_match(self) -> None:
        self.build()
        (self.dir / "extra.txt").write_text("not summed")
        with self.assertRaisesRegex(manifest.ManifestError, "SHA256SUMS lists"):
            manifest.verify_sums(self.dir)
        (self.dir / "extra.txt").unlink()
        (self.dir / "THIRD-PARTY-NOTICES.txt").write_text("changed\n")
        with self.assertRaisesRegex(manifest.ManifestError, "does not match"):
            manifest.verify_sums(self.dir)

    def test_manifest_signature_must_be_the_installers(self) -> None:
        self.build()
        m = json.loads((self.dir / "latest.json").read_text())
        other = (FIXTURES / (INSTALLER + ".sig")).read_text().strip()
        m["platforms"]["windows-x86_64"]["signature"] = other[:-4] + "AAA="
        (self.dir / "latest.json").write_text(json.dumps(m))
        manifest.write_sums(self.dir)
        with self.assertRaises(manifest.ManifestError):
            manifest.verify_release(self.dir, "0.1.0", self.pubkey, REPO)

    def test_the_url_must_be_this_repository(self) -> None:
        self.build()
        with self.assertRaisesRegex(manifest.ManifestError, "url is"):
            manifest.verify_release(self.dir, "0.1.0", self.pubkey, "someone/fork")


class Shape(unittest.TestCase):
    def good(self) -> dict:
        sig = (FIXTURES / (INSTALLER + ".sig")).read_text().strip()
        return manifest.build("0.1.0", "n", "2026-12-03T12:00:00Z", manifest.installer_url(REPO, "0.1.0"), sig)

    def test_good_manifest_validates(self) -> None:
        manifest.validate(self.good())

    def test_bad_shapes_are_refused(self) -> None:
        cases = {
            "extra key": lambda m: m.update(extra=1),
            "bad version": lambda m: m.update(version="0.1"),
            "bad date": lambda m: m.update(pub_date="yesterday"),
            "other platform": lambda m: m["platforms"].update({"linux-x86_64": {}}),
            "http url": lambda m: m["platforms"]["windows-x86_64"].update(url="http://x/" + INSTALLER),
            "wrong file": lambda m: m["platforms"]["windows-x86_64"].update(url="https://x/Refab_9.9.9_x64-setup.exe"),
            "bad signature": lambda m: m["platforms"]["windows-x86_64"].update(signature="bm90IGEgc2ln"),
            "notes not text": lambda m: m.update(notes=None),
        }
        for name, change in cases.items():
            with self.subTest(name):
                m = self.good()
                change(m)
                with self.assertRaises(manifest.ManifestError):
                    manifest.validate(m)

    def test_repository_must_be_owner_slash_repo(self) -> None:
        with self.assertRaises(manifest.ManifestError):
            manifest.installer_url("https://evil/x", "0.1.0")


class Ed25519(unittest.TestCase):
    def test_rfc8032_test_vector_1(self) -> None:
        # RFC 8032, section 7.1, TEST 1 (empty message).
        pk = bytes.fromhex("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a")
        sig = bytes.fromhex(
            "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e06522490155"
            "5fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b"
        )
        self.assertTrue(minisign.ed25519_verify(pk, b"", sig))
        self.assertFalse(minisign.ed25519_verify(pk, b"x", sig))
        self.assertFalse(minisign.ed25519_verify(pk, b"", sig[:-1] + bytes([sig[-1] ^ 1])))


if __name__ == "__main__":
    unittest.main()
