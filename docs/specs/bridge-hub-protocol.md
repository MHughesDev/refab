# Bridge ↔ Device Hub protocol (draft v0)

Transport: a single **outbound WebSocket** from the bridge to `wss://<api>/hub` (ADR-0002). JSON messages. Message types are defined in Rust in `packages/protocol` and exported as JSON Schema and TypeScript (ADR-0014).

## Authentication and pairing
1. User taps "Add a PC" in the app → API issues a **pairing code** (8 characters, valid 10 minutes).
2. User enters the code in the bridge. The bridge generates an Ed25519 keypair, sends its public key + code to `/devices/pair`, and receives a **device ID** and the cloud's **approval-token public key set** (ADR-0015), which it pins. The device's private key is its long-lived **device credential**, stored with Windows DPAPI; no shared secret is issued.
3. Each WebSocket connection authenticates by signing a server challenge with the device key, which is exchanged for a short-lived session token. The hub binds the session to `account_id` + `device_id`.
4. Revoking the device in the app closes the session and invalidates the credential.

## Envelope
```json
{
  "v": 0,
  "type": "job.start",
  "id": "cmd_01J…",          // unique message ID (ULID)
  "ts": "2026-12-02T15:31:00Z",
  "expires_at": "2026-12-02T15:32:00Z",   // commands only
  "printer_id": "prn_01J…",  // when printer-scoped
  "payload": { }
}
```

## Delivery rules (ADR-0003)
- **Commands** (cloud → bridge) carry `id` and `expires_at`. `expires_at − ts` is at most 10 minutes; default 60 s (ADR-0016). The bridge:
  1. rejects if expired → `ack {status: "expired"}`, or if its lifetime exceeds the bound → `ack {status: "rejected", reason: "lifetime_too_long"}`;
  2. rejects duplicates → `ack {status: "duplicate"}`. Seen IDs are kept **on disk** for 24 h and loaded before connecting. If the store is lost, the bridge rejects every command with `ts` before its own start time;
  3. runs the local safety gate (`docs/specs/safety-policy.md`) → `ack {status: "rejected", reason}` on failure;
  4. otherwise executes → `ack {status: "accepted"}`, then `result {status: "ok" | "error"}`.
- The cloud **never re-sends** a command after reconnect. If no ack arrives before expiry, the job shows "not delivered" and the user or agent decides.
- **Events** (bridge → cloud) are at-least-once with IDs; the cloud deduplicates.

## Connection lifecycle
- On connect, the bridge sends `hello` (bridge version, OS, capabilities) then `state.snapshot` (all printers, full state). The cloud replaces its shadow copy (ADR-0004).
- Heartbeat: `ping`/`pong` every 20 s; the hub marks a device offline after 60 s without traffic. Each `pong` carries `server_time`. The bridge keeps the clock offset and refuses heat/move/start while it is unknown or over 30 s (ADR-0016).
- Reconnect with exponential backoff (1 s → 60 s, jittered).
- Telemetry while disconnected is buffered (bounded) and flushed on reconnect; only the latest state per printer is kept if the buffer fills.

## Message types (v0)
| Direction | Type | Purpose |
|---|---|---|
| B → C | `hello` | Versions, capabilities |
| B → C | `state.snapshot` | Full state of all printers |
| B → C | `printer.state` | State change (idle/printing/paused/error/offline) |
| B → C | `printer.telemetry` | Temperatures, progress, layer, ETA (rate-limited, ~1/s while printing) |
| B → C | `printer.discovered` | New printer found on USB or the network |
| B → C | `printer.local_settings` | Read-only report of `local`-owned settings, e.g. `allow_auto_approve` per printer (also part of `state.snapshot`) |
| B → C | `job.progress` / `job.finished` / `job.failed` | Job events |
| B → C | `camera.snapshot` | JPEG reference (uploaded to a presigned URL) |
| B → C | `ack` / `result` | Command responses |
| B → C | `log` | Diagnostics (opt-in level) |
| C → B | `printer.add` / `printer.update` / `printer.remove` | Configure printers. A printer access code typed in the app is relayed once inside `printer.add` and stored only on the bridge (DPAPI). The cloud never stores or logs it. Codes can also be typed into the bridge tray UI directly. |
| C → B | `job.prepare` | Download G-code (presigned URL + sha256) into the local cache |
| C → B | `job.start` | Start a prepared job. Payload carries the approval token (ADR-0015, safety policy) |
| C → B | `job.pause` / `job.resume` / `job.cancel` | Job control. `job.resume` after a fault pause carries a human approval token (safety policy, gate rule 8) |
| C → B | `printer.emergency_stop` | Halt the printer at once (driver `emergency_stop`). Never refused for clock skew or missing config |
| C → B | `printer.set_temperature` / `printer.home` / `printer.move` | Manual control (scope-gated) |
| C → B | `printer.gcode` | Raw G-code (off by default) |
| C → B | `camera.request_snapshot` / `camera.stream_start` | Camera |
| C → B | `config.sync` | Resolved settings for this device and its printers. Never contains `local`-owned fields; the bridge ignores them if present |
| C → B | `discovery.scan` | Run discovery now (from the `scan_for_printers` tool) |
| C → B | `bridge.update_available` | Prompt an update (never applied mid-print) |

## Versioning
`v` is the protocol major version. The hub supports the current and previous major. Additive fields are allowed within a version; consumers ignore unknown fields.
