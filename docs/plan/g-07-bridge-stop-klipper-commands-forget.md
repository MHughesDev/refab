# G-07 · The bridge: Stop never waits for a scan, Klipper's own commands are checked, a removed printer is forgotten

**Milestone:** M2 gaps · **Status:** planned · **Depends on:** M2-02, M2-04, M2-06

## Goal
Three safety gaps in the bridge (CLAUDE.md rules 1-3), found in review:
1. **Stop never waits for a scan.** The link handles one frame at a time (`apps/bridge/crates/link/src/link.rs`, `on_text` awaits the handler), and the core scans a `job.start`'s G-code while holding the gate lock (`core/src/core.rs`, `lock(&self.inner.gate).check(...)` inside `blocking`). A Stop for another printer, from the hub or the tray (`src-tauri/src/stop.rs` uses the same `core.handle`), waits behind the scan. Make stop-direction commands (`printer.stop`, `job.cancel`, heater off, the kill switch) never wait for another command's scan: scan outside the gate lock (the file is content-addressed and immutable) and take the lock only for the short final checks, and have the link not block later frames on a slow handler (e.g. hand job.start to a per-printer task while stop-direction frames are handled at once; ordering per printer preserved). Duplicate/expiry checks stay exactly-once.
2. **Klipper's own commands are checked (ADR-0050, written first by you in its own commit).** The gate's scan reads only G and M codes (`gate/src/scan.rs`), so `SET_HEATER_TEMPERATURE HEATER=extruder TARGET=999`, `TEMPERATURE_WAIT`, a chamber heater set by name, and macros (`START_PRINT EXTRUDER=…`) pass in job files and raw lines. The orchestrator's decision, to record in ADR-0050 (MADR, status Accepted, "the owner gave the orchestrator authority for decisions like this one"):
   - Klipper extended commands are parsed (`NAME KEY=VALUE …`, case-insensitive) in job files and raw lines for every driver (a Marlin printer never sees them; a word the firmware doesn't know is refused anyway).
   - `SET_HEATER_TEMPERATURE` and `TEMPERATURE_WAIT`: `HEATER`/`SENSOR` `extruder`, `extruder1`… against the nozzle cap, `heater_bed` against the bed cap; any other heater (a chamber, `heater_generic`) refused like M141 (chamber heat refused in v1); a missing or unparsable target refused.
   - A short allow-list of extended commands with no heat or motion risk beyond ordinary G-code (`EXCLUDE_OBJECT_DEFINE`, `EXCLUDE_OBJECT_START`, `EXCLUDE_OBJECT_END`, `EXCLUDE_OBJECT`, `SET_PRINT_STATS_INFO`, `SET_PRESSURE_ADVANCE`, `SET_VELOCITY_LIMIT` within the printer's max speed and acceleration if known, `M486`-like object labels, `BED_MESH_PROFILE LOAD=`, `SET_GCODE_OFFSET Z=` within ±2 mm, `SET_FAN_SPEED`, `RESPOND`, `SET_IDLE_TIMEOUT`); write the exact list in `safety-policy.md`.
   - Any other extended command or macro is refused unless the person has allowed it by name for this printer: a new person-only safety key `safety.allowed_macros` (list of names, default `[]`), set only through human-only UI (configuration.md "Setting classes": `safety`, user, never an agent, never a proposal). A macro allowed by name still has every numeric parameter whose name contains `TEMP`, `EXTRUDER`, `HOTEND`, `NOZZLE` checked against the nozzle cap and `BED` against the bed cap, and `CHAMBER` refused if above 0.
   - The Moonraker driver's own check (`drivers/moonraker`) also uses the user's caps, not only Klipper's `max_temp`.
   - Add the key to `packages/config-schema` (and its JSON schema export) with tests; the UI to edit it is G-09's (the window's printer safety settings; not in this package).
3. **A removed printer is forgotten.** `printer.remove` is sent once and never again; a printer removed while the bridge was offline stays configured on the bridge, connected, with its key. Make `config.sync` the complete set of the bridge's printers (`bridge-hub-protocol.md` "Delivery rules"/config.sync): the bridge disconnects and forgets (driver stopped, stored key deleted from the DPAPI store, cache dropped) any printer absent from a `config.sync`. The server side (G-08) sends every non-removed printer in each sync; coordinate by the spec text you write (bridge forgets absent printers; an empty list forgets all).

## Owns (may create and change)
- apps/bridge/crates/link/**, apps/bridge/crates/core/**, apps/bridge/crates/gate/**, apps/bridge/crates/drivers/moonraker/** (its temperature check only)
- packages/config-schema/** (the `safety.allowed_macros` key only) and the generated schema/TS it exports
- docs/decisions/0050-klipper-extended-commands-in-the-gate.md (new)
- docs/specs/safety-policy.md ("Bridge local gate" and the raw G-code list only), docs/specs/bridge-hub-protocol.md (Delivery rules, config.sync), docs/specs/printer-driver-interface.md (moonraker specifics), docs/specs/configuration.md (the new key only)

## Must not touch
- services/** (G-08 owns the server policy, fleet and jobs), apps/bridge/ui/** and apps/mobile/** (G-09)
- Accepted ADRs

## Done when (proof)
- [ ] `stop_for_another_printer_does_not_wait_for_a_scan` (core; a scan held artificially long, a Stop for printer B completes first), `link_handles_a_stop_while_a_start_is_being_checked`, duplicates and expiry still exactly-once
- [ ] `klipper_set_heater_temperature_checked_against_caps`, `klipper_chamber_heater_refused`, `klipper_unknown_macro_refused`, `klipper_allowed_macro_temperatures_checked`, `klipper_allow_list_passes`, for job files and raw lines
- [ ] `config_sync_forgets_absent_printers` (driver stopped, key deleted)
- [ ] `just check` passes
