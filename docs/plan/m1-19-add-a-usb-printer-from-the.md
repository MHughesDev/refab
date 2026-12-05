# M1-19 · Add a USB printer from the phone

**Milestone:** M1 · **Status:** done · **Depends on:** [M1-08](m1-08-device-hub.md), [M1-11](m1-11-android-app-pairing-assistant-chat-human.md)

## Goal
Let a person add the Ender 3 from the app: the server asks the bridge to scan (`discovery.scan`), returns the USB ports it found, and the app adds the chosen one with `POST /v1/printers` (`marlin_usb`, the port, 115200 baud), optionally with an "Ender 3 (stock)" machine profile so the temperature caps and the facts the policy checks are known. Today the tray says "Add one from the phone app" and the app has no such screen.

## Owns (may create and change)
- docs/specs/printers-api.md (new: the printer routes as built, and the scan)
- services/api/src/fleet/discovery.rs (new) and a `mod` line in fleet/mod.rs
- services/api/src/http/mod.rs (one block of routes)
- apps/mobile/src/ui/AddPrinter.ts (new), apps/mobile/src/api/**, one entry point in apps/mobile/src/ui/App.ts or Settings.ts, apps/mobile/test/**

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- apps/bridge/** (the bridge already scans)
- packages/protocol/**
- services/api/crates/policy/**
- services/api/src/tools/** and services/api/src/jobs/** (M1-18)
- tests/e2e/** (M1-12)

## Implements
- [bridge-hub-protocol › Server → bridge](../specs/bridge-hub-protocol.md)
- [bridge-hub-protocol › Bridge → server](../specs/bridge-hub-protocol.md)
- [configuration › Printer](../specs/configuration.md)
- [mcp-tools › Tools](../specs/mcp-tools.md)

## Decisions it follows
- [ADR-0004](../decisions/0004-bridge-is-source-of-truth-for-printer-state.md)
- [ADR-0021](../decisions/0021-agent-first-app-with-shared-tool-layer.md)
- [ADR-0028](../decisions/0028-local-only-single-install-no-accounts.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] `scan_returns_usb_ports_from_every_bridge`
- [ ] `scan_times_out_with_what_it_has`
- [ ] `scan_marks_ports_already_added`
- [ ] `scan_person_only_or_prepare_scope`
- [ ] `added_printer_starts_always_ask`
- [ ] `ender3_profile_sets_machine_facts`
- [ ] app tests: scan, pick a port, name, add; the profile toggle; errors shown
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- printers-api.md in the same change
- docs/architecture/page/arch.json: the parts it builds move to `p` or `b`; rebuild the page

## Architecture parts it builds
`discovery`
