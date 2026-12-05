"""CHANGELOG sections, the release notes, the notices and the AAB signature strip."""

from __future__ import annotations

import tempfile
import unittest
import zipfile
from pathlib import Path

from _support import ROOT

import changelog
import notices
import release

LOG = """# Changelog

Intro.

## Unreleased
- Next thing.

## 0.2.0 (2026-12-24)
- Two.
- Two again.

## 0.1.0
- One.
"""


class Changelog(unittest.TestCase):
    def test_sections(self) -> None:
        self.assertEqual(changelog.section(LOG, "0.2.0"), "- Two.\n- Two again.")
        self.assertEqual(changelog.section(LOG, "0.1.0"), "- One.")
        self.assertEqual(changelog.section(LOG, "Unreleased"), "- Next thing.")
        with self.assertRaisesRegex(changelog.ChangelogError, "no section"):
            changelog.section(LOG, "0.3.0")
        with self.assertRaisesRegex(changelog.ChangelogError, "no section"):
            changelog.section(LOG, "0.2")  # no prefix matches

    def test_roll_moves_unreleased(self) -> None:
        out = changelog.roll(LOG, "0.3.0", "2027-01-01")
        self.assertEqual(changelog.section(out, "0.3.0"), "- Next thing.")
        self.assertNotIn("Next thing", out.split("## 0.3.0")[0])
        self.assertEqual(changelog.section(out, "0.2.0"), "- Two.\n- Two again.")
        self.assertTrue(changelog.has_section(out, "Unreleased"))
        # A version already written by hand is left as it is.
        self.assertEqual(changelog.roll(LOG, "0.2.0", "2027-01-01"), LOG)

    def test_short_notes(self) -> None:
        self.assertEqual(changelog.short_notes("a\n\nb\nc\nd\ne\nf\n"), "a\nb\nc\nd\ne")

    def test_the_repository_changelog_has_an_unreleased_section(self) -> None:
        text = (ROOT / "CHANGELOG.md").read_text(encoding="utf-8")
        self.assertTrue(changelog.has_section(text, changelog.UNRELEASED))

    def test_dry_run_notes_fall_back_to_unreleased(self) -> None:
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            (root / "CHANGELOG.md").write_text(LOG)
            self.assertEqual(release.release_notes(root, "0.9.0", dry_run=True), "- Next thing.")
            self.assertEqual(release.release_notes(root, "0.2.0", dry_run=True), "- Two.\n- Two again.")
            with self.assertRaises(changelog.ChangelogError):
                release.release_notes(root, "0.9.0", dry_run=False)


class Notices(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.tmp = Path(self._tmp.name)

    def tearDown(self) -> None:
        self._tmp.cleanup()

    def crate(self, name: str, licence_text: str | None) -> str:
        d = self.tmp / "registry" / name
        d.mkdir(parents=True)
        (d / "Cargo.toml").write_text("")
        if licence_text is not None:
            (d / "LICENSE-MIT").write_text(licence_text)
        return str(d / "Cargo.toml")

    def metadata(self) -> dict:
        reg = "registry+https://github.com/rust-lang/crates.io-index"
        def pkg(name, source=reg, licence="MIT", text="MIT text"):
            return {
                "id": f"{name}-id", "name": name, "version": "1.0.0", "license": licence,
                "license_file": None, "source": source,
                "manifest_path": self.crate(name, text),
            }
        packages = [
            pkg("refab-bridge", source=None), pkg("refab-api", source=None),
            pkg("refab-gate", source=None),
            pkg("serde"), pkg("tokio", text="MIT text"),
            pkg("build-only"), pkg("dev-only"), pkg("windows-only", licence="MIT OR Apache-2.0", text="Apache text"),
            pkg("no-file", text=None),
        ]
        def dep(name, kind=None):
            return {"pkg": f"{name}-id", "dep_kinds": [{"kind": kind, "target": None}]}
        nodes = [
            {"id": "refab-bridge-id", "deps": [dep("refab-gate"), dep("serde"), dep("build-only", "build"), dep("dev-only", "dev")]},
            {"id": "refab-api-id", "deps": [dep("tokio"), dep("windows-only"), dep("no-file")]},
            {"id": "refab-gate-id", "deps": [dep("serde")]},
        ]
        return {
            "packages": packages,
            "resolve": {"nodes": nodes},
            "workspace_members": ["refab-bridge-id", "refab-api-id", "refab-gate-id"],
        }

    def test_rust_closure_is_normal_dependencies_of_the_shipped_binaries(self) -> None:
        names = sorted(p.name for p in notices.rust_packages(self.metadata()))
        self.assertEqual(names, ["no-file", "serde", "tokio", "windows-only"])

    def test_npm_skips_our_packages_and_build_only_ones(self) -> None:
        d = self.tmp / "node_modules" / "react"
        d.mkdir(parents=True)
        (d / "LICENSE").write_text("React MIT text")
        report = {
            "MIT": [
                {"name": "react", "versions": ["19.3.1"], "paths": [str(d)], "license": "MIT"},
                {"name": "@refab/protocol", "versions": ["0.0.0"], "paths": [], "license": "MIT"},
            ],
            "BlueOak-1.0.0": [{"name": "graceful-fs", "versions": ["4.2.11"], "paths": [], "license": "BlueOak-1.0.0"}],
        }
        skip = notices.build_only_names(ROOT / ".github" / "license-allowlists" / "npm-build-only.txt")
        self.assertIn("graceful-fs", skip)
        pkgs = notices.npm_packages(report, "phone app", skip)
        self.assertEqual([(p.name, p.version, p.texts) for p in pkgs], [("react", "19.3.1", ["React MIT text"])])

    def test_render_lists_every_package_and_each_text_once(self) -> None:
        pkgs = notices.rust_packages(self.metadata())
        text = notices.render("0.1.0", pkgs)
        self.assertIn("Refab 0.1.0: third-party notices", text)
        for line in ("  serde 1.0.0: MIT", "  tokio 1.0.0: MIT", "  windows-only 1.0.0: MIT OR Apache-2.0"):
            self.assertIn(line, text)
        self.assertEqual(text.count("\nMIT text\n"), 1)
        self.assertIn("Used by: serde 1.0.0, tokio 1.0.0", text)
        self.assertIn("no-file 1.0.0 (MIT)", text)
        self.assertIn("NSIS", text)


class StripJarSignature(unittest.TestCase):
    def test_only_the_jar_signature_is_removed(self) -> None:
        with tempfile.TemporaryDirectory() as d:
            src, dst = Path(d) / "in.aab", Path(d) / "out.aab"
            with zipfile.ZipFile(src, "w") as z:
                for name in ("META-INF/MANIFEST.MF", "META-INF/CERT.SF", "META-INF/CERT.RSA",
                             "META-INF/com/android/build/gradle/app-metadata.properties",
                             "BundleConfig.pb", "base/manifest/AndroidManifest.xml"):
                    z.writestr(name, name.encode())
            removed = release.strip_jar_signature(src, dst)
            self.assertEqual(sorted(removed), ["META-INF/CERT.RSA", "META-INF/CERT.SF", "META-INF/MANIFEST.MF"])
            with zipfile.ZipFile(dst) as z:
                self.assertEqual(sorted(z.namelist()), [
                    "BundleConfig.pb", "META-INF/com/android/build/gradle/app-metadata.properties",
                    "base/manifest/AndroidManifest.xml",
                ])
                self.assertEqual(z.read("BundleConfig.pb"), b"BundleConfig.pb")


if __name__ == "__main__":
    unittest.main()
