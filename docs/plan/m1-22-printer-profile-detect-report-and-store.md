# M1-22 · Printer profile: detect, report and store

**Milestone:** M1 · **Status:** planned · **Depends on:** [M1-03](m1-03-marlin-usb-driver-and-fake-marlin.md), [M1-07](m1-07-server-foundation-sqlite-printers-settings-files.md), [M1-19](m1-19-add-a-usb-printer-from-the.md)

## Goal
Pull everything a printer can tell about itself and keep it on the server (ADR-0033): the Marlin driver adds `M503` to `M115` (levelling state and mesh, probe offset, max feed rates and accelerations, and the build volume where reported); the bridge reports the detected capabilities to the server on connect and when they change; the server stores them in the system-owned `capabilities.*` keys and serves each printer's **effective profile** with every value's source (person, then detected, then catalog). Agents read it; only a person writes `machine.*`.

## Owns (may create and change)
- apps/bridge/crates/drivers/marlin_usb/src/** (detection only)
- apps/bridge/crates/driver/src/** (the `Capabilities` type, additive)
- apps/bridge/crates/core/src/** (reporting capabilities)
- apps/bridge/crates/gate/src/** (only: allow the read-only queries `M115`, `M503`, `M420 V` outside a job)
- packages/protocol/src/** (a capabilities report, additive) and its generated schema/TS
- packages/config-schema/src/** (new `capabilities.*` and `machine.*` keys, the effective-profile view)
- services/api/src/fleet/** (store capabilities, the profile endpoint)
- services/api/src/http/** (the profile route only)
- services/api/src/tools/** (`get_printer_profile` only, or the profile in `get_printer_status`)
- docs/specs/printers-api.md ("Machine profiles" becomes "Printer profile"), printer-driver-interface.md (Capabilities, detection), bridge-hub-protocol.md (the report), configuration.md (Printer keys), mcp-tools.md (one row)

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- apps/mobile/** (M1-21, M1-23)
- services/api/src/{jobs,policy,assistant}/**
- docs/specs other than those listed

## Implements
- [printers-api › Machine profiles](../specs/printers-api.md)
- [printer-driver-interface](../specs/printer-driver-interface.md)
- [bridge-hub-protocol](../specs/bridge-hub-protocol.md)
- [configuration › Printer](../specs/configuration.md)
- [0033-saved-projects-and-detected-printer-profiles](../decisions/0033-saved-projects-and-detected-printer-profiles.md)

## Decisions it follows
- [ADR-0004](../decisions/0004-bridge-is-source-of-truth-for-printer-state.md)
- [ADR-0011](../decisions/0011-printer-driver-trait.md)
- [ADR-0020](../decisions/0020-driver-transports-and-in-process-simulators.md)
- [ADR-0028](../decisions/0028-local-only-single-install-no-accounts.md)
- [ADR-0033](../decisions/0033-saved-projects-and-detected-printer-profiles.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] `marlin_m503_parses_levelling_probe_and_limits` against recorded replies from stock Ender 3 (Marlin 1.1.x and 2.x) and a BLTouch build
- [ ] `detection_sends_only_read_only_queries` (the fake serial device records every line)
- [ ] `gate_allows_only_listed_queries_outside_a_job`
- [ ] `capabilities_report_round_trips` (protocol)
- [ ] `server_stores_detected_capabilities_as_system`
- [ ] `effective_profile_prefers_person_then_detected_then_catalog`
- [ ] `agent_cannot_write_machine_fields` (rule 6)
- [ ] `profile_endpoint_lists_value_and_source`
- [ ] `just check`, `just schema` with no drift
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- the specs listed under Owns, in the same change
- docs/architecture/page/arch.json: the parts it builds move to `p` or `b`; rebuild the page

## Architecture parts it builds
`printer-profile`

## Notes
- Never send anything that moves, heats or writes settings (`M500`, `G29`, `M420 S1` are not queries). Detection runs only when the printer is idle.
- The catalog profile stays in the app (`printers-api.md`); the server only records which one the person picked, if any.
