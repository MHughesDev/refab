# Configuration model (draft v0)

Settings are layered (ADR-0010): **account → location → bridge → printer → job**. Each layer stores only what it overrides; a resolver merges them. Every field has an **owner** that controls who may change it:

- `user` — only the user, through the app (all safety and permission fields)
- `agent_bounded` — the user or an agent, within limits the user sets
- `detected` — read from the printer/bridge, shown read-only (re-detect button)
- `system` — managed by the platform
- `local` — set only on the bridge, in the tray UI on that PC; reported to the cloud read-only and never written by `config.sync` (ADR-0023)

All changes are versioned with actor and timestamp, and can be reverted.

### Keys, layers and the resolver (v0)
`refab-config` (packages/config-schema) holds every field below as a dotted key with a type, an owner, a default and the layers that may set it; its JSON Schema export (`packages/config-schema/schema/settings.schema.json`, written by `just schema`) carries the same table under `x-refab-fields` for the app.
- **Keys.** Account and printer keys are unprefixed (`units`, `safety.max_nozzle_c`, `approval_mode`); location, bridge and job keys start with `location.`, `bridge.` and `job.`. A layer stores a flat map of key → value with only the keys it overrides.
- **Where a field may be set.** A field is set only in its own layer (the section it is listed in), with two exceptions: `command_expiry_s` may be set for the account and overridden per printer, and the location's `quiet_hours` apply to the printers in it. The job layer can set only `job.*` keys, so a job never overrides a safety, approval or permission field; a layer holding any other key is refused.
- **Resolving.** For each field the latest layer in the order account → location → bridge → printer → job that sets it wins. A field no layer sets inherits: `job.material`, `job.quality` and `job.timelapse` take `default_material`, `default_quality` and `camera.timelapse`; every other field takes its default. A resolved view is complete: every key is present (unset optionals as `null`). The bridge refuses a `config.sync` view with a missing key instead of filling in a default, so it never loosens a limit on incomplete data.
- **Who may write.** `user` fields: only a person through human-only UI. `agent_bounded`: the user, or an agent within the bounds (for calibration, every changed value within the user's `calibration.agent_range_mm`; for job fields, any valid value, since the policy checks the job against the printer). `detected`: only reports from the bridge or printer. `system`: only the platform. `local`: nobody in the cloud; only the tray UI on that PC writes it. An agent writing any other field gets `settings_change_refused` and nothing changes.
- **Versions and revert.** Every accepted change to a layer stores a new version of that layer: the whole layer after the change, the writes made (including any the rules added, such as clearing the acknowledgment), the actor (a user with their ID, an agent with its grant ID, `detection` or `system`) and the time. A refused change stores no version; the refusal is written to the activity log. A change may name the version it was made against; if the layer has moved on since, it is refused (`version_conflict`) and nothing changes. A revert is a new change, made by a person through human-only UI: the writes that bring the layer back to an earlier version, checked by the same rules as any change. It never restores a standing bed-clear acknowledgment, so a revert that would turn `auto_approve` back on is refused; the user turns it on again with a fresh acknowledgment.
- **Secrets are never settings fields.** Printer access codes and other credentials live in the bridge's encrypted secret store (or the cloud secrets manager) and are never part of a layer, a resolved view or `config.sync`.
- **Bridge-local fields.** The `local` fields are exactly the protocol's `LOCAL_ONLY_FIELDS` (`allow_auto_approve`); they are not in any cloud layer or resolved view.

## Account
| Field | Owner | Default |
|---|---|---|
| units (mm / in) | user | mm |
| time_zone | user | from phone |
| default_material | user | PLA |
| default_quality (draft/standard/fine/strong) | user | standard |
| default approval mode for new printers | user | always_ask (a new printer always starts in always_ask) |
| notifications (channels × events) | user | push: done, failed, needs attention, approval |
| retention (photos / scans / gcode / cad) | user | 90 d / 90 d / 90 d / forever |
| security (2FA, sessions, devices) | user | 2FA prompted |

v0 types: `units` `mm` | `in`. `time_zone` an IANA name, `null` until the phone sets it at sign-up. `default_material` a material name (1–32 characters). `default_approval_mode` accepts only `always_ask` in v0: auto-approve needs a per-printer acknowledgment, so a new printer can never start in `auto_approve` and the printer's `approval_mode` never inherits this field. `notifications.push` and `notifications.email` are lists of events from `done`, `failed`, `needs_attention`, `approval` (email defaults to none). `retention.photos_days`, `retention.scans_days`, `retention.gcode_days`, `retention.cad_days`: 1–3650 days, `null` = forever. `security.prompt_2fa` (bool, true) asks the user to set up 2FA; enrolled factors, sessions and devices are account state in the identity provider, not settings fields.

## Location (optional)
name, icon, quiet hours (no starts / no notifications), visibility. Owner: user.

v0 types: `location.name`, `location.icon` text or `null`; `location.visibility` `account` (default) | `private`; `quiet_hours` `null` (default) or `{start, end, no_starts, no_notifications}` with `start`/`end` as local `HH:MM` in the account's time zone (`end` before `start` crosses midnight; equal times are refused).

## Bridge (control device)
| Field | Owner | Default |
|---|---|---|
| name | user | PC name |
| start_with_windows | user | on |
| keep_awake (never / during USB prints / always) | user | during USB prints |
| discovery (on/off, networks) | user | on, local network |
| job_cache (path, max size) | user | 5 GB |
| update_channel (stable/beta), auto-update (never mid-print) | user | stable, auto |
| on_cloud_disconnect (continue / pause) | user | continue (see safety policy) |
| diagnostics level | user | normal |
| version, OS, connectivity | detected | — |

**Server mode** (`cloud` or `local`, ADR-0027) is not a settings field: like pairing, it is bridge state that only a person sets in the tray on that PC. It is never in a layer, never in `config.sync`, and no agent can change it. In `local` mode the bridge pairs with the server it supervises on the same PC instead of the cloud.

v0 keys and types: `bridge.name` (`null` = show the PC name), `bridge.start_with_windows`, `bridge.keep_awake` `never` | `during_usb_prints` | `always`, `bridge.discovery.enabled`, `bridge.discovery.networks` (IPv4 CIDR list; empty = the PC's local networks), `bridge.job_cache.path` (`null` = the app's data folder), `bridge.job_cache.max_size_gb` (1–1000, default 5), `bridge.update_channel` `stable` | `beta`, `bridge.auto_update` (true; never applied mid-print), `bridge.on_cloud_disconnect` `continue` | `pause`, `bridge.diagnostics` `minimal` | `normal` | `verbose`; detected `bridge.version`, `bridge.os`, `bridge.connectivity` (text, `null` until reported).

## Printer
**Identity:** name, photo, location, tags, enabled, make/model (from template database). Owner: user.

**Connection:** USB (COM port, baud) or Wi-Fi (driver, host, port, credential stored encrypted on the bridge), send mode (stream / SD upload if supported). Owner: user; port/baud auto-detected.

**Capabilities:** firmware, build volume, heaters and max temps, SD upload, auto temp report, filament sensor, ABL, camera, multi-material slots. Owner: detected.

**Machine profile:** build volume, nozzle size/material, extruder type, max temps, start/end G-code, leveling mode, speed/accel limits. Owner: user (pre-filled from template).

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
| command expiry (`command_expiry_s`; may be set for the account and overridden per printer) | 60 s; at most 600 s (ADR-0016) |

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
| auto_approve.bed_clear_ack {user, at} (required to turn it on; cleared when it is turned off) | — |

v0 types: `auto_approve.allowed_agents` agent grant IDs (`agt_…`); `auto_approve.materials` material names, empty = no material is auto-approved. `auto_approve.max_nozzle_c` / `max_bed_c` `null` = up to the effective temperature cap; a value above the effective cap is refused, and so is a cap change that would leave an existing limit above it. `auto_approve.max_duration_s` `null` = up to `safety.max_job_duration_s`, never above it. `auto_approve.allowed_hours` `null` = any time, or `{start, end}` in local `HH:MM`. `auto_approve.bed_clear_ack` is `{user, printer, at}`: written by the user in the same change that turns `approval_mode` to `auto_approve`, with that user, this printer and the time of the change; turning the mode off (by the user or the kill switch) clears it. If no effective temperature cap is known, nothing is auto-approved.

**Local, on the bridge (owner `local`):** `allow_auto_approve` per printer, default **off**. Ticked in the tray UI on that PC. Auto-approve works only when both this and `approval_mode = auto_approve` are on.

**Camera:** source, URL, rotation/flip, snapshot interval, timelapse, visibility. Owner: user.

**Queue & availability:** accept queued jobs (yes/no/only mine), auto-start next job (default false), schedule. Owner: user.

**Maintenance reminders:** relevel every N prints, nozzle hours, etc. Owner: user; counters system.

v0 keys for the rest of the printer: identity `identity.name`, `identity.photo`, `identity.location`, `identity.make`, `identity.model` (text or `null`), `identity.tags` (list), `identity.enabled` (true). Connection (user; discovery proposes the port and baud and the user saves them) `connection.kind` `usb` | `network`, `connection.serial_port`, `connection.baud`, `connection.driver`, `connection.host`, `connection.port`, `connection.send_mode` `stream` (default) | `sd_upload`; the access code is a secret, not a field. Capabilities (detected) `capabilities.firmware`, `capabilities.build_volume_mm` `{x, y, z}`, `capabilities.max_nozzle_c`, `capabilities.max_bed_c` (`null` until reported), `capabilities.sd_upload`, `capabilities.auto_temp_report`, `capabilities.filament_sensor`, `capabilities.abl`, `capabilities.camera` (false until reported), `capabilities.material_slots` (1). Machine profile (user, `null` until filled from the template) `machine.build_volume_mm`, `machine.nozzle_diameter_mm`, `machine.nozzle_material`, `machine.extruder` `direct` | `bowden`, `machine.max_nozzle_c`, `machine.max_bed_c`, `machine.start_gcode`, `machine.end_gcode`, `machine.leveling` `none` | `manual` | `abl` | `mesh`, `machine.max_speed_mm_s`, `machine.max_accel_mm_s2`. `materials_loaded` (user) is a list of `{slot, material, color, brand, remaining_g}`. Camera `camera.source` `none` (default) | `printer` | `usb` | `url`, `camera.url` (without credentials: a URL with a user or password in it is refused, since credentials are secrets), `camera.rotation` 0 | 90 | 180 | 270, `camera.flip` (false), `camera.snapshot_interval_s` (5–3600, default 30), `camera.timelapse` (false), `camera.visibility` `account` (default) | `private`. Queue `queue.accept` `yes` (default) | `no` | `only_mine`, `queue.auto_start_next` (false), `queue.schedule` (`null` = any time, or `{start, end}`). Maintenance `maintenance.relevel_every_prints`, `maintenance.nozzle_hours_reminder` (user, `null` = off) and the system counters `maintenance.prints_since_relevel`, `maintenance.nozzle_hours`.

## Materials library
type, brand, color, temps, cost/kg, density, per-printer overrides, clearances, drying reminder, properties for the agent (heat resistance, outdoor-safe, flexible). Owner: user.

## Slicing presets
Quality tiers per printer × material. Field locks set by the user; `agent_bounded` ranges (e.g. infill 10–60 %, walls 2–6). Supports/brim/orientation auto by default.

## Job
target (printer or routing), material, color, quality, quantity, priority, deadline, timelapse, notify. Owner: user or agent_bounded. Never overrides safety fields.

v0 keys (all `agent_bounded`, set only in the job layer): `job.target` (`prn_…`, `null` = routing), `job.material` (inherits `default_material`), `job.color`, `job.quality` (inherits `default_quality`), `job.quantity` (1–1000, default 1), `job.priority` `low` | `normal` (default) | `high`, `job.deadline` (timestamp or `null`), `job.timelapse` (inherits `camera.timelapse`), `job.notify` (true).

## Routing rules
Hard constraints: fits bed, material loaded, nozzle matches, printer idle/enabled, schedule allows. Preferences (ordered): soonest finish, same location, least used, cheapest. If none qualifies: wait or ask.

## Agent grants
scopes, printer allow-list, monthly credit cap, activity log, revoke, suspended (by the kill switch). Owner: user only. Each account has one grant for the **Refab Assistant**, created at sign-up (default scopes `view, design, prepare, print, control`), managed like any other. Whether an agent is auto-approved on a printer is set on the printer (`auto_approve.allowed_agents`), not on the grant.

v0 grant fields (all user-owned; agents, the Assistant included, can change none of them, not even on their own grant): `name`, `scopes` (from `view`, `design`, `prepare`, `print`, `control`, `raw_gcode`), `printers` (allow-list of `prn_…`; `null` = every printer of the account), `monthly_credit_cap` (`null` = the plan's limit), `revoked`, `suspended`. A suspended grant keeps only `view`; a revoked grant has no scope. The activity log is a record, not a field.

## Assistant
model (default: Claude), monthly usage cap, conversation retention. Owner: user (within plan limits); usage counters system.

## Photo → CAD pipeline
accuracy target (±0.1–0.2 mm), scale reference type, processing quality, output (CAD+STL / mesh only / auto), caliper prompts for fits, photo guidance and minimum count, photo retention. Owner: user.
