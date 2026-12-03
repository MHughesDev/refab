"""Fetch Refab's OCP wheel for the workers folder (P1-19, docs/specs/releases.md).

    python ocp_wheel.py fetch --dest target/ocp-wheel [--require] [--github-env FILE]

The wheel is built by .github/workflows/engine-pack.yml (job "OCP wheel") and
kept as that run's artifact `refab-ocp-wheel-<OCP_VERSION>-cp313-win_amd64`
for 30 days. This takes the newest unexpired one from a run on `main` of this
repository, through the `gh` CLI (GH_TOKEN, a token with `actions: read`;
GITHUB_REPOSITORY), unpacks it into --dest and writes
`REFAB_OCP_WHEEL=<wheel>` to --github-env, which package.py reads; package.py
checks the wheel by name and content.

Without one (no successful run yet, or all expired): with --require (a
release) it fails; without, it warns and the workers folder is built without
the CAD worker's packages (package.py says so too). Standard library only.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
ENGINE_PACK = ROOT / ".github" / "workflows" / "engine-pack.yml"
BRANCH = "main"
# engine-pack.yml uploads the wheel under this name, with its OCP_VERSION.
ARTIFACT_TEMPLATE = "refab-ocp-wheel-${{ env.OCP_VERSION }}-cp313-win_amd64"


class FetchError(Exception):
    pass


def artifact_name(workflow: Path = ENGINE_PACK) -> str:
    """The artifact name engine-pack.yml gives the wheel."""
    text = workflow.read_text(encoding="utf-8")
    if f"name: {ARTIFACT_TEMPLATE}" not in text:
        raise FetchError(f"{workflow.name} no longer uploads the wheel as {ARTIFACT_TEMPLATE}")
    m = re.search(r'^\s+OCP_VERSION:\s*"([0-9.]+)"', text, re.M)
    if not m:
        raise FetchError(f"{workflow.name} has no OCP_VERSION")
    return ARTIFACT_TEMPLATE.replace("${{ env.OCP_VERSION }}", m.group(1))


def pick(listing: dict, name: str, branch: str = BRANCH) -> dict | None:
    """The newest unexpired artifact `name` from a run on `branch` of this
    repository itself (not a fork's head), from the REST listing
    GET /repos/{repo}/actions/artifacts?name=..."""
    ok = [
        a for a in listing.get("artifacts", [])
        if a.get("name") == name and not a.get("expired")
        and (run := a.get("workflow_run") or {}).get("head_branch") == branch
        and run.get("repository_id") is not None
        and run.get("head_repository_id") == run.get("repository_id")
    ]
    return max(ok, key=lambda a: a.get("created_at", ""), default=None)


def gh(*args: str) -> str:
    res = subprocess.run(["gh", *args], capture_output=True, text=True)
    if res.returncode != 0:
        raise FetchError(f"gh {' '.join(args[:2])} failed: {res.stderr.strip()}")
    return res.stdout


def fetch(dest: Path, repo: str, name: str, run=gh) -> Path | None:
    """Download the artifact into `dest`; the wheel's path, or None if there is none."""
    listing = json.loads(run("api", f"repos/{repo}/actions/artifacts?name={name}&per_page=100"))
    found = pick(listing, name)
    if found is None:
        return None
    run_id = str(found["workflow_run"]["id"])
    dest.mkdir(parents=True, exist_ok=True)
    run("run", "download", run_id, "--repo", repo, "--name", name, "--dir", str(dest))
    wheels = sorted(dest.glob("*.whl"))
    if len(wheels) != 1:
        raise FetchError(f"{name} from run {run_id} holds {len(wheels)} wheels, not one")
    print(f"ocp-wheel: {wheels[0].name} from engine-pack run {run_id} ({BRANCH})", file=sys.stderr)
    return wheels[0].resolve()


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    sub = ap.add_subparsers(dest="cmd", required=True)
    f = sub.add_parser("fetch", help="download the newest OCP wheel from engine-pack.yml on main")
    f.add_argument("--dest", required=True)
    f.add_argument("--require", action="store_true", help="fail without a wheel (a release)")
    f.add_argument("--github-env", help="append REFAB_OCP_WHEEL=<wheel> to this file ($GITHUB_ENV)")
    f.add_argument("--repo", default=os.environ.get("GITHUB_REPOSITORY", ""))
    args = ap.parse_args(argv)
    try:
        if not args.repo:
            raise FetchError("no repository (--repo or GITHUB_REPOSITORY)")
        name = artifact_name()
        wheel = fetch(Path(args.dest), args.repo, name)
    except FetchError as e:
        print(f"::error::ocp-wheel: {e}")
        return 1
    if wheel is None:
        why = (f"no {name} artifact from a run of engine-pack.yml on {BRANCH} (none yet, or older than 30 days: "
               "run the workflow by hand)")
        if args.require:
            print(f"::error::ocp-wheel: {why}. A release ships the CAD worker, so it needs the wheel.")
            return 1
        print(f"::warning::ocp-wheel: {why}. The workers folder is built WITHOUT the CAD worker's packages "
              "(build123d); a release would fail here.")
        return 0
    if args.github_env:
        with open(args.github_env, "a", encoding="utf-8") as env:
            env.write(f"REFAB_OCP_WHEEL={wheel}\n")
    print(wheel)
    return 0


if __name__ == "__main__":
    sys.exit(main())
