#!/usr/bin/env python3
"""Check the crate boundaries of ADR-0018 against `cargo metadata`, and that
packages/client imports nothing platform-specific (ADR-0035).

    python3 tools/check_boundaries.py              # check the workspace and packages/client (`just deps`)
    python3 tools/check_boundaries.py --self-test  # unit tests for every rule
    python3 tools/check_boundaries.py --metadata FILE  # check a saved `cargo metadata` output

The table below is docs/decisions/0018-crate-layout-and-module-boundaries.md
("Decision Outcome"), read with the orchestrator's rulings in docs/plan/README.md
("Rulings during the build"):
  - refab-bridge-core "may depend on all bridge crates", which includes
    refab-protocol and refab-config; it is the only crate that names driver crates;
  - a driver crate depends on refab-driver and nothing else of ours;
  - refab-gate, refab-policy and refab-remote-link (ADR-0055) are pure: no I/O crate
    anywhere under them.
The ADR is the contract: change it (by a superseding ADR) before changing this table.

Rules, each reported with its id:
  B1 unknown-crate     every workspace crate is in the table
  B2 wrong-path        every crate lives at the path the table gives it
  B3 edge-not-allowed  every edge between our crates (normal, build or dev) is allowed
  B4 driver-isolation  driver crates use only refab-driver; only refab-bridge-core uses driver crates
  B5 apps-services     nothing under apps/ uses a crate under services/, and the reverse
  B6 pure-crate-io     refab-gate and refab-policy have no I/O crate in their normal or
                       build dependencies, directly or through any other crate
  B7 client-platform-imports  packages/client (ADR-0035, desktop-app.md "How the window
                       reaches the server") is shared by the phone (React Native) and the
                       Windows window (React in Tauri): its src imports only its own modules
                       and the types of @refab/protocol, uses no platform global (no DOM,
                       no Node, no global fetch: the transport is injected), holds no UI
                       component file, and its package.json has no runtime dependency
                       (`client_has_no_platform_imports`; run without arguments only)
The end-to-end test crate refab-e2e (tests/e2e, never shipped; ruling in docs/plan/README.md,
M1-12) may use every crate of ours, driver crates included, so it can run the server and the
bridge core against the fake Marlin device. No crate may use it (B3).

Standard library only, so it runs with plain `python3` (3.11+).
"""

from __future__ import annotations

import json
import re
import subprocess
import sys
import unittest
from dataclasses import dataclass, field
from pathlib import Path, PurePosixPath

ADR = "docs/decisions/0018-crate-layout-and-module-boundaries.md"

PACKAGES_DIR = "packages"
BRIDGE_CRATES_DIR = "apps/bridge/crates"
DRIVERS_DIR = "apps/bridge/crates/drivers"
DRIVER_TRAIT = "refab-driver"
DRIVER_PREFIX = "refab-driver-"
BRIDGE_CORE = "refab-bridge-core"

# Groups the table refers to, resolved against the crates that exist.
PACKAGES = "<every crate under packages/>"
EVERYTHING = "<every crate of ours>"
E2E = "refab-e2e"
BRIDGE = "<every crate under apps/bridge/crates/>"


@dataclass(frozen=True)
class Rule:
    path: str
    may_use: frozenset[str] = field(default_factory=frozenset)


# ADR-0018 table: crate -> (path, the crates of ours it may depend on).
TABLE: dict[str, Rule] = {
    "refab-protocol": Rule("packages/protocol"),
    "refab-config": Rule("packages/config-schema", frozenset({"refab-protocol"})),
    # Added by ADR-0055 (amends this table): the remote link's formats, shared by the
    # server and the phone's native library; uses none of our crates.
    "refab-remote-link": Rule("packages/link"),
    # Added by ADR-0056 (amends this table): the phone's native library for the
    # remote link (cargo-ndk, JNI); uses only the link's formats.
    "refab-link-mobile": Rule("apps/mobile/native/refab-link", frozenset({"refab-remote-link"})),
    "refab-policy": Rule("services/api/crates/policy", frozenset({"refab-protocol", "refab-config"})),
    "refab-api": Rule("services/api", frozenset({PACKAGES, "refab-policy"})),
    "refab-gate": Rule("apps/bridge/crates/gate", frozenset({"refab-protocol", "refab-config"})),
    "refab-driver": Rule("apps/bridge/crates/driver"),
    # refab-driver-<name> at apps/bridge/crates/drivers/<name>: see driver_rule().
    "refab-link": Rule("apps/bridge/crates/link", frozenset({"refab-protocol"})),
    BRIDGE_CORE: Rule("apps/bridge/crates/core", frozenset({BRIDGE, "refab-protocol", "refab-config"})),
    "refab-bridge": Rule("apps/bridge/src-tauri", frozenset({BRIDGE_CORE})),
    E2E: Rule("tests/e2e", frozenset({EVERYTHING})),
}

