"""The workers folder's build (``services/workers/packaging``), offline parts,
and the smoke run on this interpreter. The download and the Windows wheels
run in ``just workers-package`` (CI's Windows job) and ``just licenses``."""

from __future__ import annotations

import hashlib
import importlib.util
import sys
import zipfile
from pathlib import Path
from types import ModuleType, SimpleNamespace

import pytest

PACKAGING = Path(__file__).resolve().parents[1] / "packaging"


def load(name: str) -> ModuleType:
    spec = importlib.util.spec_from_file_location(f"packaging_{name}", PACKAGING / f"{name}.py")
    assert spec and spec.loader
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


package = load("package")
smoke = load("smoke")


def runtime(**change) -> dict:
    return {**package.load_runtime(), **change}


def test_the_runtime_is_pinned_to_an_exact_313_release() -> None:
    r = package.load_runtime()
    assert r["minor"] == "3.13" and r["tag"] == "313"
    assert r["url"] == f"https://www.python.org/ftp/python/{r['version']}/python-{r['version']}-embed-amd64.zip"
    assert r["sha256"] == "" or len(r["sha256"]) == 64
    assert r["tool"].startswith("sigstore==")


def test_the_path_file_never_holds_the_working_folder_or_site() -> None:
    lines = package.pth_text("313").split("\r\n")
    assert lines == ["python313.zip", ".", "Lib\\site-packages", ""]
    assert not any("import" in line for line in lines)


def make_zip(path: Path, tag: str = "313", extra: dict[str, bytes] | None = None) -> Path:
    with zipfile.ZipFile(path, "w") as z:
        for name in ("python.exe", "pythonw.exe", f"python{tag}.dll", f"python{tag}.zip", f"python{tag}._pth"):
            z.writestr(name, b"x")
        for name, data in (extra or {}).items():
            z.writestr(name, data)
    return path


def test_a_pinned_hash_must_match(tmp_path: Path) -> None:
    z = make_zip(tmp_path / "python-3.13.17-embed-amd64.zip")
    good = hashlib.sha256(z.read_bytes()).hexdigest()
    assert package.verify(z, runtime(sha256=good), tmp_path) == good
    with pytest.raises(package.PackagingError, match="not the pinned"):
        package.verify(z, runtime(sha256="0" * 64), tmp_path)


def test_without_a_pin_sigstore_must_pass(tmp_path: Path) -> None:
    z = make_zip(tmp_path / "python-3.13.17-embed-amd64.zip")
    (tmp_path / (z.name + ".sigstore")).write_text("{}")
    calls = []

    def fake_run(cmd):
        calls.append(cmd)
        return SimpleNamespace(returncode=calls_ok.pop(0))

    calls_ok = [0, 1]
    r = runtime(sha256="")
    assert package.verify(z, r, tmp_path, run=fake_run) == hashlib.sha256(z.read_bytes()).hexdigest()
    cmd = calls[0]
    assert cmd[:4] == ["uvx", "--from", r["tool"], "sigstore"]
    assert cmd[cmd.index("--cert-identity") + 1] == r["identity"]
    assert cmd[cmd.index("--cert-oidc-issuer") + 1] == r["issuer"]
    with pytest.raises(package.PackagingError, match="Sigstore verification failed"):
        package.verify(z, r, tmp_path, run=fake_run)


def test_add_runtime_writes_our_path_file_and_drops_pythonw(tmp_path: Path, monkeypatch) -> None:
    cache = tmp_path / "cache"
    cache.mkdir()
    r = runtime(url="https://example.invalid/python-3.13.17-embed-amd64.zip")
    z = make_zip(cache / "python-3.13.17-embed-amd64.zip")
    r["sha256"] = hashlib.sha256(z.read_bytes()).hexdigest()
    package.add_runtime(tmp_path / "out", r, cache)
    python = tmp_path / "out/python"
    assert (python / "python.exe").is_file()
    assert not (python / "pythonw.exe").exists()
    assert (python / "python313._pth").read_text(encoding="utf-8") == package.pth_text("313").replace("\r\n", "\n")


def test_add_runtime_refuses_an_unsafe_zip(tmp_path: Path) -> None:
    cache = tmp_path / "cache"
    cache.mkdir()
    z = make_zip(cache / "python-3.13.17-embed-amd64.zip", extra={"../evil.dll": b"x"})
    r = runtime(url="https://example.invalid/python-3.13.17-embed-amd64.zip",
                sha256=hashlib.sha256(z.read_bytes()).hexdigest())
    with pytest.raises(package.PackagingError, match="unsafe member"):
        package.add_runtime(tmp_path / "out", r, cache)


def test_smoke_run_of_the_noop_worker(capsys) -> None:
    assert smoke.main(["--python", sys.executable]) == 0
    assert "smoke: OK" in capsys.readouterr().out
