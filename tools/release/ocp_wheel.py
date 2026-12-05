"""Fetch Refab's OCP wheel for the workers folder, and Open CASCADE's source
(P1-19, ADR-0043, docs/specs/releases.md).

    python ocp_wheel.py fetch --dest target/ocp-wheel [--source-dest DIR] [--require] [--github-env FILE]

The wheel is built by .github/workflows/engine-pack.yml (job "OCP wheel") and
kept as that run's artifact `refab-ocp-wheel-<OCP_VERSION>-cp313-win_amd64`
for 30 days. This takes the newest unexpired one from a run on `main` of this
repository (ci_artifacts.py), unpacks it into --dest and writes
`REFAB_OCP_WHEEL=<wheel>` to --github-env, which package.py reads; package.py
checks the wheel by name and content.

With --source-dest (the release), it also takes Open CASCADE's exact source
from the same run (`refab-occt-source-<OCCT_VERSION>`, made by
tools/ocp-wheel/occt_source.py), checks it against the version and the tar's
SHA-256 pinned in engine-pack.yml, and writes `REFAB_OCCT_SOURCE=<file>`.

Without one (no successful run yet, or all expired): with --require (a
release) it fails; without, it warns and the workers folder is built without
the CAD worker's packages (package.py says so too). Standard library only.
"""

from __future__ import annotations

import argparse
import os
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import ci_artifacts  # noqa: E402
from ci_artifacts import BRANCH, FetchError, gh, pick  # noqa: E402,F401

ROOT = ci_artifacts.ROOT
ENGINE_PACK = ci_artifacts.ENGINE_PACK
# engine-pack.yml uploads the wheel and the source under these names.
ARTIFACT_TEMPLATE = "refab-ocp-wheel-${{ env.OCP_VERSION }}-cp313-win_amd64"
SOURCE_TEMPLATE = "refab-occt-source-${{ env.OCCT_VERSION }}"


def artifact_name(workflow: Path = ENGINE_PACK) -> str:
    """The artifact name engine-pack.yml gives the wheel."""
    return ci_artifacts.artifact_name(ARTIFACT_TEMPLATE, workflow)


def fetch(dest: Path, repo: str, name: str, run=gh) -> tuple[Path, int] | None:
    """Download the wheel into `dest`: (its path, the run's ID), or None if there is none."""
    found = ci_artifacts.find(repo, name, run)
    if found is None:
        return None
    run_id = ci_artifacts.download(found, dest, repo, run)
    wheels = sorted(dest.glob("*.whl"))
    if len(wheels) != 1:
        raise FetchError(f"{name} from run {run_id} holds {len(wheels)} wheels, not one")
    print(f"ocp-wheel: {wheels[0].name} from engine-pack run {run_id} ({BRANCH})", file=sys.stderr)
    return wheels[0].resolve(), run_id


def _occt_source():
    path = str(ROOT / "tools" / "ocp-wheel")
    if path not in sys.path:
        sys.path.insert(0, path)
    import occt_source  # noqa: PLC0415

    return occt_source


def fetch_source(dest: Path, repo: str, run_id: int, run=gh, workflow: Path = ENGINE_PACK) -> Path | None:
    """Open CASCADE's source from the wheel's run, checked; its file, or None."""
    occt_source = _occt_source()
    name = ci_artifacts.artifact_name(SOURCE_TEMPLATE, workflow)
    found = ci_artifacts.find(repo, name, run, run_id=run_id)
    if found is None:
        return None
    ci_artifacts.download(found, dest, repo, run)
    version = ci_artifacts.workflow_env("OCCT_VERSION", workflow)
    try:
        record = occt_source.verify(dest, version, ci_artifacts.workflow_env("OCCT_SRC_TAR_SHA256", workflow))
    except occt_source.SourceError as e:
        raise FetchError(f"{name} from run {run_id}: {e}") from None
    print(f"ocp-wheel: {record['file']} (OCCT {version}, commit {record['commit']}) from run {run_id}", file=sys.stderr)
    return (dest / record["file"]).resolve()


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    sub = ap.add_subparsers(dest="cmd", required=True)
    f = sub.add_parser("fetch", help="download the newest OCP wheel from engine-pack.yml on main")
    f.add_argument("--dest", required=True)
    f.add_argument("--source-dest", help="also take Open CASCADE's source from the same run, into this folder")
    f.add_argument("--require", action="store_true", help="fail without a wheel (and source) (a release)")
    f.add_argument("--github-env", help="append REFAB_OCP_WHEEL=<wheel> (and REFAB_OCCT_SOURCE=<file>) to this file")
    f.add_argument("--repo", default=os.environ.get("GITHUB_REPOSITORY", ""))
    args = ap.parse_args(argv)
    try:
        if not args.repo:
            raise FetchError("no repository (--repo or GITHUB_REPOSITORY)")
        name = artifact_name()
        got = fetch(Path(args.dest), args.repo, name)
        source = None
        if got is not None and args.source_dest:
            source = fetch_source(Path(args.source_dest), args.repo, got[1])
    except FetchError as e:
        print(f"::error::ocp-wheel: {e}")
        return 1
    if got is None:
        why = (f"no {name} artifact from a run of engine-pack.yml on {BRANCH} (none yet, or older than 30 days: "
               "run the workflow by hand)")
        if args.require:
            print(f"::error::ocp-wheel: {why}. A release ships the CAD worker, so it needs the wheel.")
            return 1
        print(f"::warning::ocp-wheel: {why}. The workers folder is built WITHOUT the CAD worker's packages "
              "(build123d); a release would fail here.")
        return 0
    wheel, run_id = got
    if args.source_dest and source is None:
        why = f"engine-pack run {run_id} has no Open CASCADE source artifact (a run from before ADR-0043)"
        if args.require:
            print(f"::error::ocp-wheel: {why}. A release publishes Open CASCADE's exact source: run engine-pack.yml on main.")
            return 1
        print(f"::warning::ocp-wheel: {why}. This build has no occt-*-source.tar.gz; a release would fail here.")
    if args.github_env:
        with open(args.github_env, "a", encoding="utf-8") as env:
            env.write(f"REFAB_OCP_WHEEL={wheel}\n")
            if source is not None:
                env.write(f"REFAB_OCCT_SOURCE={source}\n")
    print(wheel)
    return 0


if __name__ == "__main__":
    sys.exit(main())
