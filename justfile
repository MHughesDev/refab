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

# Format check, lint and all tests: what CI runs
check: fmt-check lint test

# Regenerate the protocol exports (JSON Schema, TypeScript, Python) from the
# Rust types in packages/protocol. Idempotent: a second run changes nothing.
schema:
    cargo run -q -p refab-protocol --bin refab-protocol-schema -- packages/protocol/schema
    pnpm install --frozen-lockfile
    pnpm --filter @refab/protocol run generate
