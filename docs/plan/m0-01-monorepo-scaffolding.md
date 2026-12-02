# M0-01 · Monorepo scaffolding

**Milestone:** M0 · **Status:** done · **Depends on:** nothing

## Goal
Create the empty workspaces and every crate and package of ADR-0018, each compiling with one smoke test, plus the root `justfile`, toolchain pins and ignore files, so later packages only fill in code.

## Owns (may create and change)
- Cargo.toml (workspace)
- rust-toolchain.toml
- justfile
- .gitignore
- .editorconfig
- package.json, pnpm-workspace.yaml, .nvmrc
- pyproject.toml (uv workspace), .python-version
- packages/protocol, packages/config-schema (skeleton crates)
- services/api, services/api/crates/policy (skeletons)
- services/workers (uv package skeleton)
- apps/bridge/crates/{gate,driver,link,core,drivers/marlin_usb} (skeletons)
- apps/mobile, apps/bridge/ui, packages/protocol/ts (empty pnpm packages)
- README.md (layout section only)

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- apps/bridge/src-tauri (created in M1-06)
- docs/specs

## Implements
- (no specification section; tooling)

## Decisions it follows
- [ADR-0001](../decisions/0001-modular-monolith-with-workers-and-edge-bridge.md)
- [ADR-0014](../decisions/0014-languages-rust-core-python-workers-typescript-ui.md)
- [ADR-0017](../decisions/0017-monorepo-tooling.md)
- [ADR-0018](../decisions/0018-crate-layout-and-module-boundaries.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] `cargo build --workspace` and `cargo test --workspace` pass; each crate has one `smoke` test
- [ ] `cargo metadata` lists exactly the crates in ADR-0018 with the names given there, except `refab-bridge`, which M1-06 adds
- [ ] `pnpm install --frozen-lockfile && pnpm -r test` pass (each package has a trivial test)
- [ ] `uv sync && uv run pytest` passes in services/workers
- [ ] `just check` runs format, lint (clippy -D warnings) and all tests, and passes
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- README.md "Planned repository layout" matches what exists
- (no architecture parts)

## Notes
- No dependencies beyond what the skeletons need (serde, tokio where a crate will need them is fine).
