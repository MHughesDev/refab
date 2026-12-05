"""Release tools (docs/specs/releases.md). Standard library only.

  release.py check [--tag vX.Y.Z] [--release]   version files agree (and the tag)
  release.py bump X.Y.Z                          `just release X.Y.Z`
  release.py notes X.Y.Z --out FILE [--dry-run]  CHANGELOG.md section
  release.py manifest --dir D --version V --repo O/R --notes-file F [--engine-pack-json F]
  release.py sums --dir D                        write SHA256SUMS
  release.py verify --dir D --version V (--pubkey-file F | --pubkey-from-config) [--repo O/R] [--release]
  release.py verify-signature --file F --sig S (--pubkey-file P | --pubkey-from-config) --version V
  release.py workers-notices --workers DIR --out FILE.json [--require-ocp]
                                                 the workers folder's notices (Windows build)
  release.py notices --version V --workers-notices FILE.json [--engine-pack DIR] [--repo O/R] --out FILE
  release.py install-notices --workers DIR --out FILE [--require-ocp] [--repo O/R]
                                                 THIRD-PARTY-NOTICES.txt for the installer
                                                 (`just tray-installer`, before `tauri build`)
  release.py engine-pack --version V --out DIR (--pack DIR | --fetch DIR [--repo O/R]) [--require]
                         [--github-output F]     the engine pack as a release file (ADR-0043)
  release.py strip-jar-signature IN OUT          remove an AAB's JAR signature
  release.py lint-workflows                      pins, permissions, secrets, draft
"""

from __future__ import annotations

import argparse
import datetime as dt
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import zipfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import changelog  # noqa: E402
import ci_artifacts  # noqa: E402
import engine_pack  # noqa: E402
import manifest  # noqa: E402
import minisign  # noqa: E402
import notices  # noqa: E402
import tauri_config  # noqa: E402
import versions  # noqa: E402
import workflow_lint  # noqa: E402

ROOT = Path(__file__).resolve().parents[2]


class ReleaseError(Exception):
    pass


ERRORS = (
    ReleaseError, versions.VersionError, changelog.ChangelogError,
    manifest.ManifestError, minisign.SignatureError, tauri_config.ConfigError,
    notices.NoticesError, engine_pack.PackError, ci_artifacts.FetchError,
)


def _git(root: Path, *args: str) -> str:
    done = subprocess.run(
        ["git", "-C", str(root), *args], capture_output=True, text=True, encoding="utf-8", check=False
    )
    if done.returncode != 0:
        raise ReleaseError(f"git {' '.join(args)} failed: {done.stderr.strip()}")
    return done.stdout.strip()


def config_pubkey(root: Path) -> str:
    return tauri_config.updater(json.loads((root / versions.TAURI_CONF).read_text(encoding="utf-8")))["pubkey"]


# --- check ------------------------------------------------------------------

def cmd_check(root: Path, tag: str | None, release: bool) -> str:
    version = versions.check(root, tag)
    tauri_config.check((root / versions.TAURI_CONF).read_text(encoding="utf-8"), release=release)
    return version


# --- bump (`just release X.Y.Z`) --------------------------------------------

def cmd_bump(root: Path, version: str, date: str, branch: str = "main") -> list[str]:
    versions.parse(version)
    if _git(root, "status", "--porcelain"):
        raise ReleaseError("the working tree has changes; commit or remove them first")
    head = _git(root, "rev-parse", "--abbrev-ref", "HEAD")
    if head != branch:
        raise ReleaseError(f"releases are made on {branch}, not {head}")
    tag = f"v{version}"
    if _git(root, "tag", "--list", tag):
        raise ReleaseError(f"tag {tag} exists already")
    current = versions.check(root)
    if versions.parse(version) < versions.parse(current):
        raise ReleaseError(f"{version} is lower than the current version {current}")
    log = root / "CHANGELOG.md"
    old_log = log.read_text(encoding="utf-8")
    new_log = changelog.roll(old_log, version, date)  # checks before anything is written
    changed = versions.bump(root, version)
    if new_log != old_log:
        log.write_text(new_log, encoding="utf-8", newline="")
        changed.append("CHANGELOG.md")
    versions.check(root, tag)
    if changed:
        _git(root, "add", "--", *changed)
        _git(root, "commit", "-q", "-m", f"Release {version}")
    _git(root, "tag", "-a", tag, "-m", f"Refab {version}")
    return changed


# --- notes ------------------------------------------------------------------

def release_notes(root: Path, version: str, dry_run: bool) -> str:
    text = (root / "CHANGELOG.md").read_text(encoding="utf-8")
    if dry_run and not changelog.has_section(text, version):
        try:
            return changelog.section(text, changelog.UNRELEASED)
        except changelog.ChangelogError:
            return f"Dry run of {version}: no changelog section yet."
    return changelog.section(text, version)


