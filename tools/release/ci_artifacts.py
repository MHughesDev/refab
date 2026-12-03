"""Artifacts of .github/workflows/engine-pack.yml, for the release (docs/specs/releases.md).

engine-pack.yml builds Refab's OCP wheel, Open CASCADE's source (both in the
job "OCP wheel") and the photogrammetry engine pack (job "Engine pack"), and
keeps each as an artifact for 30 days. The release takes the newest unexpired
one from a run on `main` of this repository (never a fork's head), through the
`gh` CLI with the job's token (GH_TOKEN, `actions: read`; GITHUB_REPOSITORY).
ocp_wheel.py and engine_pack.py use this. Standard library only.
"""

from __future__ import annotations

import json
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
ENGINE_PACK = ROOT / ".github" / "workflows" / "engine-pack.yml"
BRANCH = "main"


class FetchError(Exception):
    pass


def workflow_env(name: str, workflow: Path = ENGINE_PACK) -> str:
    """A pinned value of engine-pack.yml's top-level `env`."""
    m = re.search(rf'^\s+{re.escape(name)}:\s*"([^"]+)"', workflow.read_text(encoding="utf-8"), re.M)
    if not m:
        raise FetchError(f"{workflow.name} has no {name}")
    return m.group(1)


def artifact_name(template: str, workflow: Path = ENGINE_PACK) -> str:
    """The artifact name engine-pack.yml uploads under `template` (its `name:`
    line, with `${{ env.X }}` filled in from the workflow's env)."""
    if f"name: {template}" not in workflow.read_text(encoding="utf-8"):
        raise FetchError(f"{workflow.name} no longer uploads an artifact named {template}")
    return re.sub(r"\$\{\{ env\.([A-Z_]+) \}\}", lambda m: workflow_env(m.group(1), workflow), template)


def pick(listing: dict, name: str, branch: str = BRANCH, run_id: int | None = None) -> dict | None:
    """The newest unexpired artifact `name` from a run on `branch` of this
    repository itself (not a fork's head), from the REST listing
    GET /repos/{repo}/actions/artifacts?name=...; only from `run_id` if given."""
    ok = [
        a for a in listing.get("artifacts", [])
        if a.get("name") == name and not a.get("expired")
        and (run := a.get("workflow_run") or {}).get("head_branch") == branch
        and run.get("repository_id") is not None
        and run.get("head_repository_id") == run.get("repository_id")
        and (run_id is None or run.get("id") == run_id)
    ]
    return max(ok, key=lambda a: a.get("created_at", ""), default=None)


def gh(*args: str) -> str:
    res = subprocess.run(["gh", *args], capture_output=True, text=True, encoding="utf-8")
    if res.returncode != 0:
        raise FetchError(f"gh {' '.join(args[:2])} failed: {res.stderr.strip()}")
    return res.stdout


def find(repo: str, name: str, run=gh, run_id: int | None = None) -> dict | None:
    """The artifact to take (see `pick`), or None."""
    listing = json.loads(run("api", f"repos/{repo}/actions/artifacts?name={name}&per_page=100"))
    return pick(listing, name, run_id=run_id)


def download(found: dict, dest: Path, repo: str, run=gh) -> int:
    """Download `found` (from `find`) into `dest`; returns its run's ID."""
    run_id = int(found["workflow_run"]["id"])
    dest.mkdir(parents=True, exist_ok=True)
    run("run", "download", str(run_id), "--repo", repo, "--name", found["name"], "--dir", str(dest))
    return run_id
