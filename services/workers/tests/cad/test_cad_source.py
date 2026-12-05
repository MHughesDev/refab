"""Nothing in the CAD worker evaluates text as code (P1-08; ADR-0031, design-document.md,
"What the worker never does").

The worker maps each ``type`` and ``shape`` to a fixed function in its own
dispatch table. Its source (``refab_workers/cad`` and ``refab_workers/render``)
must not call ``eval``, ``exec``, ``compile``, ``getattr`` or ``__import__``,
import ``importlib``, ``subprocess``, ``pickle`` or ``ctypes``, import
anything by a computed name, or start a process. This test reads the source
as text and as a syntax tree, so a new file is checked as soon as it exists.
"""

from __future__ import annotations

import ast
import re
from pathlib import Path

from refab_workers.cad import kernel
from refab_workers.protocol import models

SRC = Path(__file__).resolve().parents[2] / "src" / "refab_workers"
FILES = sorted([*(SRC / "cad").rglob("*.py"), *(SRC / "render").rglob("*.py")])
TESTS = Path(__file__).resolve().parent

FORBIDDEN_CALLS = {"eval", "exec", "compile", "getattr", "setattr", "delattr", "__import__", "globals", "locals",
                   "vars", "breakpoint", "input", "open"}
FORBIDDEN_MODULES = {"importlib", "subprocess", "pickle", "marshal", "shelve", "ctypes", "runpy", "code", "codeop",
                     "multiprocessing", "socket", "urllib", "http", "requests", "os"}
FORBIDDEN_ATTRIBUTES = {"system", "popen", "Popen", "spawn", "execv", "execve", "startfile", "import_module",
                        "load_module", "exec_module"}
WORDS = re.compile(r"\b(eval|exec|compile|getattr|__import__|importlib|subprocess)\b")


def test_the_source_files_are_found() -> None:
    names = {p.relative_to(SRC).as_posix() for p in FILES}
    assert {"cad/__init__.py", "cad/check.py", "cad/kernel.py", "cad/split.py", "cad/tasks.py",
            "render/__init__.py"} <= names


def test_no_word_for_running_text_appears_in_the_source() -> None:
    for path in FILES:
        for n, line in enumerate(path.read_text("utf-8").splitlines(), start=1):
            code = line.split("#", 1)[0]
            assert not WORDS.search(code), f"{path.name}:{n}: {line.strip()}"


def test_no_call_or_import_can_run_text_or_a_process() -> None:
    for path in FILES:
        tree = ast.parse(path.read_text("utf-8"), filename=str(path))
        for node in ast.walk(tree):
            where = f"{path.name}:{getattr(node, 'lineno', 0)}"
            if isinstance(node, ast.Import):
                for alias in node.names:
                    assert alias.name.split(".")[0] not in FORBIDDEN_MODULES, where
            elif isinstance(node, ast.ImportFrom):
                if node.level == 0 and node.module:
                    assert node.module.split(".")[0] not in FORBIDDEN_MODULES, where
            elif isinstance(node, ast.Call):
                func = node.func
                if isinstance(func, ast.Name):
                    assert func.id not in FORBIDDEN_CALLS, f"{where}: {func.id}()"
                elif isinstance(func, ast.Attribute):
                    assert func.attr not in FORBIDDEN_ATTRIBUTES, f"{where}: .{func.attr}()"


def test_the_dispatch_tables_are_the_schema() -> None:
    feature_types = set()
    for model in models.DesignFeature.model_fields["root"].annotation.__args__:  # the union's members
        feature_types |= set(model.model_fields["type"].annotation.__args__)
    assert set(kernel.FEATURES) == feature_types
    shapes = set()
    for model in models.DesignShape.model_fields["root"].annotation.__args__:
        shapes |= set(model.model_fields["shape"].annotation.__args__)
    assert set(kernel.SHAPES) == shapes


def test_every_feature_type_and_shape_has_a_test() -> None:
    text = (TESTS / "test_cad_features.py").read_text("utf-8")
    tests = {n.name for n in ast.walk(ast.parse(text)) if isinstance(n, ast.FunctionDef)}
    for name in kernel.FEATURES:
        assert any(t.startswith(f"test_{name}") or t.startswith(f"test_{name}_") or f"_{name}_" in t
                   for t in tests), name
    each_shape = text[text.index("ids=[\"rectangle\""):]
    for name in kernel.SHAPES:
        assert f'"{name}"' in each_shape.split("]", 1)[0], name
    for name in ("created_by", "kind", "parallel_to", "normal", "extreme", "within"):
        assert f'"{name}"' in text, name
