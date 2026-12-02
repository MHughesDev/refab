# M1-02 · PrinterDriver interface, transports, conformance kit

**Milestone:** M1 · **Status:** planned · **Depends on:** [M0-01](m0-01-monorepo-scaffolding.md)

## Goal
Define the PrinterDriver trait, the normalized types, the Transport trait and the conformance suite every driver's simulator must pass.

## Owns (may create and change)
- apps/bridge/crates/driver/**
- docs/specs/printer-driver-interface.md (clarifications only)

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- Driver crates
- Other bridge crates

## Implements
- [printer-driver-interface › Printer driver interface (draft v0)](../specs/printer-driver-interface.md)
- [printer-driver-interface › Normalized types](../specs/printer-driver-interface.md)
- [printer-driver-interface › Testing](../specs/printer-driver-interface.md)

## Decisions it follows
- [ADR-0011](../decisions/0011-printer-driver-trait.md)
- [ADR-0018](../decisions/0018-crate-layout-and-module-boundaries.md)
- [ADR-0020](../decisions/0020-driver-transports-and-in-process-simulators.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] The trait matches the spec signature exactly, or the spec is changed first
- [ ] Conformance suite (`refab_driver::conformance::run(sim)`) covering connect → capabilities, a short file to completion, pause/resume, cancel, emergency stop, disconnect → Error/Offline state
- [ ] A trivial in-crate `NullPrinter` simulator passes the suite
- [ ] Injected clock: timeouts testable with paused tokio time
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- printer-driver-interface.md: Transport and conformance sections added
- docs/architecture/page/arch.json: the parts it builds move to `p` or `b`; rebuild the page

## Architecture parts it builds
`driver-iface`, `drv-connect`, `drv-events`, `drv-jobs`, `drv-control`, `drv-estop`, `drv-manual`, `drv-gcode`, `drv-camera`, `drv-caps`, `drv-state`, `drv-eventtype`, `drv-sims`
