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
            wheel, run_id = ocp_wheel.fetch(Path(d) / "w", "o/r", NAME, run=run)
            self.assertEqual(wheel.name, WHEEL)
            self.assertEqual(run_id, 42)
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
            with mock.patch.object(ocp_wheel, "fetch", return_value=(wheel, 42)), redirect_stdout(io.StringIO()):
                self.assertEqual(ocp_wheel.main(["fetch", "--dest", d, "--repo", "o/r", "--require",
                                                 "--github-env", str(env)]), 0)
            self.assertEqual(env.read_text(encoding="utf-8"), f"REFAB_OCP_WHEEL={wheel}\n")


class OcctSource(unittest.TestCase):
    """Open CASCADE's exact source comes from the wheel's own run (ADR-0043)."""

    def make_source(self, folder: Path) -> dict:
        import tarfile

        occt_source = ocp_wheel._occt_source()

        folder.mkdir(parents=True, exist_ok=True)
        archive = folder / occt_source.file_name(self.version)
        with tarfile.open(archive, "w:gz") as tar:
            data = b"source"
            info = tarfile.TarInfo("OCCT-V8_0_1/README.txt")
            info.size = len(data)
            tar.addfile(info, io.BytesIO(data))
        record = {"format": occt_source.FORMAT, "version": self.version, "tag": "V8_0_1", "commit": "b" * 40,
                  "repository": occt_source.REPOSITORY, "file": archive.name,
                  "sha256": occt_source.sha256_file(archive), "tar_sha256": occt_source.tar_sha256(archive),
                  "files": 1}
        (folder / occt_source.JSON_NAME).write_text(json.dumps(record), encoding="utf-8")
        return record

    def setUp(self) -> None:
        import ci_artifacts

        self.version = ci_artifacts.workflow_env("OCCT_VERSION")
        self.source_name = ci_artifacts.artifact_name(ocp_wheel.SOURCE_TEMPLATE)

    def fake_gh(self, artifacts: list[dict], pin_ok: bool = True):
        calls = []

        def run(*args: str) -> str:
            calls.append(args)
            if args[0] == "api":
                return json.dumps({"artifacts": artifacts})
            record = self.make_source(Path(args[args.index("--dir") + 1]))
            self.tar = record["tar_sha256"] if pin_ok else "0" * 64
            return ""
        return run, calls

    def source_art(self, run_id: int, created: str) -> dict:
        return {**art(run_id, created), "name": self.source_name}

    def test_artifact_name_comes_from_engine_pack_yml(self) -> None:
        self.assertEqual(self.source_name, f"refab-occt-source-{self.version}")

    def test_taken_from_the_wheels_run_and_checked_against_the_pin(self) -> None:
        # A newer source from another run is not taken: only the wheel's run.
        run, calls = self.fake_gh([self.source_art(41, "2026-11-01T00:00:00Z"),
                                   self.source_art(43, "2026-11-30T00:00:00Z")])
        with tempfile.TemporaryDirectory() as d:
            real = ocp_wheel.ci_artifacts.workflow_env
            with mock.patch.object(ocp_wheel.ci_artifacts, "workflow_env",
                                   side_effect=lambda n, w=ocp_wheel.ENGINE_PACK:
                                   self.tar if n == "OCCT_SRC_TAR_SHA256" else real(n, w)):
                got = ocp_wheel.fetch_source(Path(d) / "s", "o/r", 41, run=run)
            self.assertEqual(got.name, f"occt-{self.version}-source.tar.gz")
        self.assertEqual(calls[1][:3], ("run", "download", "41"))

    def test_none_when_the_run_has_no_source(self) -> None:
        run, _ = self.fake_gh([self.source_art(43, "2026-11-30T00:00:00Z")])
        with tempfile.TemporaryDirectory() as d:
            self.assertIsNone(ocp_wheel.fetch_source(Path(d) / "s", "o/r", 41, run=run))

    def test_a_source_that_does_not_match_the_pin_fails(self) -> None:
        run, _ = self.fake_gh([self.source_art(41, "2026-11-01T00:00:00Z")])
        with tempfile.TemporaryDirectory() as d, self.assertRaises(ocp_wheel.FetchError):
            ocp_wheel.fetch_source(Path(d) / "s", "o/r", 41, run=run)

    def test_a_release_fails_without_the_source(self) -> None:
        with tempfile.TemporaryDirectory() as d:
            wheel = Path(d) / WHEEL
            env = Path(d) / "env"
            with mock.patch.object(ocp_wheel, "fetch", return_value=(wheel, 42)), \
                    mock.patch.object(ocp_wheel, "fetch_source", return_value=None):
                out = io.StringIO()
                with redirect_stdout(out):
                    self.assertEqual(ocp_wheel.main(["fetch", "--dest", d, "--source-dest", d, "--repo", "o/r",
                                                     "--require", "--github-env", str(env)]), 1)
                self.assertIn("::error::", out.getvalue())
                with redirect_stdout(io.StringIO()):
                    self.assertEqual(ocp_wheel.main(["fetch", "--dest", d, "--source-dest", d, "--repo", "o/r",
                                                     "--github-env", str(env)]), 0)
                self.assertEqual(env.read_text(encoding="utf-8"), f"REFAB_OCP_WHEEL={wheel}\n")

    def test_the_source_goes_to_github_env(self) -> None:
        with tempfile.TemporaryDirectory() as d:
            wheel, source = Path(d) / WHEEL, Path(d) / "occt-8.0.1-source.tar.gz"
            env = Path(d) / "env"
            with mock.patch.object(ocp_wheel, "fetch", return_value=(wheel, 42)), \
                    mock.patch.object(ocp_wheel, "fetch_source", return_value=source) as fs, \
                    redirect_stdout(io.StringIO()):
                self.assertEqual(ocp_wheel.main(["fetch", "--dest", d, "--source-dest", d, "--repo", "o/r",
                                                 "--require", "--github-env", str(env)]), 0)
            self.assertEqual(fs.call_args.args[2], 42)
            self.assertEqual(env.read_text(encoding="utf-8"),
                             f"REFAB_OCP_WHEEL={wheel}\nREFAB_OCCT_SOURCE={source}\n")


if __name__ == "__main__":
    unittest.main()