# refab-remote-link (packages/link) is pure by ADR-0055: no I/O, time passed in.
PURE_CRATES = ("refab-gate", "refab-policy", "refab-remote-link")

# Crates that do I/O (async runtimes, network, serial, databases, file helpers).
# A pure crate may not have any of them below it.
IO_CRATES = frozenset({
    # async runtimes and event loops
    "tokio", "tokio-util", "tokio-stream", "async-std", "smol", "async-io", "async-net",
    "async-fs", "async-process", "mio", "polling", "actix-rt",
    # network: HTTP, WebSocket, sockets, TLS streams
    "reqwest", "hyper", "hyper-util", "h2", "h3", "quinn", "ureq", "isahc", "surf", "curl",
    "attohttpc", "axum", "tower-http", "actix-web", "tungstenite", "tokio-tungstenite",
    "async-tungstenite", "socket2", "native-tls", "tokio-rustls", "tokio-native-tls",
    # serial ports
    "serialport", "tokio-serial", "mio-serial",
    # databases and stores
    "sqlx", "rusqlite", "libsqlite3-sys", "diesel", "sea-orm", "redis", "postgres",
    "tokio-postgres", "mongodb", "sled", "redb",
    # file system helpers
    "tempfile", "notify", "walkdir", "fs-err", "memmap2",
})


def driver_rule(name: str) -> Rule | None:
    """refab-driver-<name> lives at apps/bridge/crates/drivers/<name> (dashes as underscores)."""
    if not name.startswith(DRIVER_PREFIX):
        return None
    folder = name[len(DRIVER_PREFIX):].replace("-", "_")
    return Rule(f"{DRIVERS_DIR}/{folder}", frozenset({DRIVER_TRAIT}))


def rule_for(name: str) -> Rule | None:
    return TABLE.get(name) or driver_rule(name)


def is_driver(name: str) -> bool:
    return name.startswith(DRIVER_PREFIX)


def under(path: str, folder: str) -> bool:
    return path == folder or path.startswith(folder + "/")


@dataclass
class Crate:
    name: str
    path: str  # crate folder, relative to the workspace root, with forward slashes


@dataclass
class Graph:
    ours: dict[str, Crate]           # package id -> our crate
    names: dict[str, str]            # package id -> crate name (every package)
    edges: dict[str, list[tuple[str, set[str]]]]  # id -> [(dep id, kinds)]; kind "normal" | "build" | "dev"


def load_graph(meta: dict) -> Graph:
    root = PurePosixPath(meta["workspace_root"].replace("\\", "/"))
    members = set(meta["workspace_members"])
    names, ours = {}, {}
    for p in meta["packages"]:
        names[p["id"]] = p["name"]
        if p["id"] in members:
            folder = PurePosixPath(p["manifest_path"].replace("\\", "/")).parent
            ours[p["id"]] = Crate(p["name"], str(folder.relative_to(root)) if folder != root else ".")
    edges: dict[str, list[tuple[str, set[str]]]] = {}
    for node in (meta.get("resolve") or {}).get("nodes", []):
        out = []
        for d in node.get("deps", []):
            kinds = {k.get("kind") or "normal" for k in d.get("dep_kinds", [])} or {"normal"}
            out.append((d["pkg"], kinds))
        edges[node["id"]] = out
    return Graph(ours, names, edges)


def allowed_targets(rule: Rule, ours: dict[str, Crate], me: str) -> set[str]:
    allowed = set()
    for entry in rule.may_use:
        if entry == PACKAGES:
            allowed |= {c.name for c in ours.values() if under(c.path, PACKAGES_DIR)}
        elif entry == BRIDGE:
            allowed |= {c.name for c in ours.values() if under(c.path, BRIDGE_CRATES_DIR)}
        elif entry == EVERYTHING:
            allowed |= {c.name for c in ours.values()}
        else:
            allowed.add(entry)
    allowed.discard(me)
    return allowed


