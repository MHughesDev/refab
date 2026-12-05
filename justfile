# Refab task file (ADR-0017). `just --list` shows every recipe.
# CI calls the same recipes. Recipes are plain commands so they run on
# Linux and on Windows (PowerShell).

set windows-shell := ["powershell.exe", "-NoLogo", "-NoProfile", "-Command"]

# List the recipes
default:
    @just --list

# Format all Rust code
fmt:
    cargo fmt --all

# Check Rust formatting without changing files
fmt-check:
    cargo fmt --all --check

# Run clippy on every crate and target; any warning fails
clippy:
    cargo clippy --workspace --all-targets -- -D warnings

# Lint: format check and clippy
lint: fmt-check clippy

# Run the Rust tests
test-rust:
    cargo test --workspace

# Run the TypeScript package tests
test-ts:
    pnpm install --frozen-lockfile
    pnpm -r test

# Run the Python worker tests
test-py:
    uv run --locked pytest

# Run every test
test: test-rust test-ts test-py

# The workers folder of the Windows install, target/workers (P1-05): the
# embeddable CPython (runtime.toml, checked), refab_workers and its locked
# win_amd64 wheels; then the native-file licence check over all of it, with
# its list in target/workers/licences-native.md. Runs on any OS (uv installs
# the Windows wheels); tauri.conf.json bundles the folder as <install>\workers.
# Build the workers folder (target/workers) and check its native licences
workers-package:
    uv run --no-project --python 3.13 python services/workers/packaging/package.py --out target/workers
    uv run --no-project --python 3.13 python .github/license-allowlists/check_licenses.py native target/workers --out target/workers/licences-native.md

# Smoke run of the no-op worker on the packaged runtime (after workers-package)
[windows]
workers-smoke:
    uv run --no-project --python 3.13 python services/workers/packaging/smoke.py --python target/workers/python/python.exe

# The packaged runtime is Windows only: this runs the development Python.
# Smoke run of the no-op worker
[unix]
workers-smoke:
    uv run --locked python services/workers/packaging/smoke.py

# Build the Android test APK (apps/mobile; Linux or macOS, JDK 17+, ANDROID_HOME):
# the release variant, with the JS bundle inside so it runs without Metro,
# signed with the template's debug key (for testing, never for the Play Store)
mobile-apk:
    pnpm install --frozen-lockfile
    pnpm --filter @refab/mobile bundle-modules
    pnpm --filter @refab/mobile expo:prebuild
    apps/mobile/android/gradlew -p apps/mobile/modules/refab-pinned-http/jvm-test test
    apps/mobile/android/gradlew -p apps/mobile/android assembleRelease

# The pairing QR decoder's tests on a plain JVM (apps/mobile/modules/refab-qr-scan,
# ADR-0051), with the Gradle wrapper `just mobile-apk` made; CI: the android-apk job
mobile-qr-test:
    apps/mobile/android/gradlew -p apps/mobile/modules/refab-qr-scan/jvm-test test

# The bridge crates' tests (CI runs these on Windows as well as Linux)
test-bridge:
    cargo test -p refab-gate -p refab-driver -p refab-driver-marlin-usb -p refab-driver-moonraker -p refab-driver-octoprint -p refab-link -p refab-bridge-core

# The tray app's unsigned Windows installer (NSIS) with the refab-api server
# as its sidecar and the workers folder (workers-package) as a resource:
# target/release/bundle/nsis/*-setup.exe (apps/bridge/README.md)
[windows]
tray-installer: workers-package
    cargo build --locked --release -p refab-api
    Copy-Item target/release/refab-api.exe apps/bridge/src-tauri/binaries/refab-api-x86_64-pc-windows-msvc.exe
    pnpm install --frozen-lockfile
    uv run --no-project --python 3.13 python tools/release/release.py install-notices --workers target/workers --out target/notices/THIRD-PARTY-NOTICES.txt
    cd apps/bridge/src-tauri; node ../ui/node_modules/@tauri-apps/cli/tauri.js build --bundles nsis --config tauri.installer.conf.json -- --locked; exit $LASTEXITCODE

# The tray installer is built on Windows only (apps/bridge/README.md)
[unix]
tray-installer:
    @echo "The tray installer is built on Windows only: see apps/bridge/README.md." >&2; exit 1

# Fuzz the remote link's knock and record parsers for `seconds` each
# (cargo-fuzz, nightly; remote-link.md "Security requirements").
# `record_body` reaches the record parser past decryption.
fuzz-link seconds="60":
    cd packages/link/fuzz && cargo +nightly fuzz run knock -- -max_total_time={{seconds}}
    cd packages/link/fuzz && cargo +nightly fuzz run record -- -max_total_time={{seconds}}
    cd packages/link/fuzz && cargo +nightly fuzz run record_body -- -max_total_time={{seconds}}

# Check the crate boundaries of ADR-0018 against `cargo metadata`
deps:
    python3 tools/check_boundaries.py --self-test
    python3 tools/check_boundaries.py

# Unit tests of the engine pack and OCP wheel build tools (P1-15): the licence
# list, the PE import reader, the overlay patches and the assembly, on fixtures
engine-pack-selftest:
    python3 -m unittest discover -s tools/engine-pack/tests -t tools/engine-pack/tests
    python3 -m unittest discover -s tools/ocp-wheel/tests -t tools/ocp-wheel/tests

# The Google Play listing's text against Play's limits and its promises (M4-01;
# docs/store/play-listing.md), with the checker's own unit tests
store-check:
    python3 docs/store/check_listing.py --self-test
    python3 docs/store/check_listing.py

