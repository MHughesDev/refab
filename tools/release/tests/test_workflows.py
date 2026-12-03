"""The workflows: pinned actions, minimal permissions, no secret in a script,
draft releases only, and dry runs that release nothing (docs/specs/releases.md)."""

from __future__ import annotations

import re
import unittest

from _support import ROOT

import workflow_lint as lint

WORKFLOWS = ROOT / ".github" / "workflows"
RELEASE = (WORKFLOWS / "release.yml").read_text(encoding="utf-8")
CI = (WORKFLOWS / "ci.yml").read_text(encoding="utf-8")

GOOD = """name: X
on: push
permissions: {}
jobs:
  build:
    runs-on: ubuntu-latest
    permissions:
      contents: read
    steps:
      - uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1 # v7.0.1
      - name: Use a key
        env:
          KEY: ${{ secrets.TAURI_SIGNING_PRIVATE_KEY }}
        run: |
          python3 -c 'import secrets; print(secrets.token_hex(4))'
  release:
    runs-on: ubuntu-latest
    permissions:
      contents: write
    steps:
      - run: gh release create v1 --draft dist/*
"""


def job(text: str, name: str) -> str:
    for j in lint.jobs(text):
        if j.name == name:
            return "\n".join(line for _, line in j.lines)
    raise AssertionError(f"no job {name}")


class TheRepositoryWorkflows(unittest.TestCase):
    def test_every_action_pinned_to_full_sha(self) -> None:
        for path in sorted(WORKFLOWS.glob("*.y*ml")):
            with self.subTest(path.name):
                self.assertEqual(lint.check_pins(path.name, path.read_text(encoding="utf-8")), [])
        # And the check finds every `uses:` there is.
        uses = len(re.findall(r"^\s*(?:-\s+)?uses:", RELEASE, re.M))
        self.assertGreaterEqual(uses, 20)

    def test_job_permissions_minimal(self) -> None:
        self.assertEqual(lint.check_permissions("release.yml", RELEASE), [])
        self.assertEqual(lint.check_permissions("ci.yml", CI), [])
        self.assertEqual(lint.top_permissions(RELEASE), {})
        perms = {j.name: lint._permissions_block(j.lines, 4) for j in lint.jobs(RELEASE)}
        self.assertEqual(perms["release"], {"contents": "write"})
        self.assertEqual(perms["attest"], {"contents": "read", "id-token": "write", "attestations": "write"})
        # ci and windows also read the OCP wheel artifact (P1-19).
        for name in ("ci", "windows"):
            self.assertEqual(perms[name], {"contents": "read", "actions": "read"}, name)
        for name, p in perms.items():
            if name not in ("release", "attest", "ci", "windows"):
                self.assertEqual(p, {"contents": "read"}, name)
        ci = {j.name: lint._permissions_block(j.lines, 4) for j in lint.jobs(CI)}
        self.assertEqual(ci["bridge-windows"], {"contents": "read", "actions": "read"})
        self.assertEqual([n for n, p in ci.items() if p and "actions" in p], ["bridge-windows"])

    def test_no_secret_echoed_or_in_a_script(self) -> None:
        self.assertEqual(lint.check_secrets("release.yml", RELEASE), [])
        self.assertEqual(lint.check_secrets("ci.yml", CI), [])
        # Generated throwaway passwords are masked before use.
        for name in ("windows", "android"):
            body = job(RELEASE, name)
            self.assertIn("token_urlsafe", body, name)
            self.assertIn('echo "::add-mask::', body, name)
        # No step prints a key variable (decoding the keystore into a file is
        # the one place one goes through printf, into a pipe).
        for line in RELEASE.splitlines():
            if re.search(r"\b(echo|printf)\b", line) and "| base64 -d > " not in line:
                self.assertNotRegex(line, r"\$\{?(RELEASE_KEY|KEYSTORE_BASE64|PLAY_SERVICE_ACCOUNT_JSON|TAURI_SIGNING_PRIVATE_KEY)\b(?!_PATH)",
                                    line)
        self.assertNotIn("set -x", RELEASE)

    def test_dry_runs_get_no_real_secret(self) -> None:
        """Outside the check job's presence tests, a secret is read only on a release."""
        for j in lint.jobs(RELEASE):
            for no, line in j.lines:
                if "secrets." not in line or "token_urlsafe" in line:
                    continue
                with self.subTest(job=j.name, line=no):
                    if j.name == "check":
                        self.assertRegex(line, r"\$\{\{ secrets\.[A-Z_]+ != '' \}\}")
                    elif j.name == "play":
                        pass  # runs only after the draft release (below)
                    else:
                        self.assertIn("needs.check.outputs.real == 'true' && secrets.", line)

    def test_release_is_draft_only_and_dry_runs_release_nothing(self) -> None:
        self.assertEqual(lint.check_draft("release.yml", RELEASE), [])
        real = "needs.check.outputs.real == 'true'"
        heads = {j.name: "\n".join(line for _, line in j.lines[:6]) for j in lint.jobs(RELEASE)}
        for name in ("ci", "attest", "release"):
            self.assertIn(real, heads[name], name)
        self.assertIn("needs.release.result == 'success'", heads["play"])
        self.assertIn("needs.android.outputs.signed == 'true'", heads["play"])
        self.assertIn("needs.check.outputs.has_play == 'true'", heads["play"])
        self.assertIn("uses: ./.github/workflows/ci.yml", job(RELEASE, "ci"))
        # A release without the updater key fails in the check job.
        self.assertIn("TAURI_SIGNING_PRIVATE_KEY is not set", job(RELEASE, "check"))

    def test_the_notices_cover_the_workers_folder_the_windows_build_ships(self) -> None:
        windows, notices_job = job(RELEASE, "windows"), job(RELEASE, "notices")
        # Read on Windows from the folder that went into the installer, after it.
        self.assertLess(windows.index("just tray-installer"), windows.index("release.py workers-notices"))
        self.assertIn("--workers target/workers", windows)
        self.assertIn('if [ "$REAL" = "true" ]; then require="--require-ocp"; fi', windows)
        self.assertIn("name: release-workers-notices", windows)
        self.assertIn("needs: [check, windows]", notices_job)
        self.assertIn("name: release-workers-notices", notices_job)
        self.assertIn("--workers-notices in/workers/workers-notices.json", notices_job)

    def test_ci_is_reusable(self) -> None:
        self.assertRegex(CI, r"(?m)^  workflow_call:")

    def test_the_full_check_passes(self) -> None:
        self.assertEqual(lint.check(WORKFLOWS), [])


