"""Static checks on .github/workflows/*.yml (docs/specs/releases.md).

- Every action in every workflow is pinned to a full commit SHA (local `./`
  workflows aside). The other checks cover ci.yml and release.yml.
- Permissions are minimal: `release.yml` starts from `permissions: {}`, every
  job in it declares its own, `contents: write` only in the `release` job,
  `id-token: write` and `attestations: write` only in the `attest` job, and no
  other scope anywhere, except `actions: read` for the jobs that fetch
  engine-pack.yml's artifacts (EXTRA_READ_ALLOWED). No job in any workflow asks for
  more than read, except those.
- No secret is written into a `run` script: secrets reach steps only through
  `env`.
- The GitHub release is created as a draft, never a pre-release, and never
  published by the workflow.

The workflows are read as text by indentation (two spaces per level, as
written here), so the check needs nothing outside the standard library.
"""

from __future__ import annotations

import re
from dataclasses import dataclass
from pathlib import Path

PINNED = re.compile(r"^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+(/[A-Za-z0-9_./-]+)?@[0-9a-f]{40}$")
RELEASE_WORKFLOW = "release.yml"

# Scope -> jobs of release.yml allowed to hold it with `write`.
WRITE_ALLOWED = {
    "contents": {"release"},
    "id-token": {"attest"},
    "attestations": {"attest"},
}
# (workflow, job) -> the read scopes beyond `contents` it may hold. `actions:
# read` lets the jobs that build the workers folder fetch Refab's OCP wheel,
# an artifact of engine-pack.yml (tools/release/ocp_wheel.py, P1-19); release.yml's
# `ci` job passes it on to ci.yml, which it calls.
EXTRA_READ_ALLOWED = {
    ("ci.yml", "bridge-windows"): {"actions"},
    (RELEASE_WORKFLOW, "ci"): {"actions"},
    (RELEASE_WORKFLOW, "windows"): {"actions"},
    (RELEASE_WORKFLOW, "engine-pack"): {"actions"},
}
KNOWN_SECRETS = {
    "TAURI_SIGNING_PRIVATE_KEY",
    "TAURI_SIGNING_PRIVATE_KEY_PASSWORD",
    "ANDROID_KEYSTORE_BASE64",
    "ANDROID_KEYSTORE_PASSWORD",
    "ANDROID_KEY_ALIAS",
    "ANDROID_KEY_PASSWORD",
    "PLAY_SERVICE_ACCOUNT_JSON",
}


@dataclass
class Job:
    name: str
    lines: list[tuple[int, str]]  # (line number, text)


def _indent(line: str) -> int:
    return len(line) - len(line.lstrip(" "))


def _strip_comment(line: str) -> str:
    # Good enough for workflow lines: a ' #' outside quotes starts a comment.
    out, quote = [], None
    for i, ch in enumerate(line):
        if quote:
            if ch == quote:
                quote = None
        elif ch in "'\"":
            quote = ch
        elif ch == "#" and (i == 0 or line[i - 1] in " \t"):
            break
        out.append(ch)
    return "".join(out).rstrip()


def jobs(text: str) -> list[Job]:
    lines = text.splitlines()
    out: list[Job] = []
    in_jobs = False
    current: Job | None = None
    for no, raw in enumerate(lines, 1):
        line = _strip_comment(raw)
        if not line.strip():
            if current:
                current.lines.append((no, raw))
            continue
        ind = _indent(line)
        if ind == 0:
            in_jobs = line == "jobs:"
            current = None
            continue
        if in_jobs and ind == 2 and re.fullmatch(r"  [A-Za-z0-9_-]+:", line):
            current = Job(line.strip()[:-1], [])
            out.append(current)
            continue
        if current:
            current.lines.append((no, raw))
    return out


def _permissions_block(lines: list[tuple[int, str]], key_indent: int) -> dict[str, str] | None:
    """The permissions mapping at `key_indent` in `lines`, or None if absent."""
    for i, (_, raw) in enumerate(lines):
        line = _strip_comment(raw)
        if _indent(line) == key_indent and line.strip().startswith("permissions:"):
            value = line.split(":", 1)[1].strip()
            if value in ("{}",):
                return {}
            if value in ("read-all", "write-all"):
                return {"*": value.split("-")[0]}
            if value.startswith("{"):
                inner = value.strip("{} ")
                return {
                    k.strip(): v.strip()
                    for k, v in (p.split(":", 1) for p in inner.split(",") if p.strip())
                }
            if value:
                return {"?": value}
            out: dict[str, str] = {}
            for _, nxt in lines[i + 1:]:
                n = _strip_comment(nxt)
                if not n.strip():
                    continue
                if _indent(n) <= key_indent:
                    break
                k, _, v = n.strip().partition(":")
                out[k.strip()] = v.strip()
            return out
    return None


def top_permissions(text: str) -> dict[str, str] | None:
    top = [(i, line) for i, line in enumerate(text.splitlines(), 1)]
    return _permissions_block(top, 0)


