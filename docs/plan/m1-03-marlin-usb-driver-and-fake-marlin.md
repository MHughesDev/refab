# M1-03 · marlin_usb driver and fake Marlin serial device

**Milestone:** M1 · **Status:** planned · **Depends on:** [M1-02](m1-02-printerdriver-interface-transports-conformance-kit.md)

## Goal
Drive a Marlin printer over USB serial: stream a cached G-code file with line numbers and checksums, handle ok/Resend/busy, read temperatures and capabilities, pause, resume, cancel and emergency stop. Ship a scriptable fake Marlin device and pass the conformance suite.

## Owns (may create and change)
- apps/bridge/crates/drivers/marlin_usb/**
- docs/plan/hardware-checklist-ender3.md

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- apps/bridge/crates/driver (ask for trait changes)
- Other bridge crates

## Implements
- [printer-driver-interface › Drivers (v1 order)](../specs/printer-driver-interface.md)
- [printer-integrations › USB (Marlin)](../research/printer-integrations.md)
- [printer-driver-interface › Testing](../specs/printer-driver-interface.md)

## Decisions it follows
- [ADR-0011](../decisions/0011-printer-driver-trait.md)
- [ADR-0013](../decisions/0013-dependency-licensing-policy.md)
- [ADR-0020](../decisions/0020-driver-transports-and-in-process-simulators.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] `checksum_vectors` (known lines and checksums)
- [ ] `line_numbers_sequential_and_m110_reset`
- [ ] `resend_rewinds_to_line`; `resend_outside_window_is_error`
- [ ] `busy_extends_timeout`; `silence_past_timeout_is_error` (paused time)
- [ ] `m115_parses_capabilities` (fixtures: stock Ender 3 Marlin 1.1.x and 2.x)
- [ ] `m155_reports_parsed`; `m105_fallback_without_autoreport`
- [ ] `streams_20mm_cube_to_completion` (fixture G-code) with progress events
- [ ] `pause_resume_mid_stream`; `cancel_stops_stream`
- [ ] `estop_sends_m112_ahead_of_queue`
- [ ] `host_action_pause_from_printer`
- [ ] `unplug_mid_print_emits_error`
- [ ] Conformance suite passes against the fake device
- [ ] Windows CI: `cargo test -p refab-driver-marlin-usb` on windows-latest; the real serialport transport compiles there
- [ ] serialport (MPL-2.0) is the only new non-permissive-family dependency, unmodified
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- hardware-checklist-ender3.md: the manual steps the owner runs on the real Ender 3 (M115 capture, a 20 mm cube, unplug test)
- docs/architecture/page/arch.json: the parts it builds move to `p` or `b`; rebuild the page

## Architecture parts it builds
`marlin-usb`, `marlin-impl`, `marlin-caps`, `marlin-temps`, `marlin-framing`, `marlin-flow`, `marlin-busy`, `marlin-serial`, `marlin-streamer`, `marlin-actions`, `marlin-estop`, `marlin-sim`
