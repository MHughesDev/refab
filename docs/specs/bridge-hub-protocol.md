# Bridge ↔ Device Hub protocol (draft v0)

The **hub** is the Device Hub inside the server (`refab-api`) on the same PC. The tray app starts the server as a child process and hosts the bridge core (ADR-0028). Transport: a single **outbound WebSocket** from the bridge to the server on the loopback address, `ws://127.0.0.1:<port>/hub` (ADR-0002). The bridge never listens and never connects anywhere else for this protocol. JSON messages. Message types are defined in Rust in `packages/protocol` and exported as JSON Schema and TypeScript (ADR-0014).

## Authentication and pairing
1. The tray asks the server it supervises for a **pairing code** (8 characters, valid 10 minutes) over its supervision channel (the child process's pipes) and hands it to the bridge core. Nobody types it. The tray also reads the server's **approval-token public key set** over that channel.
2. The bridge generates an Ed25519 keypair, sends its public key + code to `/devices/pair`, and receives a **device ID** and the server's approval-token public key set (ADR-0015). It pins that key set only if it equals the one the tray read from the server; otherwise it stores nothing. The device's private key is its long-lived **device credential**, stored with Windows DPAPI; no shared secret is issued.
3. Each WebSocket connection authenticates by signing a server challenge with the device key, which is exchanged for a short-lived session token. The hub binds the session to `account_id` + `device_id`. `account_id` is a fixed ID for this install: there are no accounts, but the field and its encoding are kept.
4. Removing the bridge's pairing in the tray closes the session and invalidates the credential.
5. Every request and the WebSocket go to a loopback address (`127.0.0.1`). Plain `ws://` and `http://` are allowed only to a loopback address. The hub's endpoints (`/devices/…`, `/hub`) are served only on 127.0.0.1, never on the local-network listener the phones use. The hub checks the peer address of every request itself and answers `404` to any peer that is not loopback, and to any request carrying an `Origin` header (a web page in a browser on the PC), whatever listener it came in on.

### Requests
Every request is made by the bridge (outbound only), to the server's base URL on the loopback address, `http://127.0.0.1:<port>` (the port the tray got from the server it started), with a JSON body. The types are in `refab-protocol` (module `pairing`). The bridge refuses plain `http`/`ws` except to a loopback address.

| Step | Request | Answer (`200`) |
|---|---|---|
| Pair | `POST /devices/pair` `{code, public_key, name?}` | `{device_id, token_keys}` |
| Challenge | `POST /devices/challenge` `{device_id}` | `{challenge}` |
| Session | `POST /devices/session` `{device_id, challenge, signature}` | `{session_token}` |
| Connect | `GET /hub`, WebSocket upgrade with header `Authorization: Bearer <session_token>` | `101`, then the messages below |

| Field | Type | Rule |
|---|---|---|
| `code` | secret string | The pairing code: 8 Crockford base-32 characters (`0`–`9`, `A`–`Z` without `I`, `L`, `O`, `U`), upper case. Valid 10 minutes, single use. The tray hands it to the bridge; the bridge still upper-cases it and drops spaces and hyphens before sending. Redacted in every log. |
| `public_key` | string | The device's Ed25519 public key, 64 lower-case hex characters. |
| `name` | string, optional | The PC's name as shown in the app and the tray, 1–64 characters. |
| `device_id` | entity ID `dev_…` | The paired device. |
| `token_keys` | key set | The approval-token key set ("Approval token", "Key set"). The bridge pins it with its device key and device ID. It refuses an empty set, a duplicate `kid`, an invalid key, or a set that differs from the one the tray read from the server, and then stores nothing. |
| `challenge` | string | 32 random bytes as 64 lower-case hex characters. Single use, valid 60 s, bound to the `device_id` that asked for it. |
| `signature` | string | Ed25519 signature, 128 lower-case hex characters, over `str("refab.device_auth.v0") ‖ str(device_id) ‖ str(challenge)` (`str` as in "Canonical encoding"). The hub verifies it strictly against the paired public key. |
| `session_token` | secret string | Single use, valid 60 s, good for one WebSocket upgrade. The hub binds that connection to the device's `account_id` and `device_id`. Redacted in every log. |

Pairing codes, challenges and session tokens live only in the hub's memory (a server restart voids them) and are never logged. Removing a pairing (step 4) also voids the device's outstanding challenges and session tokens. `rate_limited` is answered after 10 refused pairing attempts within a minute, until that minute has passed.

A refused request is answered `4xx` with `{error, message?}`. An upgrade with a missing, used or expired session token is refused `401`. `error` is one of:

| `error` | When | The bridge |
|---|---|---|
| `malformed` | The body did not parse | Pairing fails; a connect is retried with backoff |
| `invalid_code` | The pairing code is unknown, expired or used (not told apart) | Asks the tray for a new code |
| `rate_limited` | Too many attempts | Pairing fails; a connect is retried with backoff |
| `revoked` | The device is unknown or was revoked | Stops reconnecting and asks the person at the PC to pair again in the tray |
| `challenge_invalid` | The challenge is unknown, expired, used or for another device | Retries with backoff and a new challenge |
| `bad_signature` | The signature does not verify | Retries with backoff and a new challenge |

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

| Field | Type | Rule |
|---|---|---|
| `v` | integer | Protocol major version, `0` here. Any other value fails to parse. |
| `type` | string | One of the types in "Message types (v0)". An unknown type fails to parse. |
| `id` | message ID | Unique per message. Commands use the prefix `cmd`, `pong` uses `hub`, bridge messages use `evt`. |
| `ts` | timestamp | When the sender created the message. |
| `expires_at` | timestamp | **Required on every command** (every S → B type except `pong`). Not sent on other messages; ignored if present. |
| `printer_id` | printer ID | **Required** on printer-scoped types, **absent** on device-scoped types, optional on `ack`, `result` and `log` (the "Scope" column in "Payloads (v0)"). A message that breaks this fails to parse (`pong` has no `printer_id`; one sent there is ignored as an unknown field). |
| `payload` | object | Always present; `{}` when the type has no fields. |

Unknown fields are ignored everywhere (see Versioning). Unknown values of an enumerated field fail to parse, as does a missing required field. A command that fails to parse is acked `rejected` with reason `malformed` when its `id` can still be read.

## Delivery rules (ADR-0003)
- **Commands** (server → bridge) carry `id` and `expires_at`. `expires_at − ts` is at most 10 minutes; default 60 s (ADR-0016). The bridge:
  1. rejects if expired → `ack {status: "expired"}`, or if its lifetime exceeds the bound → `ack {status: "rejected", reason: "lifetime_too_long"}`;
  2. rejects duplicates → `ack {status: "duplicate"}`. Seen IDs are kept **on disk** for 24 h and loaded before connecting. If the store is lost, the bridge acks `duplicate` for every command with `ts` before its own start time, and for any command it cannot record, except stop-direction commands that have not expired (safety policy, gate rule 2). The server treats a `duplicate` ack as "not run": the command is never re-sent, and a job that still needs it gets a fresh command after the policy is re-checked;
  3. runs the local safety gate (`docs/specs/safety-policy.md`) → `ack {status: "rejected", reason}` on failure;
  4. otherwise executes → `ack {status: "accepted"}`, then `result {status: "ok" | "error"}`.
- **Order and stops (G-07).** The bridge hands each command to its core as it arrives, in the order read, and never makes a stop-direction command (`job.pause`, `job.cancel`, `printer.emergency_stop`, `printer.set_temperature` to 0) wait for another command: it is checked, acked and run at once, whatever is still being checked for any printer (a `job.start`'s G-code scan can take seconds). Other commands keep their order: those for one printer are checked one after another in arrival order, and a device-scoped command (`config.sync`, `discovery.scan`, `discovery.probe`, `bridge.update_available`) is checked after every earlier command that is not stop-direction and before every later one; commands for different printers do not wait for each other. A heat, move, start, resume or raw G-code command received before a stop-direction command for the same printer but checked after the stop was accepted is refused `not_allowed` (safety policy, "Bridge local gate"). Acks go out in the order the checks finish, each naming its `command_id`. Rules 1–4 above apply to each command when it is checked.
- **`config.sync` is the whole set of the bridge's printers (G-07).** Every printer the bridge has configured that is not in an applied `config.sync`'s `printers` is forgotten at once: its driver is stopped and disconnected, its stored access code is deleted from the DPAPI store, its cached job files, local settings ("Allow auto-approve"), interruption record and registry entry are dropped, exactly as for `printer.remove`. An empty `printers` list forgets every printer. A printer that has a job when it is forgotten has the job cancelled on the printer and its heaters turned off first. A `config.sync` that is not applied (an older `config_version`, `stale`) forgets nothing. A printer added by `printer.add` on the current connection is not forgotten by a `config.sync` until one names it: the server may have built a sync before it stored the printer (a network printer is stored only after the bridge's check), and commands run as they come, so that sync can arrive after the add. When the connection drops, these pending adds are no longer protected, so the first `config.sync` on the next connection forgets any the server did not keep. So a `printer.remove` the bridge missed (it was offline) takes effect with the next `config.sync`, which the hub sends on every connect. The server includes every printer of the device that is not removed in every `config.sync` it sends (G-08).
- The server **never re-sends** a command after reconnect. If no ack arrives before expiry, the job shows "not delivered" and the user or agent decides.
- **Events** (bridge → server) are at-least-once with IDs; the server deduplicates: it keeps each bridge message `id` it has handled, per device, for 24 h and drops a message whose `id` it already holds.
- **Ack tracking.** The hub records every command it wrote to a session with its ID and expiry, and matches each `ack` and `result` to it by `command_id` and device, whichever session of that device carries it (acks buffered over a reconnect still count). A command with no ack by `expires_at` is `not_delivered`, reported once to the service that asked for it. An ack that arrives after that is still recorded and reported, since the bridge may have acted on it; nothing is ever sent again.
- A command the hub cannot write to a live session at once (the device has none) is refused to the caller then and there; it is never stored for later.

## Connection lifecycle
- On connect, the bridge sends `hello` (bridge version, OS, capabilities) then `state.snapshot` (all printers, full state), before any other message. The server replaces its shadow copy (ADR-0004): every printer of that bridge takes the state in the snapshot, and one missing from it has no state until the bridge reports one. The hub closes a connection whose first message is not `hello`. After the snapshot it sends the bridge its current `config.sync`.
- Right after the snapshot (behind it in the outbox), the bridge sends `printer.capabilities` for every printer whose capabilities it knows, so the server always has what each printer last reported (ADR-0033). It sends one again whenever it (re)detects a printer and the report changed. The hub applies these reports in the order they arrive (each one is the whole set, so the newest wins), not subject to the snapshot rule for older state; see "Printer capabilities".
- One session per bridge: a new connection for a device closes the device's earlier one. Commands written to the earlier session are not moved to the new one.
- Heartbeat: `ping`/`pong` every 20 s, the first right after `state.snapshot` (so the clock offset is known within a round trip of connecting); the hub marks a device offline after 60 s without traffic, and the bridge drops and reconnects after 60 s without traffic from the hub. Each `pong` carries `server_time`. The bridge keeps the clock offset and refuses heat/move/start while it is unknown or over 30 s (ADR-0016). The server runs on the same PC, so the offset is normally 0, but the rule is unchanged.
- Clock offset = `server_time` − the midpoint of the `ping`'s send and the `pong`'s arrival on the bridge's clock, in whole seconds. The bridge anchors it to its monotonic clock, so a change of the PC clock after the measurement shows at once. It stays known across reconnects; it is unknown until the first `pong`.
- Reconnect with exponential backoff (1 s → 60 s, jittered): retry `n` (from 0) waits a random time between `d/2` and `d`, where `d = min(60 s, 2ⁿ s)`, and never less than 1 s. The count resets once a connection has received a `pong`.
- Commands are never kept across a connection: each is handed to the local gate as it arrives, and its ack is sent back. Within the bridge a non-stop command may wait for an earlier command for the same printer; a stop-direction command waits for nothing ("Delivery rules", G-07). A command not yet read when a connection drops is lost; the server never re-sends it.
- Events, telemetry and acks the bridge cannot send at once (while disconnected) are buffered (bounded) and flushed on reconnect, after the snapshot, oldest first, each with its original `ts`. They are history: one older than the snapshot does not replace the snapshot's state. If the buffer fills, only the latest state per printer is kept: `printer.state`, `printer.telemetry`, `printer.local_settings` and `job.progress` collapse to the newest per printer and type; if it is still full, the oldest `log`, then the oldest message, is dropped.

## Message types (v0)
**B** is the bridge and **S** is the server (the hub).

| Direction | Type | Purpose |
|---|---|---|
| B → S | `hello` | Versions, capabilities |
| B → S | `state.snapshot` | Full state of all printers |
| B → S | `printer.state` | State change (idle/printing/paused/error/offline) |
| B → S | `printer.telemetry` | Temperatures, progress, layer, ETA (rate-limited, ~1/s while printing) |
| B → S | `printer.discovered` | New printer found on USB or the network |
| B → S | `printer.local_settings` | Read-only report of `local`-owned settings, e.g. `allow_auto_approve` per printer (also part of `state.snapshot`) |
| B → S | `printer.capabilities` | What the printer reported about itself through read-only queries (ADR-0033): firmware, build volume, levelling, probe offset, speed and acceleration limits |
| B → S | `printer.query_answer` | The answer to a `printer.query`: the printer's lines and the fields read from them |
| B → S | `job.progress` / `job.finished` / `job.failed` | Job events |
| B → S | `camera.snapshot` | JPEG reference (uploaded to a one-time URL on the server) |
| B → S | `ack` / `result` | Command responses |
| B → S | `log` | Diagnostics (opt-in level) |
| S → B | `printer.add` / `printer.update` / `printer.remove` | Configure printers. A printer access code typed in the app is relayed once inside `printer.add` and stored only by the bridge (DPAPI). The server never stores or logs it. Codes can also be typed into the tray directly. |
| S → B | `job.prepare` | Read the G-code from the server over 127.0.0.1 (a signed URL, valid 15 minutes, + sha256) into the local cache |
| S → B | `job.start` | Start a prepared job. Payload carries the approval token (ADR-0015, safety policy) |
| S → B | `job.pause` / `job.resume` / `job.cancel` | Job control. `job.resume` after a fault pause carries a human approval token (safety policy, gate rule 8) |
| S → B | `printer.emergency_stop` | Halt the printer at once (driver `emergency_stop`). Never refused for clock skew or missing config |
| S → B | `printer.set_temperature` / `printer.home` / `printer.move` | Manual control (scope-gated) |
| S → B | `printer.query` | One read-only question to a printer, by name (`firmware_info`, `position`, `endstops`, `temperatures`, `settings`, `bed_mesh`); never G-code text |
| S → B | `printer.gcode` | Raw G-code (off by default) |
| S → B | `camera.request_snapshot` / `camera.stream_start` | Camera |
| S → B | `config.sync` | Resolved settings for this device and its printers. Never contains `local`-owned fields; the bridge ignores them if present |
| S → B | `discovery.scan` | Run discovery now (from the `scan_for_printers` tool): USB ports and, from M2, mDNS on the private local network |
| S → B | `discovery.probe` | M2: identify the printer at one address a person typed (`POST /v1/printers/probe`) |
| S → B | `bridge.update_available` | Prompt an update of the install (never applied mid-print) |

## Common types
| Type | JSON | Rule |
|---|---|---|
| timestamp | string `YYYY-MM-DDTHH:MM:SSZ` | UTC, whole seconds, years 1970–9999. No other form (offsets, fractions, lower-case `t`/`z`) is accepted. |
| message ID | string `<prefix>_<ULID>` | `prefix` is three lower-case letters; the ULID is 26 Crockford base-32 characters, upper case, first character `0`–`7`. |
| entity ID | string `<prefix>_<ULID>` | Fixed prefix per kind: `acc` the install (one fixed ID; there are no accounts), `usr` a person (the tray, or one paired phone), `dev` device (bridge), `prn` printer, `job` print job, `tok` approval token, `agt` agent grant. A wrong prefix fails to parse. |
| sha256 | string | 64 lower-case hex characters. |
| secret | string | Travels in clear inside the connection (127.0.0.1 for the bridge, so it never leaves the PC), but is redacted in every debug, display and log output. JSON Schema marks it `format: password`, `writeOnly`. Used for printer access codes and signed file URLs. |
| °C | number | Degrees Celsius. |
| heater | string | `nozzle`, `bed` or `chamber`, with an integer `index` (default `0`, omitted when `0`) for printers with several nozzles. |

## Command lifetime
`lifetime = expires_at − ts`, in seconds. `MAX_COMMAND_LIFETIME` is 600 s and `DEFAULT_COMMAND_LIFETIME` is 60 s (ADR-0016). A command is **expired** at `now ≥ expires_at`, and also when `expires_at ≤ ts` (born expired): ack `expired`. A lifetime over 600 s is acked `rejected`, reason `lifetime_too_long`. `refab-protocol` provides these constants and a helper that reports a command's lifetime; the bridge gate (layer 2) applies them.

## Payloads (v0)
Scope: **P** = printer-scoped (`printer_id` required), **D** = device-scoped (`printer_id` absent), **E** = either. "?" marks an optional field (omitted when absent).

### Bridge → server
| Type | Scope | Payload |
|---|---|---|
| `hello` | D | `bridge_version` string · `os` string · `capabilities` [string] (e.g. `usb`, `network`, `camera`) |
| `ping` | D | `{}` |
| `state.snapshot` | D | `printers` [printer snapshot]. Printer snapshot: `printer_id` · `state` printer state · `local_settings` local settings · `job_id`? · `telemetry`? telemetry |
| `printer.state` | P | `state` printer state · `job_id`? |
| `printer.telemetry` | P | `temps` [`{heater, index?, actual_c, target_c?}`] · `progress_pct`? number 0–100 · `layer`? integer · `eta_s`? integer · `job_id`? |
| `printer.discovered` | D | `discovery_key` string (stable per physical printer on this bridge) · `transport` `usb` \| `network` · `driver`? string · `name`? · `model`? · `address`? (COM port or host:port) · USB only: `printer_board`? boolean (the port's USB vendor and product ID are on the USB driver's list of 3D-printer boards and USB-serial chips; absent from an older bridge) · M2, network only: `source` `mdns` \| `typed` · `needs_key` boolean · `checked` boolean · `command_id`? (the `discovery.probe` it answers) |
| `printer.local_settings` | P | local settings: `allow_auto_approve` boolean (owner `local`, default `false`) · M2: `interrupted_at`? timestamp, the bridge's own record of the last interruption on this printer ("Auto-approve at the bridge (M2)"); not a setting |
| `printer.capabilities` | P | capabilities report (see "Printer capabilities") |
| `printer.query_answer` | P | `command_id` (the `printer.query` it answers) · `query` query name · `data` object (fields per query, see "Printer queries") · `lines` [string], at most 400, each at most 256 characters · `truncated`? boolean (`true` when more was said and left out) |
| `job.progress` | P | `job_id` · `progress_pct` number 0–100 · `layer`? · `eta_s`? |
| `job.finished` | P | `job_id` |
| `job.failed` | P | `job_id` · `code` string · `message` string |
| `camera.snapshot` | P | `command_id` (the `camera.request_snapshot` it answers) · `taken_at` timestamp · `size_bytes` integer · `sha256` |
| `ack` | E | `command_id` · `status` `accepted` \| `expired` \| `duplicate` \| `rejected` · `reason` (only and always with `rejected`, see "Ack reasons") · `detail`? string |
| `result` | E | `command_id` · `status` `ok` \| `error` · with `error`: `code` string, `message` string |
| `log` | E | `level` `debug` \| `info` \| `warn` \| `error` · `message` string · `target`? string |

**Printer capabilities** (`printer.capabilities`, ADR-0033) is everything the printer itself reported, the whole set each time. A field the printer did not report is absent: the bridge never fills one from a default of its own or of the driver's (Marlin never reports its temperature maximums or its nozzle, so `max_nozzle_c`, `max_bed_c` stay absent for it).

| Field | Type | Meaning |
|---|---|---|
| `firmware` | string | Firmware name and version as reported, e.g. `Marlin 2.0.8.2` |
| `firmware_version` | string? | The version alone, e.g. `2.0.8.2` |
| `machine_type` | string? | The machine the firmware names, e.g. `Ender-3` |
| `build_volume_mm` | `{x, y, z}`? | Where the firmware reports it (Marlin: the `M115` geometry report) |
| `max_nozzle_c`, `max_bed_c` | integer? | The printer's own maximums, °C, only where it reports them |
| `sd_upload`, `auto_temp_report`, `filament_sensor`, `abl`, `camera` | boolean | As in the driver's capabilities |
| `material_slots` | integer | 1 without a multi-material unit |
| `leveling` | `none` \| `abl` \| `mesh`? | Bed levelling in the firmware: none, probe levelling without a mesh, or a mesh (bilinear, unified or manual mesh). Never `manual`: a bed levelled by hand cannot be detected |
| `mesh_saved` | boolean? | Whether the printer holds a levelling mesh |
| `heated_bed` | boolean? | Only where the printer shows it has one (Marlin: bed PID values, `M304`, in `M503`); absent means unknown, not "no heated bed" |
| `probe_offset_mm` | `{x?, y?, z}`? | The probe's offset from the nozzle, mm (Marlin 1.1.x reports only `z`) |
| `max_feedrate_mm_s` | `{x, y, z, e?}`? | Maximum feed rates, mm/s |
| `max_accel_mm_s2` | `{x, y, z, e?}`? | Maximum accelerations, mm/s² |

The bridge detects a printer only through read-only queries, only while it is idle, and its gate lets through exactly the queries `printer-driver-interface.md` ("Detection") lists. The server stores the report as the printer's detected settings (`capabilities.*`, owner `detected`, written by `detection`; `configuration.md`, `printers-api.md` "Printer profile"); a value outside its field's range is left out. When anything changed, the hub then sends the bridge a fresh `config.sync`.

**Printer queries** (`printer.query`, the `query_printer` tool; `mcp-tools.md`). The server asks one named question; the bridge, never the server or an agent, picks the request its driver sends, and nothing else can be asked. The gate lets the command through on rules 1, 2, 5 (nothing to check: it is not a remote action; a printer the bridge does not know is refused by the core, `not_allowed`) and 8 (`idle` or `paused`, else `printer_not_idle`); it is Observe class, so rules 3, 4, 6, 7, 9 and 10 do not apply. The bridge core then checks again each request the driver would send, as for detection: the request must be the one for that name on the driver's list, with the printer still idle or paused. It answers with one `printer.query_answer` (with `command_id`), then `result: ok`; or `result: error` with `code`:

| `code` | When |
|---|---|
| `unsupported` | The driver answers no queries, or not this one (OctoPrint in v1) |
| `no_power` | The driver knows the printer runs on USB power only (`marlin_usb`: its last power check failed on this connection; `printer-driver-interface.md`, "Power check") |
| `wrong_state` | The printer is in error, halted, offline or busy on the printer itself |
| `not_connected`, `disconnected` | No connection to the printer |
| `timeout` | No answer within 10 s |

| `query` | `marlin_usb` sends | `moonraker` asks | `data` |
|---|---|---|---|
| `firmware_info` | `M115` | `GET /printer/info` | `firmware_name` · `firmware_version`? · `machine_type`? · `protocol_version`? · `extruder_count`? · `capabilities`? (`Cap:` flags, name → boolean) |
| `position` | `M114` | `GET /printer/objects/query?gcode_move&toolhead` | `x_mm`, `y_mm`, `z_mm` · `e_mm`? · `homed_axes`? (Moonraker) |
| `endstops` | `M119` | `GET /printer/query_endstops/status` | `endstops`: name → `open` \| `triggered` |
| `temperatures` | `M105` | `GET /printer/objects/query?extruder&heater_bed` | `temps` [`{heater, index?, actual_c, target_c?}`] |
| `settings` | `M503` | `GET /printer/objects/query?configfile=settings` | where reported: `steps_per_mm`, `max_feedrate_mm_s`, `max_accel_mm_s2` (each `{x, y, z, e?}`), `acceleration_mm_s2` `{print?, retract?, travel?}`, `home_offset_mm` `{x, y, z}`, `probe_offset_mm` `{x?, y?, z}`, `hotend_pid` and `bed_pid` `{p, i, d}`, `leveling_on`, `fade_height_mm` |
| `bed_mesh` | `M420 V` | `GET /printer/objects/query?bed_mesh` | `leveling_on`? · `mesh`? (rows of Z offsets, mm) · `profile`? (Moonraker) |

`lines` is what the printer said, without the final `ok` (`marlin_usb`; the `ok` itself when it carries the answer, as `M105`'s does), or Moonraker's answer as indented JSON, one line of it per line (for `settings`, only the `printer`, `extruder`, `heater_bed`, `probe`, `bltouch` and `bed_mesh` sections). A field the driver cannot read is left out, never guessed. The answer changes nothing on the bridge: not the capabilities report, not the printer's state. A query never interrupts a job line or the driver's own temperature polling: it waits its turn in the driver's queue like any other line.

**Printer state** is an object tagged by `kind`: `offline`, `idle`, `preparing`, `printing`, `finishing`, `busy`, `paused` with `reason`, or `error` with `code` and `message`. Pause `reason` is `command` (a `job.pause`), or a fault: `runout`, `thermal`, `error`, `failed_print`, `interrupted` (a USB print interrupted by a bridge restart or sleep), or `panel` (paused on the printer itself, from its screen or button; treated like a fault because someone may be working at the printer). After a fault pause, `job.resume` needs a `human` token (safety policy, gate rule 8).

### Server → bridge
| Type | Scope | Payload |
|---|---|---|
| `pong` | D | `server_time` timestamp · `ping_id` (the `ping` it answers). Not a command: no `expires_at`, no ack. |
| `printer.add` | P | `name` string · `driver` string (`[a-z0-9_]{1,32}`, e.g. `marlin_usb`) · `connection` · `access_code`? secret · `discovery_key`? string. `connection` is tagged by `kind`: `usb` with `port` string and `baud`? integer, or `network` with `host` string, `port`? integer and, from M2, `tls`? boolean (default `false`). The access code travels only here, once; the bridge stores it with DPAPI |
| `printer.update` | P | `name`? · `connection`? · M2: `access_code`? secret (a network printer's new API key, relayed once, stored with DPAPI) |
| `printer.remove` | P | `{}` |
| `job.prepare` | P | `job_id` · `gcode_url` secret (a URL on the server's loopback address, signed with HMAC and valid 15 minutes; the server serves it only to a loopback peer and checks the file's sha256 again before serving, `409 file_corrupt` on a mismatch) · `gcode_sha256` sha256 · `size_bytes` integer |
| `job.start` | P | `job_id` · `token` approval token |
| `job.pause` | P | `job_id` |
| `job.resume` | P | `job_id` · `token`? approval token (required by the gate after a fault pause) |
| `job.cancel` | P | `job_id` |
| `printer.emergency_stop` | P | `{}` |
| `printer.set_temperature` | P | `heater` · `index`? · `target_c` °C |
| `printer.home` | P | `axes` [`x` \| `y` \| `z`], at least one |
| `printer.move` | P | relative move: `x_mm`? · `y_mm`? · `z_mm`? · `feedrate_mm_min`? |
| `printer.query` | P | `query`: `firmware_info` \| `position` \| `endstops` \| `temperatures` \| `settings` \| `bed_mesh` (any other value fails to parse) |
| `printer.gcode` | P | `line` string: one line, no CR or LF (a line break fails to parse) |
| `camera.request_snapshot` | P | `upload_url` secret (one-time URL on the server's loopback address for the JPEG) |
| `camera.stream_start` | P | `ingest_url` secret (on the server's loopback address) · `max_duration_s` integer |
| `config.sync` | D | `config_version` integer · `bridge` object · `printers` [`{printer_id, settings` object`}`]: every printer of the device that is not removed, and no other; the bridge forgets each printer it has that is not in the list (an empty list forgets all; "Delivery rules"). The settings objects are defined by `refab-config` (configuration spec). Fields owned `local` (`allow_auto_approve`) are removed, at any depth, when this payload is built and when it is parsed, so they are never sent and never read |
| `discovery.scan` | D | `{}` |
| `discovery.probe` | D | M2: `host` string · `port`? integer · `tls`? boolean · `driver`? string |
| `bridge.update_available` | D | `version` string · `channel` `stable` \| `beta` · `notes_url`? string |

## Network printers (M2)
How the bridge reaches printers over the private local network (ADR-0045). M2-02 and M2-03 build the drivers and their transports, M2-04 the bridge core's part. The routes and the person's side are in `printers-api.md`, "Network printers (M2)".

**Addresses.** Before any connection to a network printer (each driver connection, upload, request batch and probe), the bridge core and the transports call one function (`refab-driver`'s address check, M2-02): the bridge resolves the host itself (mDNS for a `.local` name, the system resolver otherwise), checks every address it got, refuses the whole name when any is outside IPv4 10/8, 172.16/12, 192.168/16 or IPv6 fc00::/7 (an IPv4-mapped IPv6 address is checked as IPv4) or is one of the server's listeners (the loopback listener, and the local-network listener's address and port, which the tray that sets it hands to the bridge core), and connects only to an address it checked, with no second lookup. HTTP redirects are never followed (a `3xx` is an error, `redirect`); no proxy is used (system or environment) and no cookie is kept. Connect timeout 5 s, request timeout 15 s, an upload's progress at least every 30 s. A refused or failed connection is the printer's state `error` with the code (`address_not_allowed`, `redirect`, `unreachable`, `key_refused`, `different_printer`); nothing is sent to a refused address.

**The bridge never listens.** Discovery and probes open no listening TCP socket. mDNS (`discovery.scan`, and while a network printer is offline, once a minute for its own service type) uses one-shot queries (RFC 6762 §5.1): a UDP socket bound to an ephemeral port, never 5353, on each interface whose address is private (and inside `bridge.discovery.networks` when set), sending PTR queries for `_moonraker._tcp.local` and `_octoprint._tcp.local` (then SRV, TXT, A and AAAA as needed) and reading only the unicast answers sent to that port (§6.7), for at most 2.5 s, then closed. It never answers a query or advertises anything, and ignores answers that are not for those types or whose addresses are not private. TXT records are hints only: a service is identified by the driver's read-only request before it is reported.

**`discovery.scan`** (from M2): the USB part as before, then the network part when `bridge.discovery.enabled` is on. Each service found is identified (no key, at most 8 at once, 2 s each) and reported as `printer.discovered` with `source: mdns`, `checked`, `needs_key`; one that does not answer in time is reported `checked: false`. The scan's `result` follows the last report, within 6 s of the command. `hello`'s capabilities include `network` when the bridge has the network drivers.

**`discovery.probe`** (`{host, port?, tls?, driver?}`): the bridge checks the address, tries the named driver (else `moonraker`, then `octoprint`) on the port (else each driver's default) with its read-only identification and nothing else, and answers with one `printer.discovered` (`source: typed`, `command_id`) and `result: ok`, or `result: error` with `code` `address_not_allowed`, `unreachable`, `timeout`, `redirect` or `not_a_printer`. It is Prepare class: the gate lets it through like `discovery.scan` (rules 1–2 only).

**The USB watch** (W-09, ADR-0058; `desktop-app.md`, "USB printers added as they are found"): unasked, while connected, the bridge lists its USB serial ports every 3 s (the same listing as `discovery.scan`, which opens no port) and reports each as `printer.discovered` (USB, no `command_id`) when the list changed and after each connection. Nothing is opened or sent to a printer; the server decides what to add, and adds only a port reported with `printer_board: true` (a phone's modem port or another serial device is listed for `Add printer` but never added by itself).

**Discovery keys.** `usb:<port>` for USB. For a network printer, `net:moonraker:<id>` where `<id>` is the SHA-256 (hex) of the identity the `moonraker` driver reports, so the key follows the printer to a new address; `net:octoprint:<host>:<port>` (host lower-case) for OctoPrint, which has no identity.

**Adding and the key.** `printer.add` for a network printer: the bridge stores the access code (the API key) with DPAPI under the printer's ID, connects, checks the key is accepted and, for `moonraker`, that the identity is the one in `discovery_key`, then runs detection, and answers `result: ok`; or `result: error` (`key_required`, `key_refused`, `unreachable`, `timeout`, `address_not_allowed`, `different_printer`), after which it forgets the printer and deletes the key. `printer.update` with `access_code` replaces the key and answers `ok`, or `error` `key_refused` / `unreachable` (the new key is kept: the person typed it). `printer.update` with a `connection` switches only when the printer there passes the same check (`different_printer` otherwise, and the old connection stays). `printer.remove` deletes the key. A key is a `secret` (see "Common types"): redacted in every `Debug`, display and log output, sent by the driver only in `X-Api-Key` to the checked address, never in a report, a `log` message, a support bundle or a `result`. At its stored address, a Moonraker whose identity differs is never driven: state `error` `different_printer`, and every command but stop-direction ones is refused `not_allowed`.

## Ack reasons
`reason` on `ack {status: "rejected"}`. Each reason is either **retryable** (the server may send the job again later as a new command with a new ID, expiry and token, after re-checking the policy) or **final** (the job fails and the agent and the user are told). `refab-protocol` exposes this split as a method on the reason.

| Reason | Kind | When |
|---|---|---|
| `printer_not_idle` | retryable | Gate rule 8: the printer is not in the state the command needs |
| `clock_skew` | retryable | Gate rule 3: clock offset unknown or over 30 s |
| `settings_not_synced` | retryable | Gate rule 4: no `config.sync` yet |
| `lifetime_too_long` | final | Gate rule 1: `expires_at − ts` over 600 s |
| `not_allowed` | final | Gate rule 5: type not in the printer's allowed remote actions, raw G-code off, or unknown printer |
| `token_invalid` | final | Gate rules 6–8: missing, unsigned, mismatched, expired or reused token, missing bed-clear, or a `standing` token where a `human` one is needed |
| `auto_approve_not_allowed_locally` | final | Gate rule 7: `standing` token without the local opt-in or with the server's mode off |
| `over_cap` | final | Gate rule 9: temperature over a cap |
| `gcode_scan` | final | Gate rule 10: file hash or content fails the scan |
| `malformed` | final | The command did not parse |

## Approval token
Defined in `refab-protocol` (ADR-0015, ADR-0023, safety policy "Server policy (layer 1)"). It is minted only by the server on the PC, signed with Ed25519, and verified by the bridge against a key pinned at pairing.

**Wire form:** `{"claims": {…}, "kid": "<key id>", "sig": "<128 lower-case hex>"}`. `kid` matches `[A-Za-z0-9._-]{1,64}` and names the signing key; `sig` is the 64-byte Ed25519 signature over the canonical encoding of `claims`.

**Claims** (every one is bound by the signature):
| Claim | Type |
|---|---|
| `token_id` | entity ID `tok_…` |
| `account_id` | entity ID `acc_…`: the fixed install ID |
| `device_id` | entity ID `dev_…` |
| `printer_id` | entity ID `prn_…` |
| `job_id` | entity ID `job_…` |
| `gcode_sha256` | sha256 |
| `approval` | tagged by `kind`: `human` with `by_user` (`usr_…`, the person who approved) and `at` timestamp; or `standing` with `ack_by_user` (`usr_…`), `ack_at` timestamp and `limits` |
| `limits` (in `standing`) | `agent_id` (`agt_…`, the auto-approved agent) · `materials` [string] · `max_nozzle_c` integer · `max_bed_c` integer · `max_duration_s` integer. Allowed hours are checked when the token is minted and are not carried |
| `bed_clear` | optional, tagged by `kind`: `confirmed` (a person's per-print confirmation) with `by_user` and `at`; or `standing_ack` (the standing acknowledgment) with `by_user` and `at`. Absent when the printer does not require bed-clear |
| `issued_at` | timestamp |
| `expires_at` | timestamp; `0 < expires_at − issued_at ≤ 600` s |

**Minting** refuses: a lifetime over 600 s or not positive; `bed_clear: standing_ack` unless `approval` is `standing` with the same user and time; from M2 a `standing` token with a lifetime over 120 s (ADR-0047). The claims and their encoding are unchanged by M2.

**Canonical encoding** (the exact bytes that are signed). Built from three primitives, all big-endian:
- `str(s)` = `u32(len(utf8(s)))` ‖ `utf8(s)`
- `time(t)` = `i64(t as Unix seconds)`
- `u16(n)`, `u32(n)` as fixed-width integers

```
canonical(claims) =
  str("refab.approval_token.v0")
  ‖ str(token_id) ‖ str(account_id) ‖ str(device_id) ‖ str(printer_id) ‖ str(job_id)
  ‖ str(gcode_sha256)
  ‖ approval
  ‖ bed_clear
  ‖ time(issued_at) ‖ time(expires_at)

approval  = str("human")    ‖ str(by_user) ‖ time(at)
          | str("standing") ‖ str(ack_by_user) ‖ time(ack_at)
            ‖ str(agent_id) ‖ u32(count(materials)) ‖ str(material)… (in order)
            ‖ u16(max_nozzle_c) ‖ u16(max_bed_c) ‖ u32(max_duration_s)
bed_clear = str("none")
          | str("confirmed")    ‖ str(by_user) ‖ time(at)
          | str("standing_ack") ‖ str(by_user) ‖ time(at)
```
IDs and hashes are encoded as their JSON strings. Test vectors (with test-only keys) are in `packages/protocol/tests/vectors/token.json`; any implementation must reproduce their bytes and signatures exactly.

**Verifying** (in `refab-protocol`): `kid` is in the pinned key set, the signature verifies (strict Ed25519 verification) over `canonical(claims)`, and the lifetime is within the bound. The bridge gate then checks the bindings, expiry, `token_id` reuse, bed-clear and the approval kind (safety policy, gate rules 6–8).

**Key set** (delivered at pairing and pinned): `{"keys": [{"kid": "…", "alg": "Ed25519", "public_key": "<64 lower-case hex>"}]}`. Private keys never enter this repository; tests use keys generated in the test or fixed keys named test-only.

### Auto-approve at the bridge (M2)
ADR-0047; the checks are gate rule 7 in `safety-policy.md`. M2-06 builds them in `refab-gate` (the rules, pure) and the bridge core (the records).
- **Interruptions.** The bridge core records, per printer, the time of each interruption it sees, in hub time (the bridge's clock moved by the measured offset, the clock the gate checks the acknowledgment's age with): a fault pause, the printer reporting an error while a job is on it, a job it reported failed, `printer.emergency_stop` or the tray's Stop, a `job.cancel` of a print that had started, the printer's connection lost during a print (held as a fault pause), and a `printer.update` of its connection. The latest is kept on disk beside the dedupe store and sent as `interrupted_at` in `printer.local_settings` (and in `state.snapshot`'s local settings) whenever it changes. A record that cannot be read counts as an interruption at the bridge's start, on every printer.
- **Standing starts.** The bridge keeps on disk the time of each `job.start` with a `standing` token it acked `accepted`, per printer, for 24 hours, and counts them for the daily limit. A count that cannot be read refuses standing tokens for the 24 hours after the bridge's start, after which no start it lost can still count.
- The gate reads the acknowledgment, the mode, the allowed agents, the daily limit and the auto-approve temperature limits only from the last `config.sync`, and the tick only from the tray. A rejection is `auto_approve_not_allowed_locally` (final), or `token_invalid` for a standing token living over 120 s.

## Exports
`just schema` writes, from the Rust types, the JSON Schema files in `packages/protocol/schema/`, the TypeScript types in `packages/protocol/ts/src/generated.ts` and the pydantic models in `services/workers/src/refab_workers/protocol/`. Running it twice produces no diff.

## Versioning
`v` is the protocol major version. The hub supports the current and previous major. Additive fields are allowed within a version; consumers ignore unknown fields.
