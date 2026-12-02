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

# Regenerate the protocol exports (JSON Schema, TypeScript, Python)
schema:
    @echo "schema: nothing to generate yet (M0-03 adds the protocol exports)"

# Start the local dev services (Postgres 16, dev identity issuer); see docker-compose.yml
dev-up:
    docker compose up -d

# Stop the local dev services; the database stays in the db-data volume
dev-down:
    docker compose down

# Check that DATABASE_URL (default: the compose database) reaches PostgreSQL 16. Needs psql on PATH
db-check url=env('DATABASE_URL', 'postgres://refab:refab@localhost:5432/refab'):
    @psql -X -w -q -A -t -v ON_ERROR_STOP=1 -d '{{ url }}' -c "SELECT CASE WHEN current_setting('server_version_num')::int / 10000 = 16 THEN 'db-check ok: ' || version() ELSE ('db-check failed: expected PostgreSQL 16, got ' || version())::int::text END"