# --- manifest ---------------------------------------------------------------

def cmd_manifest(directory: Path, version: str, repo: str, notes_text: str, pub_date: str | None,
                 engine_pack_json: Path | None = None) -> Path:
    sig = directory / (manifest.installer_name(version) + ".sig")
    if not sig.is_file():
        raise ReleaseError(f"missing {sig.name}")
    when = pub_date or dt.datetime.now(dt.timezone.utc).replace(microsecond=0).isoformat().replace("+00:00", "Z")
    m = manifest.build(
        version=version,
        notes=changelog.short_notes(notes_text),
        pub_date=when,
        url=manifest.installer_url(repo, version),
        signature=sig.read_text(encoding="utf-8"),
        engine_pack=(manifest.engine_pack_entry(repo, version, engine_pack.read_record(engine_pack_json))
                     if engine_pack_json is not None else None),
    )
    out = directory / manifest.MANIFEST
    out.write_text(manifest.dumps(m), encoding="utf-8", newline="\n")
    return out


# --- notices ----------------------------------------------------------------

def _run_json(cmd: list[str], cwd: Path) -> dict:
    # shutil.which finds pnpm.cmd on Windows too (PATHEXT), where the notices are written.
    cmd = [shutil.which(cmd[0]) or cmd[0], *cmd[1:]]
    done = subprocess.run(cmd, cwd=cwd, capture_output=True, text=True, encoding="utf-8", check=False)
    if done.returncode != 0:
        raise ReleaseError(f"{' '.join(cmd)} failed: {done.stderr.strip()[-2000:]}")
    return json.loads(done.stdout)


def _packaging(root: Path):
    """services/workers/packaging/package.py, which builds the workers folder."""
    path = str(root / "services" / "workers" / "packaging")
    if path not in sys.path:
        sys.path.insert(0, path)
    import package  # noqa: PLC0415

    return package


def cmd_workers_notices(root: Path, folder: Path, require_ocp: bool) -> dict:
    """The workers folder's notices, read from the folder package.py built (on
    the Windows release build, where it goes into the installer), checked
    against the uv.lock export it installed from."""
    package = _packaging(root)
    site = folder.joinpath(*notices.SITE)
    cad = any(site.glob("cadquery_ocp_novtk-*.dist-info"))
    with tempfile.TemporaryDirectory() as tmp:
        req = Path(tmp) / "requirements.txt"
        try:
            package.uv(*package.export_args(package.dev_group(), cad), "--output-file", str(req))
        except package.PackagingError as e:
            raise ReleaseError(str(e)) from None
        requirements = req.read_text(encoding="utf-8")
    reviewed = notices.reviewed_python(package.HERE / "reviewed-licences.toml")
    return notices.workers_inventory(folder, requirements, package.load_runtime()["version"], reviewed, require_ocp)


def cmd_notices(root: Path, version: str, workers: dict, engine_pack: Path | None = None,
                repo: str | None = None) -> str:
    # The installer's resources: tauri.conf.json and, merged in at the
    # installer build, tauri.installer.conf.json.
    confs = [root / versions.TAURI_CONF, (root / versions.TAURI_CONF).with_name("tauri.installer.conf.json")]
    in_installer = any(notices.engine_pack_in_installer(json.loads(p.read_text(encoding="utf-8")))
                       for p in confs if p.is_file())
    if in_installer and engine_pack is None:
        raise ReleaseError("the installer bundles the engine pack: pass --engine-pack <its folder> for its notices")
    meta = _run_json(
        ["cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", notices.WINDOWS_TARGET],
        root,
    )
    pkgs = notices.rust_packages(meta)
    skip = notices.build_only_names(root / ".github" / "license-allowlists" / "npm-build-only.txt")
    for app, label in notices.NPM_APPS:
        report = _run_json(["pnpm", "--filter", app, "licenses", "list", "--prod", "--json"], root)
        pkgs += notices.npm_packages(report, label, skip)
    pkgs += notices.vendored(root)
    pkgs += notices.workers_packages(workers)
    sections = notices.workers_sections(workers, (repo, version) if repo else None)
    if engine_pack is not None:
        pkgs += notices.engine_pack_packages(engine_pack)
    sections.append(notices.engine_section(engine_pack is not None, version))
    return notices.render(version, pkgs, sections)


def cmd_install_notices(root: Path, folder: Path, require_ocp: bool, repo: str | None) -> tuple[str, str]:
    """THIRD-PARTY-NOTICES.txt for the installer, from the workers folder just
    built (ADR-0043): (the version, the text)."""
    version = versions.check(root)
    workers = cmd_workers_notices(root, folder, require_ocp)
    return version, cmd_notices(root, version, workers, None, repo)


# --- the engine pack ----------------------------------------------------------