def check_pins(name: str, text: str) -> list[str]:
    problems = []
    for no, raw in enumerate(text.splitlines(), 1):
        m = re.match(r"^\s*(?:-\s+)?uses:\s*(\S+)", _strip_comment(raw))
        if not m:
            continue
        ref = m.group(1).strip("'\"")
        if ref.startswith("./"):
            continue
        if not PINNED.match(ref):
            problems.append(f"{name}:{no}: action not pinned to a full commit SHA: {ref}")
    return problems


def check_permissions(name: str, text: str) -> list[str]:
    problems = []
    is_release = name == RELEASE_WORKFLOW
    top = top_permissions(text)
    if is_release:
        if top != {}:
            problems.append(f"{name}: top-level permissions must be {{}}, found {top}")
    elif top is None:
        problems.append(f"{name}: no top-level permissions")
    else:
        for scope, level in top.items():
            if level != "read" or scope in ("*", "?"):
                problems.append(f"{name}: top-level {scope}: {level} (only read)")
    for job in jobs(text):
        perms = _permissions_block(job.lines, 4)
        if perms is None:
            if is_release:
                problems.append(f"{name}: job {job.name} declares no permissions")
            continue
        for scope, level in perms.items():
            if scope in ("*", "?"):
                problems.append(f"{name}: job {job.name}: permissions {level!r} are not minimal")
            elif level == "write":
                if not (is_release and job.name in WRITE_ALLOWED.get(scope, set())):
                    problems.append(f"{name}: job {job.name} must not have {scope}: write")
            elif level not in ("read", "none"):
                problems.append(f"{name}: job {job.name}: {scope}: {level}")
            elif level == "read" and scope != "contents" and scope not in EXTRA_READ_ALLOWED.get((name, job.name), ()):
                problems.append(f"{name}: job {job.name}: {scope}: read is not needed")
    return problems


def run_scripts(text: str) -> list[tuple[int, str]]:
    """(line number, text) of every line of every `run:` script."""
    out: list[tuple[int, str]] = []
    lines = text.splitlines()
    i = 0
    while i < len(lines):
        line = _strip_comment(lines[i])
        m = re.match(r"^(\s*)(?:-\s+)?run:\s*(.*)$", line)
        if m:
            key_indent = len(m.group(1))
            value = m.group(2)
            if value and value[0] not in "|>":
                out.append((i + 1, value))
            else:
                j = i + 1
                while j < len(lines) and (not lines[j].strip() or _indent(lines[j]) > key_indent):
                    out.append((j + 1, lines[j]))
                    j += 1
                i = j
                continue
        i += 1
    return out


def _secrets_in(line: str) -> list[str]:
    names = []
    for expr in re.findall(r"\$\{\{(.*?)\}\}", line):
        names += re.findall(r"\bsecrets\.([A-Za-z0-9_]+)", expr)
        if re.search(r"\bsecrets\s*\[", expr) or re.search(r"\btoJSON\(\s*secrets\s*\)", expr):
            names.append("<any>")
    return names


def check_secrets(name: str, text: str) -> list[str]:
    problems = []
    for no, line in run_scripts(text):
        if _secrets_in(line):
            problems.append(f"{name}:{no}: a secret inside a run script; pass it through env")
    for no, raw in enumerate(text.splitlines(), 1):
        for secret in _secrets_in(raw):
            if secret not in KNOWN_SECRETS and secret != "GITHUB_TOKEN":
                problems.append(f"{name}:{no}: unknown secret {secret}")
    return problems


def check_draft(name: str, text: str) -> list[str]:
    problems = []
    scripts = run_scripts(text)
    joined = "\n".join(line for _, line in scripts)
    if re.search(r"--prerelease|prerelease\s*[:=]\s*true", text):
        problems.append(f"{name}: never mark a pre-release")
    if re.search(r"draft\s*[:=]\s*false|--draft=false|gh release edit|/releases/[^\s]*\s.*PATCH", text):
        problems.append(f"{name}: the workflow must never publish a release")
    creates = [line for line in joined.splitlines() if "gh release create" in line]
    for line in creates:
        if "--draft" not in line:
            problems.append(f"{name}: gh release create without --draft")
    if name == RELEASE_WORKFLOW and not creates:
        problems.append(f"{name}: no gh release create")
    return problems


# The workflows this package owns get every check; any other workflow (each
# has its own package) gets the pin check, which holds for all of them.
FULLY_CHECKED = ("ci.yml", RELEASE_WORKFLOW)


def check(directory: Path) -> list[str]:
    problems: list[str] = []
    files = sorted(directory.glob("*.yml")) + sorted(directory.glob("*.yaml"))
    names = {p.name for p in files}
    for want in FULLY_CHECKED:
        if want not in names:
            problems.append(f"{directory}: no {want}")
    for path in files:
        text = path.read_text(encoding="utf-8")
        problems += check_pins(path.name, text)
        if path.name in FULLY_CHECKED:
            problems += check_permissions(path.name, text)
            problems += check_secrets(path.name, text)
            problems += check_draft(path.name, text)
    return problems