# Format check, lint, all tests, the crate boundaries and the build-tool tests: what CI runs
check: fmt-check lint test deps engine-pack-selftest store-check

# Regenerate the protocol exports (JSON Schema, TypeScript, Python) from the
# Rust types in packages/protocol. Idempotent: a second run changes nothing.
schema:
    cargo run -q -p refab-protocol --bin refab-protocol-schema -- packages/protocol/schema
    cargo run -q -p refab-config --bin refab-config-schema -- packages/config-schema/schema
    pnpm install --frozen-lockfile
    pnpm --filter @refab/protocol run generate
    uvx --from datamodel-code-generator==0.107.0 datamodel-codegen \
        --input packages/protocol/schema/protocol.schema.json --input-file-type jsonschema \
        --output services/workers/src/refab_workers/protocol/models.py \
        --output-model-type pydantic_v2.BaseModel --target-python-version 3.13 \
        --formatters builtin --disable-timestamp --use-annotated --field-constraints \
        --use-standard-collections --use-union-operator --use-field-description \
        --use-schema-description --use-tag-as-union-variant-name

# Check every dependency licence against docs/licensing.md (Rust, npm, Python)
licenses: licenses-selftest licenses-rust licenses-npm licenses-py licenses-native

alias licences := licenses

# Unit tests of the licence checker
licenses-selftest:
    python3 .github/license-allowlists/check_licenses.py --self-test

# Rust: deny.toml equals the allow-list; cargo-deny licences, bans and sources
licenses-rust:
    python3 .github/license-allowlists/check_licenses.py deny-sync deny.toml
    cargo deny --locked check licenses bans sources

# npm: apps/mobile and apps/bridge/ui (distributed), permissive allow-list only
licenses-npm:
    pnpm install --frozen-lockfile
    python3 .github/license-allowlists/check_licenses.py npm -- pnpm --filter @refab/mobile --filter @refab/bridge-ui licenses list --json

# Python: services/workers (Windows install); GPL never; LGPL only for Open CASCADE
licenses-py:
    uv sync --locked --all-packages
    python3 .github/license-allowlists/check_licenses.py python -- uvx --from pip-licenses==5.5.5 pip-licenses --python .venv/bin/python --format=json --from=all

# Native files (ADR-0034): every DLL and .pyd of the workers' locked win_amd64
# wheels against services/workers/packaging/reviewed-licences.toml. The
# runtime's own files are checked with them in workers-package (Windows CI).
# Native files: the workers' wheels' DLLs and .pyd against the reviewed list
licenses-native:
    uv run --no-project --python 3.13 python services/workers/packaging/package.py --wheels-only --out target/workers-wheels
    python3 .github/license-allowlists/check_licenses.py native target/workers-wheels

# Android APK (apps/mobile): the Java and Kotlin (Maven) modules in the app's
# release runtime classpath, each POM's licence against permissive.txt; GPL,
# LGPL, AGPL and unknown fail. Needs the Android SDK and the prebuilt
# apps/mobile/android, so run it after `just mobile-apk` (CI: the android-apk
# job). Not part of `just licenses`.
# Android: the APK's Maven dependencies' licences (after mobile-apk)
licenses-android:
    python3 .github/license-allowlists/check_licenses.py gradle --notices apps/mobile/src/notices/maven.json -- apps/mobile/android/gradlew -p apps/mobile/android -q -I "{{justfile_directory()}}/.github/license-allowlists/maven-poms.init.gradle" -Prefab.pomProject=:app -Prefab.pomConfiguration=releaseRuntimeClasspath refabMavenPoms

# The same Maven modules written to apps/mobile/src/notices/maven.json, the
# Android half of the phone's notices screen (docs/licensing.md item 7); then
# run `pnpm --filter @refab/mobile run notices`. Needs what licenses-android needs.
# Android: write the APK's Maven modules for the phone's notices screen
android-notices:
    python3 .github/license-allowlists/check_licenses.py gradle --write-notices apps/mobile/src/notices/maven.json -- apps/mobile/android/gradlew -p apps/mobile/android -q -I "{{justfile_directory()}}/.github/license-allowlists/maven-poms.init.gradle" -Prefab.pomProject=:app -Prefab.pomConfiguration=releaseRuntimeClasspath refabMavenPoms

# Rebuild the architecture page (docs/architecture/page/RefabArchitecture.html)
page:
    cd docs/architecture/page && python3 build.py

# Build the architecture page and check the committed page equals the build
page-check:
    #!/usr/bin/env bash
    set -euo pipefail
    out="$(mktemp)"
    trap 'rm -f "$out"' EXIT
    cd docs/architecture/page
    python3 build.py "$out"
    cmp "$out" RefabArchitecture.html
    echo "page-check ok: RefabArchitecture.html equals the build"

# docs/specs/releases.md: the version files agree, the workflows' actions are
# pinned and their permissions minimal, and the release tools' tests pass.
# Release checks: version files, workflow pins and permissions, tools/release tests
release-check:
    uv run --no-project python tools/release/release.py check
    uv run --no-project python tools/release/release.py lint-workflows
    uv run --no-project python -m unittest discover -s tools/release/tests -t tools/release/tests

# On main with a clean tree: bumps every version file, moves CHANGELOG.md's
# Unreleased notes under X.Y.Z, commits, and tags vX.Y.Z. You push both
# (`git push origin main vX.Y.Z`); the tag starts .github/workflows/release.yml.
# Make release X.Y.Z: bump the version files and CHANGELOG, commit, tag vX.Y.Z
release version: release-check
    uv run --no-project python tools/release/release.py bump {{version}}