def cmd_engine_pack(version: str, out: Path, pack: Path | None, fetch_dest: Path | None, repo: str,
                    require: bool) -> dict | None:
    """The engine pack as Refab_X.Y.Z_engine-pack.zip and engine-pack.json in
    `out`, from `pack` or the newest artifact of engine-pack.yml on main; None
    without one (an error for a release)."""
    versions.parse(version)
    if pack is None:
        if not repo:
            raise ReleaseError("no repository (--repo or GITHUB_REPOSITORY)")
        got = engine_pack.fetch(fetch_dest, repo)
        if got is None:
            why = (f"no {engine_pack.artifact_name()} artifact from a run of engine-pack.yml on "
                   f"{ci_artifacts.BRANCH} (none yet, or older than 30 days: run the workflow by hand)")
            if require:
                raise ReleaseError(why + ". A release has the engine pack (ADR-0043).")
            print(f"::warning::engine-pack: {why}. This build has no engine pack; a release would fail here.")
            return None
        pack = got[0]
    return engine_pack.make(pack, version, out)


# --- AAB --------------------------------------------------------------------

_JAR_SIG = re.compile(r"^META-INF/(MANIFEST\.MF|[^/]+\.(SF|RSA|DSA|EC))$", re.I)


def strip_jar_signature(src: Path, dst: Path) -> list[str]:
    """Copy a zip (an AAB) without its JAR signature files; returns what was removed."""
    removed: list[str] = []
    with zipfile.ZipFile(src) as zin, zipfile.ZipFile(dst, "w") as zout:
        for info in zin.infolist():
            if _JAR_SIG.match(info.filename):
                removed.append(info.filename)
                continue
            zout.writestr(info, zin.read(info.filename), compress_type=info.compress_type)
    return removed


# --- main -------------------------------------------------------------------

