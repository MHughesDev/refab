# M1-04 · Bridge cloud link

**Milestone:** M1 · **Status:** planned · **Depends on:** [M0-03](m0-03-packages-protocol-v0-types-token-schema.md)

## Goal
The bridge side of the hub connection: pairing, challenge auth, the outbound WebSocket, reconnect with backoff, clock offset, a bounded telemetry buffer and hello + snapshot on every connect. It hands every command to a handler (the gate) and never executes or queues one itself.

## Owns (may create and change)
- apps/bridge/crates/link/**

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- Other bridge crates
- services/**

## Implements
- [bridge-hub-protocol › Authentication and pairing](../specs/bridge-hub-protocol.md)
- [bridge-hub-protocol › Connection lifecycle](../specs/bridge-hub-protocol.md)
- [bridge-hub-protocol › Delivery rules (ADR-0003)](../specs/bridge-hub-protocol.md)

## Decisions it follows
- [ADR-0002](../decisions/0002-bridge-outbound-websocket.md)
- [ADR-0004](../decisions/0004-bridge-is-source-of-truth-for-printer-state.md)
- [ADR-0015](../decisions/0015-cloud-signed-approval-tokens-minted-at-start.md)
- [ADR-0016](../decisions/0016-command-lifetime-bounds-and-persistent-dedupe.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] Against an in-process fake hub: `pairs_with_code_and_pins_token_keys`, `connect_signs_challenge`, `hello_then_snapshot_first`
- [ ] `backoff_1s_to_60s_jittered` (paused time)
- [ ] `buffer_bounded_keeps_latest_state_per_printer`
- [ ] `clock_offset_from_pong_server_time`
- [ ] `commands_go_to_handler_only`; `no_outbound_command_queue_survives_reconnect`
- [ ] `device_key_never_logged` (tracing capture)
- [ ] Device key storage behind a trait (DPAPI implementation lands in M1-05)
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- docs/architecture/page/arch.json: the parts it builds move to `p` or `b`; rebuild the page

## Architecture parts it builds
`cloud-link`, `cl-socket`, `cl-auth`, `cl-backoff`, `cl-clock`, `cl-buffer`, `cl-snapshot`
