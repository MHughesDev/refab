# Monorepo tooling: native workspaces and a `just` task file

## Status
Accepted (2026-12-02)

## Context and Problem Statement
The repository holds Rust crates, two TypeScript/React apps and Python workers (ADR-0014). One developer, helped by agents, must build, test and license-check all of it locally and in CI with as little tooling as possible.

## Decision Drivers
- D5 solo-operable: few tools, each standard for its language
- Agents must be able to run any package's tests with one obvious command
- CI must stay simple and cacheable

## Considered Options
- Native workspaces (Cargo, pnpm, uv) + a `just` task file
- Nx or Turborepo over everything
- Bazel or Buck2
- Make

## Decision Outcome
Chosen option: **native workspaces + `just`**, because each language keeps its own standard tool, caching is already good per language, and the task file is a plain list of commands an agent can read.

- One Cargo workspace at the root for every Rust crate (layout in ADR-0018).
- One pnpm workspace for `apps/mobile`, `apps/bridge/ui` and the generated `packages/protocol/ts`.
- One uv workspace for `services/workers`.
- A root `justfile` with `just check` (format, lint, test for everything), plus `just test-rust`, `just test-ts`, `just test-py`, `just schema` (regenerate protocol exports), `just licenses`, `just page` (rebuild the architecture page). `just` is a developer tool (CC0), never shipped. CI calls the same recipes.
- Rust toolchain pinned with `rust-toolchain.toml`. Node and pnpm pinned with `packageManager` and `.nvmrc`. Python pinned with `.python-version`.

### Consequences
- Good: Nothing to learn beyond each language's standard tools; `just --list` documents the tasks.
- Good: CI jobs map one-to-one onto recipes.
- Bad: No cross-language build graph. Generated TypeScript and Python are checked for drift in CI instead (`just schema` then `git diff --exit-code`).
