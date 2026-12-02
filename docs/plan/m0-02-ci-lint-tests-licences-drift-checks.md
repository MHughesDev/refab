# M0-02 · CI: lint, tests, licences, drift checks

**Milestone:** M0 · **Status:** planned · **Depends on:** [M0-01](m0-01-monorepo-scaffolding.md)

## Goal
One GitHub Actions workflow that runs the `just` recipes on every push and PR: Rust on Linux and the bridge crates also on Windows, TypeScript, Python, licence checks encoding docs/licensing.md, protocol schema drift, and the architecture page build.

## Owns (may create and change)
- .github/workflows/ci.yml
- deny.toml
- .github/license-allowlists/*
- tools/check_boundaries.py
- justfile (licences, deps, page recipes; add `deps` to `check`)

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- Any crate source

## Implements
- [licensing › Policy](../licensing.md)

## Decisions it follows
- [ADR-0013](../decisions/0013-dependency-licensing-policy.md)
- [ADR-0017](../decisions/0017-monorepo-tooling.md)
- [ADR-0018](../decisions/0018-crate-layout-and-module-boundaries.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] Workflow is green on the PR
- [ ] `cargo deny check licenses bans` passes; deny.toml allows only MIT, Apache-2.0, BSD-2/3, ISC, Zlib, MPL-2.0, Unicode-3.0/DFS, CC0, Unlicense
- [ ] A scratch branch adding a GPL crate makes `cargo deny check licenses` fail (show the output in the report; do not commit the crate)
- [ ] npm licence check over apps/mobile and apps/bridge/ui with the same allow-list
- [ ] `pip-licenses` over services/workers; GPL allowed there only (cloud, unmodified) and listed explicitly
- [ ] Windows job: `cargo test -p refab-gate -p refab-driver -p refab-driver-marlin-usb -p refab-link -p refab-bridge-core` on windows-latest
- [ ] Drift: `just schema && git diff --exit-code` (no-op until M0-03 lands)
- [ ] Boundaries: `just deps` reads `cargo metadata` and fails on any edge between our crates that the ADR-0018 table does not allow (the table encoded in tools/check_boundaries.py with a pointer to the ADR); a scratch edge `refab-gate → refab-link` makes it fail (show the output; do not commit it); `just check` runs it
- [ ] Page: `python3 docs/architecture/page/build.py /tmp/page.html` passes and the committed RefabArchitecture.html equals the build
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- docs/licensing.md "Policy" item 6 names the exact tools and allow-lists
- (no architecture parts)

## Notes
- Boundary reading of ADR-0018 (orchestrator ruling on M0-01): "all bridge crates" for refab-bridge-core includes refab-protocol and refab-config; only bridge-core names driver crates; driver crates depend on refab-driver only.
