# G-08 · The server: heater off in any state, one command lifetime, removed phones and printers

**Milestone:** M2 gaps · **Status:** planned · **Depends on:** M1-10, M1-17, M1-18, M2-04

## Goal
1. **Heater off is always allowed (SAFETY).** The policy engine (`services/api/crates/policy/src/engine.rs`) refuses every `SetTemperature` unless the printer is idle or paused, a target of 0 included, while the bridge gate treats a target of 0 as a stop-direction command allowed in any state. Turning a heater off only makes the printer safer: allow a target of 0 in any state (still needs the printer-control permission; still a person's or a granted agent's action as today). Align `safety-policy.md` (layer 1), `jobs-api.md` (manual controls: remove "for a target of 0 too") and add explicit unit tests.
2. **One command lifetime.** The manual controls (`set_temperature`, `home`, …) go through `app.relay.send` with no lifetime (60 s default), while pause/resume use `command_lifetime()`. Give the relay a lifetime and pass the printer's `command_lifetime()` for every command; state it in `jobs-api.md`.
3. **A removed phone's approval.** An approval given by a phone that is removed before the start token is minted is still used (`jobs/runtime.rs` reads only `approved_by_user`). Decision: refuse it at mint (the job goes back to `awaiting_approval`, with an activity entry); write it in `safety-policy.md` (layer 1, approvals) and `jobs-api.md`.
4. **Removed printers are forgotten (with G-07).** `printer.remove` is sent once; make every `config.sync` carry the complete set of the bridge's non-removed printers (the bridge forgets any absent one, per the `bridge-hub-protocol.md` text G-07 writes; if G-07's text is not merged yet, write the server half in `printers-api.md` "Removing a printer"). A printer removed while its bridge was offline is forgotten on reconnect.
5. **Allow-lists in the service; the status tool.** Move the agent allow-list filter of `list_printers`/`get_printer` from `tools/backend.rs` into the fleet service (taking a Principal). `get_printer_status`: add the current job (ID, name, state, progress) and, if a camera is configured, nothing more than `camera: true|false` (no URL in v1); fix the `mcp-tools.md` tool table row and the schema to match.

## Owns (may create and change)
- services/api/crates/policy/** (engine and tests), services/api/src/fleet/**, services/api/src/hub/dispatch.rs, services/api/src/jobs/** (runtime and tests), services/api/src/approvals/**, services/api/src/tools/{backend.rs,mod.rs,tests.rs,schemas.json}
- docs/specs/safety-policy.md ("Server policy (layer 1)" only), docs/specs/jobs-api.md (manual controls, approvals), docs/specs/printers-api.md (removing a printer), docs/specs/mcp-tools.md (`get_printer_status`)

## Must not touch
- apps/bridge/** (G-07), services/api/src/assistant/** and services/api/src/listen/** (G-09)
- Accepted ADRs

## Done when (proof)
- [ ] `heater_off_allowed_while_printing` (policy unit test and an API test), `heating_while_printing_still_refused`
- [ ] `manual_commands_use_the_printers_command_lifetime`
- [ ] `approval_from_a_removed_phone_is_refused_at_start`
- [ ] `config_sync_lists_every_printer_and_omits_removed_ones`, `printer_removed_while_offline_is_forgotten_on_reconnect` (server side: the sync sent)
- [ ] `allow_list_filter_in_fleet_service`, `get_printer_status_has_current_job`
- [ ] `just check` passes
