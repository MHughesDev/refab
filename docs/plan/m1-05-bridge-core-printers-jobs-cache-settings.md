# M1-05 · Bridge core: printers, jobs, cache, settings, secrets, keep-awake

**Milestone:** M1 · **Status:** planned · **Depends on:** [M1-01](m1-01-bridge-local-safety-gate-layer-2.md), [M1-03](m1-03-marlin-usb-driver-and-fake-marlin.md), [M1-04](m1-04-bridge-cloud-link.md)

## Goal
Wire the bridge together: one task per printer owning its driver and state, the job runner with a hash-checked cache, local settings from config.sync, the DPAPI secret store, keep-awake, after-print and failure behaviour, and the path cloud link → gate → driver.

## Owns (may create and change)
- apps/bridge/crates/core/**

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- gate, link, driver and driver crates (ask for changes)

## Implements
- [safety-policy › After-print and failure behavior (user settings)](../specs/safety-policy.md)
- [safety-policy › Bridge local gate (layer 2)](../specs/safety-policy.md)
- [bridge-hub-protocol › Message types (v0)](../specs/bridge-hub-protocol.md)
- [configuration › Bridge (control device)](../specs/configuration.md)
- [architecture › Outage mid-print](../architecture.md)

## Decisions it follows
- [ADR-0004](../decisions/0004-bridge-is-source-of-truth-for-printer-state.md)
- [ADR-0005](../decisions/0005-three-layer-safety-enforcement.md)
- [ADR-0016](../decisions/0016-command-lifetime-bounds-and-persistent-dedupe.md)
- [ADR-0018](../decisions/0018-crate-layout-and-module-boundaries.md)
- [ADR-0019](../decisions/0019-bridge-ui-tauri.md)
- [ADR-0023](../decisions/0023-auto-approve-with-cloud-and-bridge-opt-in.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] With the fake Marlin device and fake link: `prepare_downloads_and_verifies_hash`, `prepare_hash_mismatch_fails`, `start_passes_gate_then_streams`
- [ ] `cloud_disconnect_mid_print_continues` (default); `cloud_disconnect_with_pause_setting_pauses`
- [ ] `printer_unplug_pauses_and_notifies`; `after_print_cools_and_motors_off`
- [ ] `runout_is_fault_pause_with_reason`; `interrupted_usb_print_is_fault_pause` (S9: bridge restart or sleep mid-print); `fault_pause_reported_in_snapshot`
- [ ] `local_settings_reported_read_only` (printer.local_settings); `config_sync_cannot_set_allow_auto_approve`
- [ ] `no_command_reaches_driver_without_gate` (driver spy)
- [ ] `update_never_applied_while_printing`
- [ ] `secrets_never_logged` (access code and device key absent from captured logs)
- [ ] Windows CI: DPAPI round trip and SetThreadExecutionState call compile and run on windows-latest
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- apps/bridge/crates/core/Cargo.toml: direct dependencies on refab-protocol and refab-config are allowed (ruling on ADR-0018 "all bridge crates")
- docs/architecture/page/arch.json: the parts it builds move to `p` or `b`; rebuild the page

## Architecture parts it builds
`printer-manager`, `job-runner`, `config-cache`, `keep-awake`, `dpapi`
