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

# Check the crate boundaries of ADR-0018 against `cargo metadata`
deps:
    python3 tools/check_boundaries.py --self-test
    python3 tools/check_boundaries.py

# Format check, lint, all tests and the crate boundaries: what CI runs
check: fmt-check lint test deps

# Regenerate the protocol exports (JSON Schema, TypeScript, Python)
schema:
    @echo "schema: nothing to generate yet (M0-03 adds the protocol exports)"
