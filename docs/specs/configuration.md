# Configuration model (draft v0)

Settings are layered (ADR-0010): **install → location → bridge → printer → job**. An install is one data set: there are no accounts and no users (ADR-0028). The install layer holds the settings for the whole install. Each layer stores only what it overrides; a resolver merges them. Every field has an **owner** that controls who may change it:

- `user` — only a person, through human-only UI in the app on a paired phone or in the tray on the PC (all safety and permission fields)
- `agent_bounded` — the user or an agent, within limits the user sets
- `detected` — read from the printer/bridge, shown read-only (re-detect button)
- `system` — managed by Refab itself (the server or the bridge)
- `local` — set only in the tray on the PC and stored by the bridge core; reported to the server read-only and never written by `config.sync` (ADR-0023)

All changes are versioned with actor and timestamp, and can be reverted.

### Keys, layers and the resolver (v0)
`refab-config` (packages/config-schema) holds every field below as a dotted key with a type, an owner, a default and the layers that may set it; its JSON Schema export (`packages/config-schema/schema/settings.schema.json`, written by `just schema`) carries the same table under `x-refab-fields` for the app.
- **Keys.** Install and printer keys are unprefixed (`units`, `safety.max_nozzle_c`, `approval_mode`); location, bridge and job keys start with `location.`, `bridge.` and `job.`. A layer stores a flat map of key → value with only the keys it overrides.
- **Where a field may be set.** A field is set only in its own layer (the section it is listed in), with two exceptions: `command_expiry_s` may be set for the install and overridden per printer, and the location's `quiet_hours` apply to the printers in it. The job layer can set only `job.*` keys, so a job never overrides a safety, approval or permission field; a layer holding any other key is refused.
- **Resolving.** For each field the latest layer in the order install → location → bridge → printer → job that sets it wins. A field no layer sets inherits: `job.material`, `job.quality` and `job.timelapse` take `default_material`, `default_quality` and `camera.timelapse`; every other field takes its default. A resolved view is complete: every key is present (unset optionals as `null`). The bridge refuses a `config.sync` view with a missing key instead of filling in a default, so it never loosens a limit on incomplete data.
- **Who may write.** `user` fields: only a person through human-only UI. `agent_bounded`: the user, or an agent within the bounds (for calibration, every changed value within the user's `calibration.agent_range_mm`; for job fields, any valid value, since the policy checks the job against the printer). `detected`: only reports from the bridge or printer. `system`: only Refab itself. `local`: nobody through the server; only the tray on the PC writes it. An agent writing any other field gets `settings_change_refused` and nothing changes.
- **Versions and revert.** Every accepted change to a layer stores a new version of that layer: the whole layer after the change, the writes made (including any the rules added, such as clearing the acknowledgment), the actor (a person, recorded as `tray` or `phone:<id>`; an agent, with its grant ID; `detection`; or `system`) and the time. A refused change stores no version; the refusal is written to the activity log. A change may name the version it was made against; if the layer has moved on since, it is refused (`version_conflict`) and nothing changes. A revert is a new change, made by a person through human-only UI: the writes that bring the layer back to an earlier version, checked by the same rules as any change. It never restores a standing bed-clear acknowledgment, so a revert that would turn `auto_approve` back on is refused; the user turns it on again with a fresh acknowledgment.
- **Secrets are never settings fields.** Printer access codes and other credentials are held with DPAPI on the PC and are never part of a layer, a resolved view or `config.sync`.
- **Bridge-local fields.** The `local` fields are exactly the protocol's `LOCAL_ONLY_FIELDS` (`allow_auto_approve`); they are not in any server layer or resolved view.

## Install
| Field | Owner | Default |
|---|---|---|
| units (mm / in) | user | mm |
| time_zone | user | the PC's time zone |
| default_material | user | PLA |
| default_quality (draft/standard/fine/strong) | user | standard |
| default approval mode for new printers | user | always_ask (a new printer always starts in always_ask) |
| notifications (events shown on the PC) | user | done, failed, needs attention, approval |
| retention (photos / gcode) | user | 90 d / 90 d |

v0 types: `units` `mm` | `in`. `time_zone` an IANA name; at first start the server sets it from the PC's time zone, and a person can change it; `null` only if the PC's zone cannot be read. `default_material` a material name (1–32 characters). `default_approval_mode` accepts only `always_ask` in v0: auto-approve needs a per-printer acknowledgment, so a new printer can never start in `auto_approve` and the printer's `approval_mode` never inherits this field. `notifications.windows` is a list of events shown as Windows notifications on the PC, from `done`, `failed`, `needs_attention`, `approval` (default all four). The app shows every event while it is open; there is no push and no email (ADR-0028). `retention.photos_days`, `retention.gcode_days`: 1–3650 days, `null` = forever.

Paired phones, agent grant tokens and the tray's credential are install state or secrets, not settings fields. They are managed only in the tray (safety policy, "Phone pairing and agent credentials"). The model API key is a secret too (see Assistant).

## Location (optional)
name, icon, quiet hours (no starts / no notifications). Owner: user.

v0 types: `location.name`, `location.icon` text or `null`; `quiet_hours` `null` (default) or `{start, end, no_starts, no_notifications}` with `start`/`end` as local `HH:MM` in the install's time zone (`end` before `start` crosses midnight; equal times are refused).

## Bridge (control device)
| Field | Owner | Default |
|---|---|---|
| name | user | PC name |
| start_with_windows | user | on |
| keep_awake (never / during USB prints / always) | user | during USB prints |
| discovery (on/off, networks) | user | on, local network |
| job_cache (path, max size) | user | 5 GB |
| update_channel (stable/beta), auto-update (never mid-print) | user | stable, auto |
| on_server_disconnect (continue / pause) | user | continue (see safety policy) |
| diagnostics level | user | normal |
| version, OS, connectivity | detected | — |

The bridge is part of the one install on the PC (ADR-0028). It always pairs with the server on the same PC, over 127.0.0.1. Its pairing is bridge state, not a settings field: it is never in a layer or in `config.sync`, and no agent can change it.

v0 keys and types: `bridge.name` (`null` = show the PC name), `bridge.start_with_windows`, `bridge.keep_awake` `never` | `during_usb_prints` | `always`, `bridge.discovery.enabled`, `bridge.discovery.networks` (IPv4 CIDR list; empty = the PC's local networks), `bridge.job_cache.path` (`null` = the app's data folder), `bridge.job_cache.max_size_gb` (1–1000, default 5), `bridge.update_channel` `stable` | `beta`, `bridge.auto_update` (true; never applied mid-print; one update covers the tray app, the bridge and the server), `bridge.on_server_disconnect` `continue` | `pause`, `bridge.diagnostics` `minimal` | `normal` | `verbose`; detected `bridge.version`, `bridge.os`, `bridge.connectivity` (text, `null` until reported).

## Printer
**Identity:** name, photo, location, tags, enabled, make/model (from template database). Owner: user.

**Connection:** USB (COM port, baud) or Wi-Fi (driver, host, port, credential stored encrypted on the bridge), send mode (stream / SD upload if supported). Owner: user; port/baud auto-detected.

**Capabilities:** firmware, machine type, build volume, heaters and max temps, SD upload, auto temp report, filament sensor, ABL, camera, multi-material slots, bed levelling and saved mesh, probe offset, maximum feed rates and accelerations. Owner: detected (written only by the bridge's `printer.capabilities` reports; ADR-0033).

**Machine profile:** build volume, nozzle size/material, extruder type, heated bed, max temps, start/end G-code, leveling mode, speed/accel limits, and the catalog profile the person picked. Owner: user (prefilled from what the printer reported and the catalog). The printer's effective profile takes each value from the person, then the printer, then the catalog (`printers-api.md`, "Printer profile").

**Materials loaded:** per slot: material, color, brand, remaining. Owner: user (or detected where the printer reports it).

**Calibration:** fit clearances per material (press/snug/sliding), flow, e-steps, shrinkage, hole compensation, lessons. Owner: `agent_bounded` for fit clearances and hole compensation (an agent may save a value learned from a test print, within a user-set range, default 0–1 mm, via `save_calibration`); user + system for the rest. Never a safety field.

v0 keys: `calibration.fit_clearances_mm` (per material: `{press_mm, snug_mm, sliding_mm}`) and `calibration.hole_compensation_mm` (per material, mm) are `agent_bounded`, 0–5 mm for the user; an agent may change a value only within `calibration.agent_range_mm` `{min_mm, max_mm}` (user, default 0–1 mm, 0 ≤ min ≤ max ≤ 5). `calibration.flow_pct` (50–150), `calibration.e_steps`, `calibration.shrinkage_pct` (0–5) are user-owned, `null` until set; `calibration.lessons` (notes) is system-owned.

**Safety (user only):**
| Field | Default |
|---|---|
| temperature caps | printer max |
| require bed-clear confirmation for remote start (confirmed by a person at start time, never by an auto-approve rule; ADR-0015) | true |
| allowed remote actions | all except raw G-code |
| after print | cool down + motors off |
| on error / disconnect | pause + notify |
| max job duration without explicit ask | 8 h |
| filament runout | pause + notify |
| raw G-code allowed | false |
| command expiry (`command_expiry_s`; may be set for the install and overridden per printer) | 60 s; at most 600 s (ADR-0016) |

v0 keys and types: `safety.max_nozzle_c`, `safety.max_bed_c` (°C, nozzle 0–500, bed 0–200; `null` = the printer's max, the lower of `machine.max_*_c` and the detected `capabilities.max_*_c` where known). A cap above the printer's known max is refused. If neither the cap nor the printer's max is known, the effective cap is unknown and the bridge refuses heating. `safety.require_bed_clear` (true). `safety.allowed_remote_actions` is a list from `start`, `resume`, `heat` (set temperature), `move` (home and move), `camera`; default all of them. Pause, cancel and emergency stop are stop-direction and always allowed, so they are not in the list; raw G-code is governed by `safety.raw_gcode_allowed` alone. `safety.after_print.cool_down`, `safety.after_print.motors_off` (both true). `safety.on_error` and `safety.on_filament_runout` `pause_and_notify` (default) | `notify`. `safety.max_job_duration_s` (60 s–7 days, default 28 800). `command_expiry_s` (1–600 s): a write over 600 s is refused, and a stored value outside 1–600 resolves clamped into it.

**Approval mode (user only, ADR-0023):**
| Field | Default |
|---|---|
| approval_mode (always_ask / auto_approve) | always_ask |
| auto_approve.allowed_agents (agent grants, incl. the Refab Assistant) | none |
| auto_approve.materials | none |
| auto_approve.max_nozzle_c / max_bed_c (never above the temperature caps) | — |
| auto_approve.max_duration | — |
| auto_approve.allowed_hours (e.g. overnight yes/no) | — |
| auto_approve.bed_clear_ack {user, printer, at} (required to turn it on; cleared when it is turned off) | — |

v0 types: `auto_approve.allowed_agents` agent grant IDs (`agt_…`); `auto_approve.materials` material names, empty = no material is auto-approved. `auto_approve.max_nozzle_c` / `max_bed_c` `null` = up to the effective temperature cap; a value above the effective cap is refused, and so is a cap change that would leave an existing limit above it. `auto_approve.max_duration_s` `null` = up to `safety.max_job_duration_s`, never above it. `auto_approve.allowed_hours` `null` = any time, or `{start, end}` in local `HH:MM`. `auto_approve.bed_clear_ack` is `{user, printer, at}`: written by a person in the same change that turns `approval_mode` to `auto_approve`, with that person's ID (the tray, or the paired phone), this printer and the time of the change; turning the mode off (by a person or the kill switch) clears it. If no effective temperature cap is known, nothing is auto-approved.

**Local, on the bridge (owner `local`):** `allow_auto_approve` per printer, default **off**. Ticked only in the tray on the PC; the app shows it read-only. Auto-approve works only when both this and `approval_mode = auto_approve` are on.

**Camera:** source, URL, rotation/flip, snapshot interval, timelapse. Owner: user.

**Queue & availability:** accept queued jobs (yes/no/only a person's), auto-start next job (default false), schedule. Owner: user.

**Maintenance reminders:** relevel every N prints, nozzle hours, etc. Owner: user; counters system.

v0 keys for the rest of the printer: identity `identity.name`, `identity.photo`, `identity.location`, `identity.make`, `identity.model` (text or `null`), `identity.tags` (list), `identity.enabled` (true). Connection (user; discovery proposes the port and baud and the user saves them) `connection.kind` `usb` | `network`, `connection.serial_port`, `connection.baud`, `connection.driver`, `connection.host`, `connection.port`, `connection.send_mode` `stream` (default) | `sd_upload`; the access code is a secret, not a field. Capabilities (detected) `capabilities.firmware`, `capabilities.build_volume_mm` `{x, y, z}`, `capabilities.max_nozzle_c`, `capabilities.max_bed_c` (`null` until reported), `capabilities.sd_upload`, `capabilities.auto_temp_report`, `capabilities.filament_sensor`, `capabilities.abl`, `capabilities.camera` (false until reported), `capabilities.material_slots` (1), and (`null` until reported, `bridge-hub-protocol.md` "Printer capabilities") `capabilities.firmware_version`, `capabilities.machine_type` (text), `capabilities.leveling` `none` | `abl` | `mesh`, `capabilities.mesh_saved`, `capabilities.heated_bed` (boolean), `capabilities.probe_offset_mm` `{x?, y?, z}` (each −500–500 mm), `capabilities.max_feedrate_mm_s` `{x, y, z, e?}` (each above 0, at most 10 000 mm/s), `capabilities.max_accel_mm_s2` `{x, y, z, e?}` (each above 0, at most 1 000 000 mm/s²). Machine profile (user, `null` until filled from the template) `machine.build_volume_mm`, `machine.nozzle_diameter_mm`, `machine.nozzle_material`, `machine.extruder` `direct` | `bowden`, `machine.heated_bed` (boolean), `machine.max_nozzle_c`, `machine.max_bed_c`, `machine.start_gcode`, `machine.end_gcode`, `machine.leveling` `none` | `manual` | `abl` | `mesh`, `machine.max_speed_mm_s`, `machine.max_accel_mm_s2`, `machine.catalog_profile` (`null`, or the catalog profile the person picked: `{id, name}` with `id` 1–64 of `a-z 0-9 _ . -` and `name` 1–64 characters, plus any of the catalog's values `build_volume_mm`, `nozzle_diameter_mm`, `nozzle_material`, `extruder`, `heated_bed`, `max_nozzle_c`, `max_bed_c`, `leveling`, `max_speed_mm_s`, `max_accel_mm_s2`, with the same types and ranges as the `machine.*` fields; the catalog's values only fill the effective profile and never set a cap). `materials_loaded` (user) is a list of `{slot, material, color, brand, remaining_g}`. Camera `camera.source` `none` (default) | `printer` | `usb` | `url`, `camera.url` (without credentials: a URL with a user or password in it is refused, since credentials are secrets), `camera.rotation` 0 | 90 | 180 | 270, `camera.flip` (false), `camera.snapshot_interval_s` (5–3600, default 30), `camera.timelapse` (false). Queue `queue.accept` `yes` (default) | `no` | `only_mine` (only jobs a person queued, not an agent's), `queue.auto_start_next` (false), `queue.schedule` (`null` = any time, or `{start, end}`). Maintenance `maintenance.relevel_every_prints`, `maintenance.nozzle_hours_reminder` (user, `null` = off) and the system counters `maintenance.prints_since_relevel`, `maintenance.nozzle_hours`.

## Materials library
type, brand, color, temps, cost/kg, density, per-printer overrides, clearances, drying reminder, properties for the agent (heat resistance, outdoor-safe, flexible). Owner: user.

## Slicing presets
Quality tiers per printer × material, passed to the slicer the user installed (OrcaSlicer or PrusaSlicer). Field locks set by the user; `agent_bounded` ranges (e.g. infill 10–60 %, walls 2–6). Supports/brim/orientation auto by default.

## Job
target (printer or routing), material, color, quality, quantity, priority, deadline, timelapse, notify. Owner: user or agent_bounded. Never overrides safety fields.

v0 keys (all `agent_bounded`, set only in the job layer): `job.target` (`prn_…`, `null` = routing), `job.material` (inherits `default_material`), `job.color`, `job.quality` (inherits `default_quality`), `job.quantity` (1–1000, default 1), `job.priority` `low` | `normal` (default) | `high`, `job.deadline` (timestamp or `null`), `job.timelapse` (inherits `camera.timelapse`), `job.notify` (true).

## Routing rules
Hard constraints: fits bed, material loaded, nozzle matches, printer idle/enabled, schedule allows. Preferences (ordered): soonest finish, same location, least used, cheapest. If none qualifies: wait or ask.

## Agent grants
scopes, printer allow-list, activity log, revoke, suspended (by the kill switch). Owner: user only, and only in the tray on the PC: grants are created, edited and revoked there and nowhere else. The app shows them read-only. The install has one grant for the **Refab Assistant**, created at install (default scopes `view, design, prepare, print, control`), managed like any other. Whether an agent is auto-approved on a printer is set on the printer (`auto_approve.allowed_agents`), not on the grant.

v0 grant fields (all user-owned; agents, the Assistant included, can change none of them, not even on their own grant): `name`, `scopes` (from `view`, `design`, `prepare`, `print`, `control`, `raw_gcode`), `printers` (allow-list of `prn_…`; `null` = every printer of the install), `revoked`, `suspended`. A suspended grant keeps only `view`; a revoked grant has no scope. The activity log is a record, not a field. A grant's token is a secret, not a field: the tray shows it once and the server stores only its hash (safety policy, "Phone pairing and agent credentials").

## Assistant
model (default: a Claude model), monthly usage cap, conversation retention. Owner: user; usage counters system. The Assistant uses the user's own model API key. The key is a secret, entered once in a secure input, held with DPAPI, and never a settings field. The usage cap guards the user's own spend on that key.

| Field | Owner | Default |
|---|---|---|
| model | user | `claude-sonnet-5-5` |
| monthly usage cap | user | 5 000 000 tokens a month |
| conversation retention | user | 90 d |
| usage this month | system | — |

v0 keys and types: `assistant.model`, a model API model ID (1–64 of `a-z 0-9 - .`); `assistant.monthly_cap_tokens` (1 – 10<sup>12</sup>), counted as the model API reports usage, input, output, cache-write and cache-read tokens alike, per calendar month in UTC; `assistant.retention_days` (1–3650): conversation messages older than this are deleted. In v0 these three are held by the Assistant service, not yet as a layer of `refab-config`: only a person changes them (`PATCH /v1/assistant/settings`, `app-socket.md`), and each change is written to the activity log with the old and new values; versions and revert come when they move into the install layer. The key's secret name is `model-api-key`; the usage counters, the conversation and its summaries are system-owned (`app-socket.md`).
