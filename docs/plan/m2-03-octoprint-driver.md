# M2-03 · The `octoprint` driver with recorded fixtures

**Milestone:** M2 · **Status:** planned · **Depends on:** M1-02 (driver interface, transports, conformance kit). Runs alongside M2-02, which may build the shared HTTP/WebSocket transports.

## Goal
A new driver module `apps/bridge/crates/drivers/octoprint` implementing `PrinterDriver` (`docs/specs/printer-driver-interface.md`) for printers run by OctoPrint, through its REST API with the API key in `X-Api-Key` and its push socket (SockJS `/sockjs/websocket`, or plain WebSocket `/sockjs/websocket` raw) for current state and temperatures, with polling of `GET /api/printer` and `GET /api/job` as a fallback. Upload with `POST /api/files/local` (multipart, `select`/`print` false), then `POST /api/files/local/{name}` `{"command":"select","print":true}`; pause/resume/cancel through `POST /api/job`; emergency stop: OctoPrint has no true emergency stop, so send `M112` through `POST /api/printer/command` only as the driver interface's emergency stop (state it in the spec, and that cancel is what Stop does normally); temperatures and home through typed controls only. Detection: OctoPrint version, the connected printer's firmware (from `GET /api/connection` / M115 if exposed), printer profile volume (`GET /api/printerprofiles`), reported as detected facts. Map OctoPrint states (`Operational`, `Printing`, `Pausing`, `Paused`, `Cancelling`, `Error`, `Offline`, `Closed`) to the normalized types with fault reasons; an uncommanded pause is a fault. OctoPrint connected to no printer is `disconnected`. Never replay a command after reconnecting (rule 2).

OctoPrint is AGPL-3.0: Refab only talks to its HTTP API. Copy nothing from OctoPrint, its plugins, Obico or Kiln, including their test fixtures: write the recorded responses by hand from OctoPrint's public REST API documentation.

If M2-02 has not built the HTTP/WebSocket transports, build only what you need inside your crate behind the transport traits and say so in the report; the orchestrator merges the two.

## Owns (may create and change)
- apps/bridge/crates/drivers/octoprint/** (new crate, add it to the workspace)
- docs/specs/printer-driver-interface.md (the `octoprint` row and a new "`octoprint` specifics" section only)
- Cargo.lock

## Must not touch
- apps/bridge/crates/driver/src/transport/** (M2-02 owns it; use it, or implement privately in your crate)
- apps/bridge/crates/core/**, gate/**, link/**, services/**, apps/mobile/**, apps/bridge/ui/**, src-tauri/**
- Any other driver

## Decisions it follows
- ADR-0004, ADR-0014, docs/licensing.md (AGPL: API only, never copied)

## Done when (proof)
- [ ] Conformance suite against a fake OctoPrint (HTTP + push socket replaying hand-written JSON): `cargo test -p refab-driver-octoprint`
- [ ] `octoprint_maps_every_state`, `octoprint_uncommanded_pause_is_a_fault`, `octoprint_no_printer_connected_is_disconnected`
- [ ] `octoprint_upload_select_and_print`, `octoprint_cancel_and_emergency_stop`
- [ ] `octoprint_detects_profile_volume_and_firmware`
- [ ] `octoprint_api_key_never_in_debug_or_logs` (captured logs)
- [ ] `octoprint_refuses_a_public_address`, `octoprint_never_follows_redirects`
- [ ] `octoprint_reconnect_never_replays_a_command`
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency checked and pinned; nothing copied from OctoPrint, Obico or Kiln
