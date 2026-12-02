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
Approval requests go to the app with printer, part preview, duration, material, cost, and a mandatory **"bed is clear"** confirmation when the printer requires it. An approval produces a signed **approval token** bound to `job_id`, `printer_id` and a short validity window; `job.start` carries it.

## Bridge local gate (layer 2)
Before executing any physical command, the bridge checks:
1. Command not expired, not a duplicate (protocol rules).
2. `job.start` carries a valid approval token for this job and printer.
3. Printer state allows it (idle for start; idle/paused for heat/move).
4. Requested temperatures ≤ the user's caps and the printer's maximum.
5. **G-code scan** of the job file: temperatures within caps; no disallowed commands (e.g. EEPROM writes `M500`/`M502`, firmware settings, `M303` autotune, `M112` misuse) unless the user enabled them; file hash matches `job.prepare`.
6. Locally configured safety settings (from the last `config.sync`) — the bridge refuses to loosen limits based on unsynced data.

## Printer firmware (layer 3)
Thermal runaway protection and endstops are the printer's job. The onboarding warns if firmware reports thermal protection disabled (where detectable).

## After-print and failure behavior (user settings)
- After print: cool down + motors off (default).
- On error or bridge/cloud disconnect: pause + notify (default) for USB streaming; Wi-Fi printers continue on their own.
- Filament runout: pause + notify.

## Agent-specific protections
- Agents can never change safety settings, approval rules or grants (user-only fields, ADR-0010).
- Kill switch in the app revokes all agent grants immediately.
- Every agent action is written to the activity log (actor, tool, printer, result).
