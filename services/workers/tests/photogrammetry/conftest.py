"""Fixtures for the photogrammetry worker's tests (P1-06); helpers are in ``pg_support``."""

from __future__ import annotations

import os
import sys
from pathlib import Path
from typing import Any

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parent))

from pg_support import make_pack  # noqa: E402


@pytest.fixture
def fake_pack(tmp_path: Path):
    """A factory: ``fake_pack(**options)`` makes a fake engine pack under ``tmp_path``."""
    count = 0

    def make(**options: Any) -> Path:
        nonlocal count
        count += 1
        return make_pack(tmp_path / f"pack{count}", **options)

    return make


@pytest.fixture(autouse=True)
def _posix_only(request: pytest.FixtureRequest) -> None:
    """The fake engine's programs are POSIX scripts (the worker tests run on
    Linux in CI); only the real engine pack's test runs on Windows."""
    if os.name == "nt" and not request.module.__name__.endswith("test_real_engine"):
        pytest.skip("the fake engine's programs are POSIX scripts")