def _pubkey(args: argparse.Namespace, root: Path) -> str:
    if args.pubkey_file:
        return args.pubkey_file.read_text(encoding="utf-8").strip()
    key = config_pubkey(root)
    if key == tauri_config.PLACEHOLDER:
        raise ReleaseError("tauri.conf.json holds the placeholder updater key; pass --pubkey-file")
    return key


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(prog="release.py", description="Refab release tools")
    ap.add_argument("--root", type=Path, default=ROOT, help=argparse.SUPPRESS)
    sub = ap.add_subparsers(dest="cmd", required=True)

    p = sub.add_parser("check")
    p.add_argument("--tag")
    p.add_argument("--release", action="store_true", help="a real release: no placeholder key")

    p = sub.add_parser("bump")
    p.add_argument("version")
    p.add_argument("--date", default=dt.date.today().isoformat())

    p = sub.add_parser("notes")
    p.add_argument("version")
    p.add_argument("--out", type=Path, required=True)
    p.add_argument("--dry-run", action="store_true")

    p = sub.add_parser("manifest")
    p.add_argument("--dir", type=Path, required=True)
    p.add_argument("--version", required=True)
    p.add_argument("--repo", required=True)
    p.add_argument("--notes-file", type=Path, required=True)
    p.add_argument("--pub-date")
    p.add_argument("--engine-pack-json", type=Path, help="engine-pack.json: add latest.json's engine_pack")

    p = sub.add_parser("sums")
    p.add_argument("--dir", type=Path, required=True)

    for name in ("verify", "verify-signature"):
        p = sub.add_parser(name)
        p.add_argument("--version", required=True)
        g = p.add_mutually_exclusive_group(required=True)
        g.add_argument("--pubkey-file", type=Path)
        g.add_argument("--pubkey-from-config", action="store_true")
        if name == "verify":
            p.add_argument("--dir", type=Path, required=True)
            p.add_argument("--repo")
            p.add_argument("--release", action="store_true",
                           help="a real release: the engine pack and Open CASCADE's source must be there")
        else:
            p.add_argument("--file", type=Path, required=True)
            p.add_argument("--sig", type=Path, required=True)

    p = sub.add_parser("workers-notices")
    p.add_argument("--workers", type=Path, required=True, help="the workers folder (target/workers)")
    p.add_argument("--out", type=Path, required=True)
    p.add_argument("--require-ocp", action="store_true", help="a release: the CAD worker's OCP wheel must be in it")

    p = sub.add_parser("notices")
    p.add_argument("--version", required=True)
    p.add_argument("--workers-notices", type=Path, required=True, help="release.py workers-notices' JSON")
    p.add_argument("--engine-pack", type=Path, help="the engine pack folder, when this release includes it")
    p.add_argument("--repo", help="owner/name: the release page with Open CASCADE's source")
    p.add_argument("--out", type=Path, required=True)

    p = sub.add_parser("install-notices")
    p.add_argument("--workers", type=Path, required=True, help="the workers folder (target/workers)")
    p.add_argument("--out", type=Path, required=True)
    p.add_argument("--require-ocp", action="store_true",
                   default=os.environ.get("REFAB_REQUIRE_OCP_WHEEL", "") not in ("", "0"),
                   help="a release: the OCP wheel must be in it (default on when $REFAB_REQUIRE_OCP_WHEEL is set)")
    p.add_argument("--repo", default=os.environ.get("GITHUB_REPOSITORY") or None,
                   help="owner/name: the release page with Open CASCADE's source (default $GITHUB_REPOSITORY)")

    p = sub.add_parser("engine-pack")
    p.add_argument("--version", required=True)
    p.add_argument("--out", type=Path, required=True)
    g = p.add_mutually_exclusive_group(required=True)
    g.add_argument("--pack", type=Path, help="a pack folder already here")
    g.add_argument("--fetch", type=Path, help="download the newest pack from engine-pack.yml on main into this folder")
    p.add_argument("--repo", default=os.environ.get("GITHUB_REPOSITORY", ""))
    p.add_argument("--require", action="store_true", help="a release: fail without a pack")
    p.add_argument("--github-output", type=Path, help="append file, size and sha256 to this file")

    p = sub.add_parser("strip-jar-signature")
    p.add_argument("src", type=Path)
    p.add_argument("dst", type=Path)

    sub.add_parser("lint-workflows")

    args = ap.parse_args(argv)
    root: Path = args.root
    try:
        if args.cmd == "check":
            version = cmd_check(root, args.tag, args.release)
            print(version)
        elif args.cmd == "bump":
            changed = cmd_bump(root, args.version, args.date)
            print(f"Release {args.version}: changed {', '.join(changed) or 'nothing'}; tagged v{args.version}.")
            print(f"Push it with: git push origin main v{args.version}")
        elif args.cmd == "notes":
            args.out.write_text(release_notes(root, args.version, args.dry_run) + "\n", encoding="utf-8")
        elif args.cmd == "manifest":
            out = cmd_manifest(args.dir, args.version, args.repo,
                               args.notes_file.read_text(encoding="utf-8"), args.pub_date, args.engine_pack_json)
            print(f"wrote {out}")
        elif args.cmd == "sums":
            sys.stdout.write(manifest.write_sums(args.dir))
        elif args.cmd == "verify":
            for line in manifest.verify_release(args.dir, args.version, _pubkey(args, root), args.repo, args.release):
                print("ok  " + line)
        elif args.cmd == "verify-signature":
            sig = minisign.verify_file(args.file, args.sig.read_text(encoding="utf-8"), _pubkey(args, root))
            fields = sig.fields()
            if fields.get("version") not in (None, args.version):
                raise ReleaseError(f"signature bound to {fields['version']}, not {args.version}")
            print(f"ok  {args.file.name}: updater signature verifies ({fields})")
        elif args.cmd == "workers-notices":
            inventory = cmd_workers_notices(root, args.workers, args.require_ocp)
            args.out.parent.mkdir(parents=True, exist_ok=True)
            args.out.write_text(json.dumps(inventory, indent=1) + "\n", encoding="utf-8", newline="\n")
            print(f"wrote {args.out}: {len(inventory['packages']) + len(inventory['notices'])} entries")
        elif args.cmd == "notices":
            workers = json.loads(args.workers_notices.read_text(encoding="utf-8"))
            text = cmd_notices(root, args.version, workers, args.engine_pack, args.repo)
            args.out.write_text(text, encoding="utf-8", newline="\n")
            print(f"wrote {args.out}")
        elif args.cmd == "install-notices":
            version, text = cmd_install_notices(root, args.workers, args.require_ocp, args.repo)
            args.out.parent.mkdir(parents=True, exist_ok=True)
            args.out.write_text(text, encoding="utf-8", newline="\n")
            print(f"wrote {args.out} for Refab {version}")
        elif args.cmd == "engine-pack":
            record = cmd_engine_pack(args.version, args.out, args.pack, args.fetch, args.repo, args.require)
            if record is not None:
                print(f"wrote {args.out / record['file']}: {record['size']} bytes, sha256 {record['sha256']}")
                if args.github_output:
                    with args.github_output.open("a", encoding="utf-8") as f:
                        f.write(f"file={record['file']}\nsize={record['size']}\nsha256={record['sha256']}\n")
        elif args.cmd == "strip-jar-signature":
            removed = strip_jar_signature(args.src, args.dst)
            print(f"removed {', '.join(removed) or 'nothing'}")
        elif args.cmd == "lint-workflows":
            problems = workflow_lint.check(root / ".github" / "workflows")
            if problems:
                raise ReleaseError("workflow checks failed:\n  " + "\n  ".join(problems))
            print("workflows ok: actions pinned, permissions minimal, no secret in a script, draft only")
    except ERRORS as e:
        print(f"release: {e}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
