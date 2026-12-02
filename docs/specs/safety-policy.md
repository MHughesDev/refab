# Safety and approval policy (draft v0)

Physical actions are enforced in three layers (ADR-0005): **cloud policy → bridge local gate → printer firmware.** A request must pass every layer.

## Action classes
| Class | Examples | Default rule |
|---|---|---|
| Observe | status, telemetry, camera | Allowed for granted scopes |
| Prepare | upload model, slice, queue | Allowed for granted scopes |
| **Start** | start a print | **User approval required** (unless an auto-approve rule matches) |
| Control | pause, resume, cancel, emergency stop | Allowed (stopping is the safe direction) |
| Heat / move | set temperature, home, jog | Scope-gated, within caps, printer must be idle or paused |
| Raw G-code | arbitrary commands | Off by default; user opt-in per printer |

## Cloud policy (layer 1)
Checks, in order: authenticated actor → agent grant scopes → printer in the grant's allow-list → printer enabled and within schedule/quiet hours → job fits printer (bed size, nozzle, loaded material) → approval rule.

**Approval rules** (account default, overridable per printer by the user only):
- `always_ask` (default)
- `auto_approve_within_limits`: max duration, allowed materials, allowed printers, max jobs per day.
Approval requests go to the app with printer, part preview, duration, material and cost.

**Approval tokens (ADR-0015).** Approving a job (by the user, or by an auto-approve rule) lets it be queued. The **approval token** is minted later, when the job is about to start: the file is in the bridge cache with a matching hash, the printer is idle, and, if the printer requires it, the user has just confirmed **"bed is clear"** in the app. An auto-approve rule never supplies a bed-clear confirmation. The token is signed by the cloud (Ed25519; the private key is in the cloud secrets manager) and binds `token_id`, `account_id`, `device_id`, `printer_id`, `job_id`, `gcode_sha256`, `approved_by`, `bed_clear` (who and when, or absent), `issued_at` and `expires_at` (at most 10 minutes). `job.start` carries it.

## Bridge local gate (layer 2)
Before executing any physical command, the bridge checks:
1. Command not expired, not a duplicate (protocol rules).
2. `job.start` carries a valid approval token (ADR-0015): signature valid against a key pinned at pairing; `device_id`, `printer_id`, `job_id` and `gcode_sha256` match; not expired; `token_id` not used before.
3. **Bed-clear:** if the printer's local safety settings require bed-clear confirmation for a remote start, the token carries a `bed_clear` confirmation from a user.
4. Printer state allows it (idle for start; idle/paused for heat/move).
5. Requested temperatures ≤ the user's caps and the printer's maximum.
6. **G-code scan** of the job file: temperatures within caps; no disallowed commands (e.g. EEPROM writes `M500`/`M502`, firmware settings, `M303` autotune, `M112` misuse) unless the user enabled them; file hash matches `job.prepare`.
7. Locally configured safety settings (from the last `config.sync`) — the bridge refuses to loosen limits based on unsynced data. **Before the first `config.sync`** the bridge refuses every command that heats, moves or starts; stop-direction commands (pause, cancel, emergency stop) are always allowed.
8. **Clock:** the bridge's measured offset from hub time is known and within 30 s (ADR-0016); otherwise heat, move and start are refused.
9. **Allowed command set:** the command type is in the printer's allowed remote actions; raw G-code only if the user enabled it for that printer.

Every rule above has its own unit test in the bridge, and the cloud policy's checks have their own unit tests in the API.

## Printer firmware (layer 3)
Thermal runaway protection and endstops are the printer's job. The onboarding warns if firmware reports thermal protection disabled (where detectable).

## After-print and failure behavior (user settings)
- After print: cool down + motors off (default).
- **Cloud disconnect** (bridge loses the internet or the cloud is down): the print **continues** (default, bridge setting `on_cloud_disconnect`). USB prints stream from the bridge's local cache; Wi-Fi printers hold the file themselves. The user may choose `pause` instead.
- **Printer error, or the bridge loses the printer** (USB unplugged, serial timeout): pause + notify where the printer allows it (printer setting "on error / disconnect").
- Filament runout: pause + notify.

## Agent-specific protections
- Agents can never change safety settings, approval rules or grants (user-only fields, ADR-0010).
- **Agent kill switch** in the app revokes all agent grants immediately and cancels their pending approval requests. It does not stop running prints.
- **Stop printer** in the app sends `printer.emergency_stop` (Control class): the driver halts the printer at once (Marlin `M112`). It is separate from cancelling a job, which finishes with the after-print behaviour.
- Every agent action is written to the activity log (actor, tool, printer, result).