def io_path(graph: Graph, start: str) -> list[str] | None:
    """The first chain of normal/build dependencies from `start` to an I/O crate, if any."""
    seen = {start}
    queue = [(start, [graph.names[start]])]
    while queue:
        pid, chain = queue.pop(0)
        for dep, kinds in graph.edges.get(pid, []):
            if not kinds & {"normal", "build"} or dep in seen:
                continue
            seen.add(dep)
            name = graph.names.get(dep, dep)
            if name in IO_CRATES:
                return chain + [name]
            queue.append((dep, chain + [name]))
    return None


def check(meta: dict) -> list[str]:
    graph = load_graph(meta)
    problems = []
    for pid, crate in sorted(graph.ours.items(), key=lambda kv: kv[1].name):
        rule = rule_for(crate.name)
        if rule is None:
            problems.append(f"B1 unknown-crate: {crate.name} ({crate.path}) is not in the ADR-0018 table; "
                            f"a new crate needs a decision record first ({ADR})")
            continue
        if crate.path != rule.path:
            problems.append(f"B2 wrong-path: {crate.name} is at {crate.path}, ADR-0018 puts it at {rule.path}")
        allowed = allowed_targets(rule, graph.ours, crate.name)
        for dep, kinds in graph.edges.get(pid, []):
            if dep not in graph.ours:
                continue
            target = graph.ours[dep]
            how = "/".join(sorted(kinds))
            if is_driver(crate.name) and target.name != DRIVER_TRAIT:
                problems.append(f"B4 driver-isolation: driver crate {crate.name} depends on {target.name} ({how}); "
                                f"a driver crate may use {DRIVER_TRAIT} only")
            elif is_driver(target.name) and crate.name not in (BRIDGE_CORE, E2E):
                problems.append(f"B4 driver-isolation: {crate.name} depends on driver crate {target.name} ({how}); "
                                f"only {BRIDGE_CORE} names driver crates")
            elif target.name not in allowed:
                may = ", ".join(sorted(allowed)) or "nothing of ours"
                problems.append(f"B3 edge-not-allowed: {crate.name} -> {target.name} ({how}); "
                                f"ADR-0018 lets {crate.name} use: {may}")
            if (under(crate.path, "apps") and under(target.path, "services")) or \
               (under(crate.path, "services") and under(target.path, "apps")):
                problems.append(f"B5 apps-services: {crate.name} ({crate.path}) -> {target.name} ({target.path}); "
                                f"apps/ and services/ never depend on each other")
        if crate.name in PURE_CRATES:
            chain = io_path(graph, pid)
            if chain:
                problems.append(f"B6 pure-crate-io: {crate.name} must do no I/O but depends on "
                                f"{chain[-1]}: {' -> '.join(chain)}")
    return problems


# ---------------------------------------------------------------------------
# B7: packages/client is platform-neutral (ADR-0035).

