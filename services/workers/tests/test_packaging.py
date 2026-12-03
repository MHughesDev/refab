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


def fake_site(tmp_path: Path, wheels: dict[str, list[str]]) -> Path:
    """site-packages with each `name-version` wheel's files and RECORD."""
    site = tmp_path / "out" / "python" / "Lib" / "site-packages"
    for dist, files in wheels.items():
        info = site / f"{dist}.dist-info"
        info.mkdir(parents=True)
        for rel in files:
            (site / rel).parent.mkdir(parents=True, exist_ok=True)
            (site / rel).write_bytes(b"MZ")
        (info / "RECORD").write_text("".join(f"{f},sha256=x,2\n" for f in files) + f"{info.name}/RECORD,,\n")
    return site


def test_pillows_avif_module_is_left_out(tmp_path: Path) -> None:
    site = fake_site(tmp_path, {"pillow-13.0.0": ["PIL/_avif.cp313-win_amd64.pyd", "PIL/AvifImagePlugin.py",
                                                  "PIL/_imaging.cp313-win_amd64.pyd", "PIL/_avif.pyi"]})
    assert package.prune_pillow_avif(site) == ["PIL/_avif.cp313-win_amd64.pyd"]
    left = sorted(p.relative_to(site).as_posix() for p in site.rglob("*") if p.is_file())
    assert not any(n.startswith("PIL/_avif.") and n.endswith((".pyd", ".so")) for n in left)
    assert "PIL/_imaging.cp313-win_amd64.pyd" in left and "PIL/AvifImagePlugin.py" in left
    record = (site / "pillow-13.0.0.dist-info" / "RECORD").read_text()
    assert "_avif.cp313" not in record and "PIL/_imaging.cp313-win_amd64.pyd" in record
    assert package.prune_pillow_avif(site) == []


def test_pillow_opens_and_saves_images_without_its_avif_module(tmp_path: Path) -> None:
    """The installed Pillow (this platform's wheel), copied without _avif:
    `from PIL import Image` and every plugin still load, and AVIF is off."""
    import shutil
    import subprocess

    pil = importlib.util.find_spec("PIL")
    if pil is None or not pil.submodule_search_locations:
        pytest.skip("Pillow is not installed here (the workers' dev group brings it)")
    copy = tmp_path / "site"
    installed = Path(next(iter(pil.submodule_search_locations)))
    shutil.copytree(installed, copy / "PIL")
    if (installed.parent / "pillow.libs").is_dir():  # Linux and macOS wheels' shared libraries
        shutil.copytree(installed.parent / "pillow.libs", copy / "pillow.libs")
    removed = package.prune_pillow_avif(copy)
    if not removed:
        pytest.skip("this Pillow has no _avif module to leave out")
    code = (
        "import io, sys; sys.path.insert(0, sys.argv[1])\n"
        "from PIL import Image, AvifImagePlugin, features\n"
        "assert Image.__file__.startswith(sys.argv[1]), Image.__file__\n"
        "assert not AvifImagePlugin.SUPPORTED and not features.check('avif')\n"
        "Image.init()\n"
        "buf = io.BytesIO(); Image.new('RGB', (4, 3), 'red').save(buf, 'PNG')\n"
        "assert Image.open(io.BytesIO(buf.getvalue())).size == (4, 3)\n"
        "assert 'AVIF' not in Image.SAVE\n"
    )
    res = subprocess.run([sys.executable, "-I", "-c", code, str(copy)], capture_output=True, text=True)
    assert res.returncode == 0, res.stderr


def test_scipys_notices_ship_in_licenses(tmp_path: Path) -> None:
    site = fake_site(tmp_path, {"scipy-1.18.1": [package.QHULL_COPYING]})
    (site / package.QHULL_COPYING).write_text("Qhull, Copyright (c) 1993-2020\n")
    out = tmp_path / "out"
    package.add_notices(out, site)
    qhull = out / "licenses" / "qhull"
    assert (qhull / "COPYING.txt").read_text() == "Qhull, Copyright (c) 1993-2020\n"
    source = (qhull / "SOURCE.txt").read_text()
    assert "www.qhull.org" in source and "v1.18.1" in source
    names = sorted(p.name for p in (out / "licenses" / "scipy").iterdir())
    assert names == ["LICENSES_bundled.txt", "xsf-LICENSE.txt", "xsf-LICENSES_bundled.txt"]
    bundled = (out / "licenses" / "scipy" / "LICENSES_bundled.txt").read_text()
    assert "License: Qhull" in bundled and "BSD-3-Clause-LBNL" in bundled


def test_the_committed_scipy_notices_match_the_reviewed_version() -> None:
    assert package.SCIPY_NOTICES.is_dir()
    xsf = (package.SCIPY_NOTICES / "xsf-LICENSES_bundled.txt").read_text()
    assert "License: BSD-3-Clause-LBNL" in xsf and "License: Apache-2.0 WITH LLVM-exception" in xsf


def test_another_scipy_or_no_qhull_licence_fails(tmp_path: Path) -> None:
    site = fake_site(tmp_path / "a", {"scipy-1.19.0": [package.QHULL_COPYING]})
    with pytest.raises(package.PackagingError, match="reviewed for 1.18.1"):
        package.add_notices(tmp_path / "a" / "out", site)
    site = fake_site(tmp_path / "b", {"scipy-1.18.1": ["scipy/__init__.py"]})
    with pytest.raises(package.PackagingError, match="COPYING_QHULL"):
        package.add_notices(tmp_path / "b" / "out", site)
    site = fake_site(tmp_path / "c", {"numpy-2.5.5": ["numpy/__init__.py"]})
    package.add_notices(tmp_path / "c" / "out", site)
    assert not (tmp_path / "c" / "out" / "licenses").exists()


def test_the_release_build_requires_the_ocp_wheel(tmp_path: Path, monkeypatch, capsys) -> None:
    monkeypatch.delenv("REFAB_OCP_WHEEL", raising=False)
    monkeypatch.setenv("REFAB_REQUIRE_OCP_WHEEL", "1")
    assert package.main(["--wheels-only", "--out", str(tmp_path / "w")]) == 1
    assert "no OCP wheel" in capsys.readouterr().err
    assert not (tmp_path / "w").exists()


def test_smoke_run_of_the_noop_worker(capsys) -> None:
    assert smoke.main(["--python", sys.executable]) == 0
    assert "smoke: OK" in capsys.readouterr().out
