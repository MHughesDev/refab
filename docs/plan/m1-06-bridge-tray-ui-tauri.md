# M1-06 · Bridge tray UI (Tauri)

**Milestone:** M1 · **Status:** planned · **Depends on:** [M1-05](m1-05-bridge-core-printers-jobs-cache-settings.md)

## Goal
The tray app: hosts the bridge core, starts with Windows, and shows pairing-code entry, printers and status, local access-code entry, the per-printer "Allow auto-approve" box (off, and greyed until M2 when the cloud can mint standing tokens) and logs.

## Owns (may create and change)
- apps/bridge/src-tauri/**
- apps/bridge/ui/**
- Cargo.toml (the `apps/bridge/src-tauri` member line only)

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- apps/bridge/crates/**

## Implements
- [architecture › 3. Components](../architecture.md)
- [bridge-hub-protocol › Authentication and pairing](../specs/bridge-hub-protocol.md)

## Decisions it follows
- [ADR-0019](../decisions/0019-bridge-ui-tauri.md)
- [ADR-0023](../decisions/0023-auto-approve-with-cloud-and-bridge-opt-in.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] vitest component tests: pairing form validation (8 characters), access code field never echoed to logs, `allow_auto_approve_defaults_off_and_needs_a_click`
- [ ] Rust command handlers unit-tested
- [ ] Windows CI builds an unsigned installer artifact
- [ ] npm licence check passes
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- docs/architecture/page/arch.json: the parts it builds move to `p` or `b`; rebuild the page

## Architecture parts it builds
`tray-ui`
