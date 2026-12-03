"""Fetching Refab's OCP wheel for the workers folder (tools/release/ocp_wheel.py, P1-19)."""

from __future__ import annotations

import io
import json
import tempfile
import unittest
from contextlib import redirect_stdout
from pathlib import Path
from unittest import mock

from _support import ROOT

import ocp_wheel

NAME = "refab-ocp-wheel-8.0.1.1-cp313-win_amd64"
WHEEL = "cadquery_ocp_novtk-8.0.1.1.0+refab.1-cp313-cp313-win_amd64.whl"


def art(run_id: int, created: str, branch: str = "main", expired: bool = False, head_repo: int = 7) -> dict:
    return {"name": NAME, "expired": expired, "created_at": created,
            "workflow_run": {"id": run_id, "head_branch": branch, "repository_id": 7, "head_repository_id": head_repo}}


class Pick(unittest.TestCase):
    def test_newest_unexpired_from_main_of_this_repository(self) -> None:
        listing = {"artifacts": [
            art(1, "2026-11-01T00:00:00Z"),
            art(2, "2026-11-20T00:00:00Z"),
            art(3, "2026-11-25T00:00:00Z", expired=True),
            art(4, "2026-11-28T00:00:00Z", branch="pkg/x"),
            art(5, "2026-11-29T00:00:00Z", head_repo=99),
            {**art(6, "2026-11-30T00:00:00Z"), "name": "refab-ocp-wheel-other"},
        ]}
        self.assertEqual(ocp_wheel.pick(listing, NAME)["workflow_run"]["id"], 2)

    def test_none_when_there_is_none(self) -> None:
        self.assertIsNone(ocp_wheel.pick({"artifacts": []}, NAME))
        self.assertIsNone(ocp_wheel.pick({"artifacts": [art(1, "2026-11-01T00:00:00Z", expired=True)]}, NAME))


class TheWorkflowsAgree(unittest.TestCase):
    def test_artifact_name_comes_from_engine_pack_yml(self) -> None:
        self.assertEqual(ocp_wheel.artifact_name(), NAME)

    def test_ci_and_release_fetch_it_before_the_workers_folder(self) -> None:
        workflows = ROOT / ".github" / "workflows"
        ci = (workflows / "ci.yml").read_text(encoding="utf-8")
        release = (workflows / "release.yml").read_text(encoding="utf-8")
        for name, text, before in (("ci.yml", ci, "just workers-package"),
                                   ("release.yml", release, "just tray-installer")):
            with self.subTest(name):
                self.assertIn("tools/release/ocp_wheel.py fetch", text)
                self.assertLess(text.index("tools/release/ocp_wheel.py fetch"), text.index(before))
        # A release requires the wheel; the folder build fails without it too.
        self.assertIn('if [ "$REAL" = "true" ]; then require="--require"; fi', release)
        self.assertIn('--github-env "$GITHUB_ENV" $require', release)
        self.assertIn("REFAB_REQUIRE_OCP_WHEEL", release)
        self.assertNotIn("--require", ci[ci.index("ocp_wheel.py fetch"):][:200])
        # The native licence check on the workers with our wheel blocks.
        engine = (workflows / "engine-pack.yml").read_text(encoding="utf-8")
        step = engine[engine.index("- name: Workers packages with this wheel"):]
        step = step[: step.index("- name: Upload the wheel")]
        self.assertNotIn("continue-on-error", step)
        self.assertIn("check_licenses.py native", step)


class Fetch(unittest.TestCase):
    def fake_gh(self, listing: dict, wheels: list[str]):
        calls = []

        def run(*args: str) -> str:
            calls.append(args)
            if args[0] == "api":
                return json.dumps(listing)
            dest = Path(args[args.index("--dir") + 1])
            for w in wheels:
                (dest / w).write_bytes(b"PK")
            return ""
        return run, calls

    def test_downloads_the_picked_run(self) -> None:
        run, calls = self.fake_gh({"artifacts": [art(42, "2026-11-01T00:00:00Z")]}, [WHEEL])
        with tempfile.TemporaryDirectory() as d:
            wheel = ocp_wheel.fetch(Path(d) / "w", "o/r", NAME, run=run)
            self.assertEqual(wheel.name, WHEEL)
        self.assertEqual(calls[1][:3], ("run", "download", "42"))
        self.assertIn(NAME, calls[1])

    def test_exactly_one_wheel(self) -> None:
        run, _ = self.fake_gh({"artifacts": [art(42, "2026-11-01T00:00:00Z")]}, [WHEEL, "other-1-py3-none-any.whl"])
        with tempfile.TemporaryDirectory() as d, self.assertRaises(ocp_wheel.FetchError):
            ocp_wheel.fetch(Path(d) / "w", "o/r", NAME, run=run)

    def test_none_warns_but_require_fails(self) -> None:
        with tempfile.TemporaryDirectory() as d, mock.patch.object(ocp_wheel, "fetch", return_value=None):
            env = Path(d) / "env"
            out = io.StringIO()
            with redirect_stdout(out):
                self.assertEqual(ocp_wheel.main(["fetch", "--dest", d, "--repo", "o/r", "--github-env", str(env)]), 0)
            self.assertIn("::warning::", out.getvalue())
            self.assertFalse(env.exists())
            out = io.StringIO()
            with redirect_stdout(out):
                self.assertEqual(ocp_wheel.main(["fetch", "--dest", d, "--repo", "o/r", "--require"]), 1)
            self.assertIn("::error::", out.getvalue())

    def test_the_wheel_goes_to_github_env(self) -> None:
        with tempfile.TemporaryDirectory() as d:
            wheel = Path(d) / WHEEL
            env = Path(d) / "env"
            with mock.patch.object(ocp_wheel, "fetch", return_value=wheel), redirect_stdout(io.StringIO()):
                self.assertEqual(ocp_wheel.main(["fetch", "--dest", d, "--repo", "o/r", "--require",
                                                 "--github-env", str(env)]), 0)
            self.assertEqual(env.read_text(encoding="utf-8"), f"REFAB_OCP_WHEEL={wheel}\n")


if __name__ == "__main__":
    unittest.main()
