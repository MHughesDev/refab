# M2-02 · The `moonraker` driver (Klipper) with recorded fixtures

**Milestone:** M2 · **Status:** planned · **Depends on:** M1-02 (driver interface, transports, conformance kit)

## Goal
A new driver module `apps/bridge/crates/drivers/moonraker` implementing `PrinterDriver` (`docs/specs/printer-driver-interface.md`) for Klipper printers through Moonraker: HTTP (`RequestTransport`) for upload and commands, WebSocket JSON-RPC (`MessageTransport`) for subscriptions to printer objects (`print_stats`, `heater_bed`, `extruder`, `toolhead`, `virtual_sdcard`, `webhooks`, `idle_timeout`, `pause_resume`), optional API key in `X-Api-Key`. Upload with `POST /server/files/upload` then start with `POST /printer/print/start`; pause/resume/cancel; emergency stop via `POST /printer/emergency_stop`; set temperature and home only through the driver interface's typed controls (never arbitrary G-code from outside: raw G-code only where the interface allows and the gate already scanned it). Detection: Klipper/Moonraker versions, kinematics and build volume from `configfile` `stepper_*` `position_max`/`position_min`, heater `max_temp` (reported as a detected fact, not a cap), `machine.system_info` for a stable identity. Map Klipper states (`standby`, `printing`, `paused`, `complete`, `cancelled`, `error`, `webhooks.state` `shutdown`/`error`/`startup`) to the normalized types, with fault reasons; a pause Refab did not command is a fault (same rule as marlin_usb, M1-05 notes). Reconnects: a lost socket is `disconnected`, never a replay of an old command (rule 2).

Implement the HTTP and WebSocket transports if they are not built yet (check `crates/driver/src/transport`), behind the interface, with timeouts, no redirects, and refusal of any non-private address (the address check is the bridge's; expose it as one function the core can call too). Header values (the API key) never appear in `Debug` or logs.

## Owns (may create and change)
- apps/bridge/crates/drivers/moonraker/** (new crate, add it to the workspace)
- apps/bridge/crates/driver/src/transport/** (HTTP and WebSocket transports, only if missing or incomplete)
- docs/specs/printer-driver-interface.md (the `moonraker` row and a new "`moonraker` specifics" section; the transport lines)
- Cargo.lock

## Must not touch
- apps/bridge/crates/core/**, gate/**, link/** (registration of the driver in the core is M2-04's; say in your report exactly what M2-04 must call)
- services/**, apps/mobile/**, apps/bridge/ui/**, src-tauri/**
- Any other driver

## Implements
- printer-driver-interface.md (all of it, for this driver), and its Conformance suite

## Decisions it follows
- ADR-0004 (the bridge is the source of truth for printer state), ADR-0014 (Rust), docs/licensing.md (Moonraker is GPL-3.0: talk to its HTTP API only, copy nothing; recorded fixtures are our own captures of JSON responses, written by hand from Moonraker's public API documentation, not copied from its test files)

## Done when (proof)
- [ ] The driver passes the conformance suite against a fake Moonraker (HTTP + WebSocket test server replaying recorded JSON): `cargo test -p refab-driver-moonraker`
- [ ] `moonraker_maps_every_klipper_state`, `moonraker_uncommanded_pause_is_a_fault`, `moonraker_shutdown_is_an_error_with_its_message`
- [ ] `moonraker_upload_then_start`, `moonraker_cancel_and_emergency_stop`
- [ ] `moonraker_detects_build_volume_and_heater_limits`
- [ ] `moonraker_api_key_never_in_debug_or_logs` (captured logs)
- [ ] `moonraker_refuses_a_public_address`, `moonraker_never_follows_redirects`
- [ ] `moonraker_reconnect_never_replays_a_command`
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency checked (docs/licensing.md), version pinned; no code copied from Moonraker, Kiln, Obico or OctoPrint