class TheChecksCatch(unittest.TestCase):
    def test_a_good_sample_passes(self) -> None:
        self.assertEqual(lint.check_pins("x.yml", GOOD), [])
        self.assertEqual(lint.check_secrets("x.yml", GOOD), [])
        self.assertEqual(lint.check_permissions("release.yml", GOOD), [])
        self.assertEqual(lint.check_draft("release.yml", GOOD), [])

    def test_unpinned_actions(self) -> None:
        for ref in ("actions/checkout@v7", "actions/checkout@main", "actions/checkout@3d3c42e",
                    "docker://alpine:3", "actions/checkout"):
            with self.subTest(ref):
                bad = GOOD.replace("actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1", ref)
                self.assertEqual(len(lint.check_pins("x.yml", bad)), 1)

    def test_wider_permissions(self) -> None:
        cases = {
            "write in a build job": GOOD.replace("      contents: read", "      contents: write"),
            "write-all": GOOD.replace("    permissions:\n      contents: read", "    permissions: write-all"),
            "top level read": GOOD.replace("permissions: {}", "permissions:\n  contents: read"),
            "id-token outside attest": GOOD.replace("      contents: read", "      contents: read\n      id-token: write"),
            "actions read": GOOD.replace("      contents: read", "      contents: read\n      actions: read"),
            "actions write in windows": GOOD.replace("  build:", "  windows:").replace(
                "      contents: read", "      contents: read\n      actions: write"),
            "no job permissions": GOOD.replace("    permissions:\n      contents: read\n", ""),
        }
        for name, bad in cases.items():
            with self.subTest(name):
                self.assertNotEqual(lint.check_permissions("release.yml", bad), [])

    def test_a_secret_in_a_script(self) -> None:
        bad = GOOD.replace("python3 -c", 'echo "${{ secrets.TAURI_SIGNING_PRIVATE_KEY }}"; python3 -c')
        self.assertEqual(len(lint.check_secrets("x.yml", bad)), 1)
        bad = GOOD.replace("TAURI_SIGNING_PRIVATE_KEY }}", "SOMETHING_ELSE }}")
        self.assertEqual(lint.check_secrets("x.yml", bad), ["x.yml:13: unknown secret SOMETHING_ELSE"])
        bad = GOOD.replace("secrets.TAURI_SIGNING_PRIVATE_KEY", "toJSON(secrets)")
        self.assertNotEqual(lint.check_secrets("x.yml", bad), [])

    def test_publishing_or_prerelease(self) -> None:
        for bad in (
            GOOD.replace(" --draft", ""),
            GOOD.replace("--draft", "--draft --prerelease"),
            GOOD + "      - run: gh release edit v1 --draft=false\n",
            GOOD.replace("gh release create v1 --draft dist/*", "echo nothing"),
        ):
            self.assertNotEqual(lint.check_draft("release.yml", bad), [])


if __name__ == "__main__":
    unittest.main()