CLIENT_DIR = "packages/client"
# What packages/client/src may import besides its own modules (relative paths).
CLIENT_ALLOWED_IMPORTS = frozenset({"@refab/protocol"})
# Globals that exist only on some platforms (DOM, Node, React Native). `fetch` is
# injected (createFetchTransport takes it), never read from the global scope.
# The scan is lexical: a bare name followed by `.`, `(` or `[` counts, so a
# method declared as `fetch(u)` is flagged too; write `fetch: (u) => …`.
CLIENT_PLATFORM_GLOBALS = (
    "window", "document", "navigator", "localStorage", "sessionStorage", "indexedDB",
    "XMLHttpRequest", "WebSocket", "EventSource", "location", "fetch", "process", "require",
    "Buffer", "__dirname", "__filename",
)
CLIENT_SOURCE_SUFFIXES = (".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".mts", ".cts")

_BLOCK_COMMENT = re.compile(r"/\*.*?\*/", re.S)
_LINE_COMMENT = re.compile(r"(^|[^:\\])//.*$", re.M)
_IMPORT_FROM = re.compile(r"""\b(?:import|export)\b[^;'"]*?\bfrom\s*['"]([^'"]+)['"]""", re.S)
_IMPORT_BARE = re.compile(r"""(?:^|;)\s*import\s*['"]([^'"]+)['"]""", re.M)
_IMPORT_CALL = re.compile(r"""\b(?:import|require)\s*\(\s*['"]([^'"]+)['"]\s*\)""")
_GLOBAL_USE = re.compile(r"(?<![.\w$])(" + "|".join(CLIENT_PLATFORM_GLOBALS) + r")\s*(?=[.(\[])")


def _strip_comments(text: str) -> str:
    """Comments removed, line numbers kept (a block comment keeps its newlines)."""
    text = _BLOCK_COMMENT.sub(lambda m: "\n" * m.group(0).count("\n"), text)
    return _LINE_COMMENT.sub(lambda m: m.group(1), text)


def _line_of(text: str, index: int) -> int:
    return text.count("\n", 0, index) + 1


def client_has_no_platform_imports(root: Path) -> list[str]:
    """B7 problems for packages/client under `root`; none when the package is absent."""
    pkg_dir = root / CLIENT_DIR
    if not pkg_dir.is_dir():
        return []
    problems = []
    manifest = pkg_dir / "package.json"
    if manifest.is_file():
        pkg = json.loads(manifest.read_text(encoding="utf-8"))
        for section in ("dependencies", "peerDependencies", "optionalDependencies"):
            for name in sorted(pkg.get(section) or {}):
                problems.append(f"B7 client-platform-imports: {CLIENT_DIR}/package.json has {name} in {section}; "
                                f"the shared client has no runtime dependency (the types of @refab/protocol "
                                f"come in as a dev dependency)")
    for path in sorted((pkg_dir / "src").rglob("*")):
        if path.suffix not in CLIENT_SOURCE_SUFFIXES or not path.is_file():
            continue
        rel = path.relative_to(root).as_posix()
        if path.suffix in (".tsx", ".jsx"):
            problems.append(f"B7 client-platform-imports: {rel} is a UI component file; UI stays in each app")
        text = _strip_comments(path.read_text(encoding="utf-8"))
        for pattern in (_IMPORT_FROM, _IMPORT_BARE, _IMPORT_CALL):
            for m in pattern.finditer(text):
                spec = m.group(1)
                if spec.startswith("./") or spec.startswith("../") or spec in CLIENT_ALLOWED_IMPORTS:
                    continue
                problems.append(f"B7 client-platform-imports: {rel}:{_line_of(text, m.start(1))} imports '{spec}'; "
                                f"packages/client may import only {', '.join(sorted(CLIENT_ALLOWED_IMPORTS))} "
                                f"and its own modules")
        for m in _GLOBAL_USE.finditer(text):
            problems.append(f"B7 client-platform-imports: {rel}:{_line_of(text, m.start(1))} uses the platform "
                            f"global '{m.group(1)}'; inject it instead (the transport takes fetch)")
    return problems


def cargo_metadata() -> dict:
    # Not --locked: a manifest edit not yet in Cargo.lock must still be checked,
    # the way `cargo build` would see it.
    cmd = ["cargo", "metadata", "--format-version", "1", "--all-features"]
    out = subprocess.run(cmd, capture_output=True, text=True)
    if out.returncode != 0:
        sys.stderr.write(out.stderr)
        raise SystemExit(f"crate boundaries: `{' '.join(cmd)}` failed ({out.returncode})")
    return json.loads(out.stdout)


def main(argv: list[str]) -> int:
    if argv[1:] == ["--self-test"]:
        result = unittest.main(module=__name__, argv=[argv[0]], exit=False).result
        return 0 if result.wasSuccessful() else 1
    if len(argv) == 3 and argv[1] == "--metadata":
        with open(argv[2], encoding="utf-8") as f:
            meta = json.load(f)
    elif len(argv) == 1:
        meta = cargo_metadata()
    else:
        print(__doc__)
        return 2
    problems = check(meta)
    crates = len(load_graph(meta).ours)
    status = 0
    if problems:
        print(f"crate boundaries: {len(problems)} problem(s) in {crates} crates (table: {ADR})")
        for p in problems:
            print("  " + p)
        status = 1
    else:
        print(f"crate boundaries ok: {crates} crates match the ADR-0018 table")
    if len(argv) == 1:
        client = client_has_no_platform_imports(Path(__file__).resolve().parent.parent)
        if client:
            print(f"client_has_no_platform_imports: {len(client)} problem(s) in {CLIENT_DIR}")
            for p in client:
                print("  " + p)
            status = 1
        else:
            print(f"client_has_no_platform_imports ok: {CLIENT_DIR} imports only its own modules and "
                  f"{', '.join(sorted(CLIENT_ALLOWED_IMPORTS))}")
    return status


# ---------------------------------------------------------------------------
# Unit tests: one or more for every rule. Run with --self-test (`just deps` does).


ROOT = "/ws"


def fake_meta(crates: dict[str, str], edges: dict[str, list] | None = None, external: tuple[str, ...] = ()) -> dict:
    """crates: name -> path; edges: name -> [dep name | (dep name, kind)]; external: registry crate names."""
    def pid(name):
        return f"id:{name}"
    packages = [{"id": pid(n), "name": n, "manifest_path": f"{ROOT}/{p}/Cargo.toml"} for n, p in crates.items()]
    packages += [{"id": pid(n), "name": n, "manifest_path": f"/registry/{n}/Cargo.toml"} for n in external]
    nodes = []
    for name in list(crates) + list(external):
        deps = []
        for d in (edges or {}).get(name, []):
            dname, kind = d if isinstance(d, tuple) else (d, None)
            deps.append({"name": dname, "pkg": pid(dname), "dep_kinds": [{"kind": kind, "target": None}]})
        nodes.append({"id": pid(name), "deps": deps})
    return {"workspace_root": ROOT, "workspace_members": [pid(n) for n in crates],
            "packages": packages, "resolve": {"nodes": nodes}}


TODAY = {
    "refab-protocol": "packages/protocol",
    "refab-config": "packages/config-schema",
    "refab-api": "services/api",
    "refab-policy": "services/api/crates/policy",
    "refab-gate": "apps/bridge/crates/gate",
    "refab-driver": "apps/bridge/crates/driver",
    "refab-driver-marlin-usb": "apps/bridge/crates/drivers/marlin_usb",
    "refab-link": "apps/bridge/crates/link",
    "refab-bridge-core": "apps/bridge/crates/core",
}
TODAY_EDGES = {
    "refab-config": ["refab-protocol"],
    "refab-api": ["refab-protocol", "refab-config", "refab-policy"],
    "refab-policy": ["refab-protocol", "refab-config"],
    "refab-gate": ["refab-protocol", "refab-config"],
    "refab-driver-marlin-usb": ["refab-driver"],
    "refab-link": ["refab-protocol"],
    "refab-bridge-core": ["refab-gate", "refab-driver", "refab-driver-marlin-usb", "refab-link",
                          "refab-protocol", "refab-config"],
}


def with_edge(src: str, dst, base=None) -> dict:
    edges = {k: list(v) for k, v in (base or TODAY_EDGES).items()}
    edges.setdefault(src, []).append(dst)
    return edges


class BoundaryRules(unittest.TestCase):
    def rules(self, meta):
        return [p.split(" ", 1)[0] for p in check(meta)]

    def test_todays_workspace_passes(self):
        self.assertEqual(check(fake_meta(TODAY, TODAY_EDGES)), [])

    def test_tauri_app_on_bridge_core_passes(self):
        crates = dict(TODAY, **{"refab-bridge": "apps/bridge/src-tauri"})
        self.assertEqual(check(fake_meta(crates, with_edge("refab-bridge", "refab-bridge-core"))), [])

    def test_b1_unknown_crate_fails(self):
        crates = dict(TODAY, **{"refab-extra": "packages/extra"})
        self.assertEqual(self.rules(fake_meta(crates, TODAY_EDGES)), ["B1"])

    def test_b2_crate_at_wrong_path_fails(self):
        crates = dict(TODAY, **{"refab-gate": "apps/bridge/crates/gatekeeper"})
        self.assertEqual(self.rules(fake_meta(crates, TODAY_EDGES)), ["B2"])

    def test_b2_driver_outside_drivers_folder_fails(self):
        crates = dict(TODAY, **{"refab-driver-moonraker": "apps/bridge/crates/moonraker"})
        self.assertEqual(self.rules(fake_meta(crates, TODAY_EDGES)), ["B2"])

    def test_b3_gate_to_link_fails(self):
        self.assertEqual(self.rules(fake_meta(TODAY, with_edge("refab-gate", "refab-link"))), ["B3"])

    def test_b3_dev_dependency_edge_is_checked_too(self):
        meta = fake_meta(TODAY, with_edge("refab-gate", ("refab-link", "dev")))
        self.assertEqual(self.rules(meta), ["B3"])

    def test_b3_protocol_depends_on_nothing_of_ours(self):
        self.assertEqual(self.rules(fake_meta(TODAY, with_edge("refab-protocol", "refab-config"))), ["B3"])

    def test_b3_link_to_config_fails(self):
        self.assertEqual(self.rules(fake_meta(TODAY, with_edge("refab-link", "refab-config"))), ["B3"])

    def test_b3_tauri_app_may_use_only_bridge_core(self):
        crates = dict(TODAY, **{"refab-bridge": "apps/bridge/src-tauri"})
        edges = with_edge("refab-bridge", "refab-bridge-core", with_edge("refab-bridge", "refab-gate"))
        self.assertEqual(self.rules(fake_meta(crates, edges)), ["B3"])

    def test_b4_driver_using_protocol_fails(self):
        self.assertEqual(self.rules(fake_meta(TODAY, with_edge("refab-driver-marlin-usb", "refab-protocol"))), ["B4"])

    def test_b4_driver_using_another_driver_fails(self):
        crates = dict(TODAY, **{"refab-driver-moonraker": "apps/bridge/crates/drivers/moonraker"})
        edges = with_edge("refab-driver-moonraker", "refab-driver",
                          with_edge("refab-driver-moonraker", "refab-driver-marlin-usb"))
        self.assertEqual(self.rules(fake_meta(crates, edges)), ["B4"])

    def test_b4_only_bridge_core_names_driver_crates(self):
        self.assertEqual(self.rules(fake_meta(TODAY, with_edge("refab-link", "refab-driver-marlin-usb"))), ["B4"])

    def test_b5_apps_to_services_fails(self):
        rules = self.rules(fake_meta(TODAY, with_edge("refab-gate", "refab-policy")))
        self.assertIn("B5", rules)

    def test_b5_services_to_apps_fails(self):
        rules = self.rules(fake_meta(TODAY, with_edge("refab-api", "refab-gate")))
        self.assertIn("B5", rules)

    def test_e2e_may_use_every_crate_including_drivers(self):
        crates = dict(TODAY, **{E2E: "tests/e2e"})
        edges = with_edge(E2E, "refab-api", with_edge(E2E, "refab-bridge-core",
                          with_edge(E2E, "refab-driver-marlin-usb")))
        self.assertEqual(self.rules(fake_meta(crates, edges)), [])

    def test_e2e_is_used_by_nothing(self):
        crates = dict(TODAY, **{E2E: "tests/e2e"})
        self.assertEqual(self.rules(fake_meta(crates, with_edge("refab-api", E2E))), ["B3"])

    def test_e2e_elsewhere_is_wrong_path(self):
        crates = dict(TODAY, **{E2E: "services/e2e"})
        self.assertEqual(self.rules(fake_meta(crates)), ["B2"])

    def test_b6_gate_with_tokio_fails(self):
        meta = fake_meta(TODAY, with_edge("refab-gate", "tokio"), external=("tokio",))
        self.assertEqual(self.rules(meta), ["B6"])

    def test_b6_policy_with_reqwest_through_another_crate_fails(self):
        edges = with_edge("refab-policy", "some-client", with_edge("some-client", "reqwest"))
        meta = fake_meta(TODAY, edges, external=("some-client", "reqwest"))
        problems = check(meta)
        self.assertEqual([p.split(" ", 1)[0] for p in problems], ["B6"])
        self.assertIn("refab-policy -> some-client -> reqwest", problems[0])

    def test_b6_io_crate_under_protocol_reaches_gate_and_policy(self):
        meta = fake_meta(TODAY, with_edge("refab-protocol", "tokio"), external=("tokio",))
        self.assertEqual(sorted(self.rules(meta)), ["B6", "B6"])

    def test_b6_dev_dependency_io_is_allowed(self):
        meta = fake_meta(TODAY, with_edge("refab-gate", ("tempfile", "dev")), external=("tempfile",))
        self.assertEqual(check(meta), [])

    def test_b6_io_crate_in_other_crates_is_allowed(self):
        meta = fake_meta(TODAY, with_edge("refab-link", "tokio"), external=("tokio",))
        self.assertEqual(check(meta), [])

    def test_every_io_crate_in_the_list_is_caught(self):
        for io in sorted(IO_CRATES):
            with self.subTest(io=io):
                meta = fake_meta(TODAY, with_edge("refab-gate", io), external=(io,))
                self.assertEqual(self.rules(meta), ["B6"])


class ClientPlatformImports(unittest.TestCase):
    """B7: client_has_no_platform_imports, on a package written to a temporary folder."""

    def run_on(self, files: dict[str, str]) -> list[str]:
        import tempfile
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for rel, text in files.items():
                path = root / CLIENT_DIR / rel
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(text, encoding="utf-8")
            return client_has_no_platform_imports(root)

    CLEAN = {
        "package.json": json.dumps({"name": "@refab/client", "devDependencies": {"@refab/protocol": "workspace:*"}}),
        "src/index.ts": "export * from './api/client.ts';\n",
        "src/api/client.ts": (
            "// The transport is injected; no window.fetch, no require('x').\n"
            "/* import x from 'react-native';\n   document.title */\n"
            "import type { PrinterId } from '@refab/protocol';\n"
            "import { TransportError } from './transport.ts';\n"
            "export const url = 'https://example';\n"
            "export function f(options: { fetch: (u: string) => void }, id: PrinterId) { options.fetch(id); }\n"
        ),
    }

    def with_file(self, rel: str, text: str) -> dict[str, str]:
        return dict(self.CLEAN, **{rel: text})

    def test_client_has_no_platform_imports_clean_package_passes(self):
        self.assertEqual(self.run_on(self.CLEAN), [])

    def test_client_has_no_platform_imports_absent_package_passes(self):
        self.assertEqual(self.run_on({}), [])

    def test_client_has_no_platform_imports_react_native_fails(self):
        problems = self.run_on(self.with_file("src/ui.ts", "\nimport { View } from 'react-native';\n"))
        self.assertEqual(len(problems), 1)
        self.assertIn("src/ui.ts:2 imports 'react-native'", problems[0])

    def test_client_has_no_platform_imports_every_platform_package_fails(self):
        for spec in ("react-native", "react-native-svg", "expo-secure-store", "@tauri-apps/api/core", "react",
                     "react-dom", "node:fs", "fs"):
            for line in (f"import x from '{spec}';", f"import '{spec}';", f"export {{ y }} from '{spec}';",
                         f"const z = await import('{spec}');", f"import type {{ T }} from '{spec}';",
                         f"import {{\n  a,\n  b,\n}} from '{spec}';"):
                with self.subTest(line=line):
                    problems = self.run_on(self.with_file("src/x.ts", line + "\n"))
                    self.assertEqual([p.split(" ", 2)[1] for p in problems], ["client-platform-imports:"], problems)

    def test_client_has_no_platform_imports_platform_globals_fail(self):
        for line in ("window.addEventListener('x', f);", "document.title = 'x';", "fetch('/v1/me');",
                     "const s = new WebSocket('wss://pc');", "localStorage.setItem('a', 'b');",
                     "process.env.X;", "const fs = require('fs');", "navigator.onLine;"):
            with self.subTest(line=line):
                self.assertTrue(self.run_on(self.with_file("src/x.ts", line + "\n")), line)

    def test_client_has_no_platform_imports_names_in_comments_and_members_pass(self):
        text = ("// window.fetch and document are not used here\n"
                "export const o = { fetch: 1, location: 2 };\n"
                "export const g = (t: { fetch: (u: string) => void }) => t.fetch('/v1');\n")
        self.assertEqual(self.run_on(self.with_file("src/x.ts", text)), [])

    def test_client_has_no_platform_imports_runtime_dependency_fails(self):
        manifest = json.dumps({"name": "@refab/client", "dependencies": {"react-native": "0.88.1"}})
        problems = self.run_on(self.with_file("package.json", manifest))
        self.assertEqual(len(problems), 1)
        self.assertIn("react-native in dependencies", problems[0])

    def test_client_has_no_platform_imports_component_file_fails(self):
        problems = self.run_on(self.with_file("src/Chip.tsx", "export const Chip = 1;\n"))
        self.assertEqual(len(problems), 1)
        self.assertIn("UI component file", problems[0])

    def test_client_has_no_platform_imports_real_package_passes(self):
        root = Path(__file__).resolve().parent.parent
        if not (root / CLIENT_DIR).is_dir():
            self.skipTest("no packages/client in this checkout")
        self.assertEqual(client_has_no_platform_imports(root), [])


if __name__ == "__main__":
    sys.exit(main(sys.argv))
