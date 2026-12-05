# Configuration model (draft v0)

Settings are layered (ADR-0010): **install → location → bridge → printer → job**. An install is one data set: there are no accounts and no users (ADR-0028). The install layer holds the settings for the whole install. Each layer stores only what it overrides; a resolver merges them. Every field has an **owner** that controls who may change it:

- `user` — only a person, through human-only UI in the app on a paired phone or in the tray on the PC (all safety and permission fields)
- `agent_bounded` — the user or an agent, within limits the user sets
- `detected` — read from the printer/bridge, shown read-only (re-detect button)
- `system` — managed by Refab itself (the server or the bridge)
- `local` — set only in the tray on the PC and stored by the bridge core; reported to the server read-only and never written by `config.sync` (ADR-0023)
- `assistant` — a **set-up** fact about a printer (ADR-0037): the person, or an agent through `update_printer_setup` only (the Refab Assistant or any agent whose grant holds `prepare`; the tool layer gives every agent the same powers, ADR-0021). Each agent change is logged with its reason, shown with its source and undoable by the person (see "Classes: set-up and safety")

Every field also has a **class** (ADR-0037): **set-up** (what the printer *is* and what is on it) or **safety** (safety, permission, anything that picks a program to run, and every limit on agents). Only a set-up field can have the owner `assistant` or `agent_bounded`; a safety field is `user`, `local`, `detected` or `system`, so no agent ever writes one. The table in "Classes: set-up and safety" gives every key its one class.

All changes are versioned with actor and timestamp, and can be reverted.

### Keys, layers and the resolver (v0)
`refab-config` (packages/config-schema) holds every field below as a dotted key with a type, an owner, a default and the layers that may set it; its JSON Schema export (`packages/config-schema/schema/settings.schema.json`, written by `just schema`) carries the same table under `x-refab-fields` for the app.
- **Keys.** Install and printer keys are unprefixed (`units`, `safety.max_nozzle_c`, `approval_mode`); location, bridge and job keys start with `location.`, `bridge.` and `job.`. A layer stores a flat map of key → value with only the keys it overrides.
- **Where a field may be set.** A field is set only in its own layer (the section it is listed in), with two exceptions: `command_expiry_s` may be set for the install and overridden per printer, and the location's `quiet_hours` apply to the printers in it. The job layer can set only `job.*` keys, so a job never overrides a safety, approval or permission field; a layer holding any other key is refused.
- **Resolving.** For each field the latest layer in the order install → location → bridge → printer → job that sets it wins. A field no layer sets inherits: `job.material`, `job.quality` and `job.timelapse` take `default_material`, `default_quality` and `camera.timelapse`; every other field takes its default. A resolved view is complete: every key is present (unset optionals as `null`). The bridge refuses a `config.sync` view with a missing key instead of filling in a default, so it never loosens a limit on incomplete data.
- **Who may write.** `user` fields: only a person through human-only UI. `agent_bounded`: the user, or an agent within the bounds (for calibration, every changed value within the user's `calibration.agent_range_mm`; for job fields, any valid value, since the policy checks the job against the printer). `detected`: only reports from the bridge or printer. `system`: only Refab itself. `local`: nobody through the server; only the tray on the PC writes it. `assistant`: a person through human-only UI, or an agent through `update_printer_setup` (scope `prepare`), never through any other tool or route. An agent writing any other field, or a safety-class field in any way, gets `settings_change_refused` and nothing changes; it may only **propose** it with `request_settings_change`, which stores nothing in a layer and places a card that only the person's tap saves (`mcp-tools.md`).
- **Versions and revert.** Every accepted change to a layer stores a new version of that layer: the whole layer after the change, the writes made (including any the rules added, such as clearing the acknowledgment), the actor (a person, recorded as `tray` or `phone:<id>`; an agent, with its grant ID; `detection`; or `system`), the time, and for an agent's change its **reason** (the person's words that led to it, 1–500 characters) and the logbook entry it belongs to (`printer-logbook.md`). A refused change stores no version; the refusal is written to the activity log. A change may name the version it was made against; if the layer has moved on since, it is refused (`version_conflict`) and nothing changes. A revert is a new change, made by a person through human-only UI: the writes that bring the layer back to an earlier version, checked by the same rules as any change. It never restores a standing bed-clear acknowledgment, so a revert that would turn `auto_approve` back on is refused; the user turns it on again with a fresh acknowledgment.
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

v0 types: `units` `mm` | `in`. `time_zone` an IANA name; at first start the server sets it from the PC's time zone, and a person can change it; `null` only if the PC's zone cannot be read. The server reads every IANA zone, with its daylight-saving changes, from the time-zone database built into it (jiff's bundled IANA tzdb, ADR-0049), not from Windows, so the PC and the tests read the same rules; it works out the zone's UTC offset at the moment a check asks. A name the database does not know (a typo, a retired or invented zone) is treated as no time zone: quiet hours, schedules and auto-approve's allowed hours then fail closed (`time_zone_unknown`, `safety-policy.md`). `default_material` a material name (1–32 characters). `default_approval_mode` accepts only `always_ask` in v0: auto-approve needs a per-printer acknowledgment, so a new printer can never start in `auto_approve` and the printer's `approval_mode` never inherits this field. `notifications.windows` is a list of events shown as Windows notifications on the PC, from `done`, `failed`, `needs_attention`, `approval` (default all four). The app shows every event while it is open; there is no push and no email (ADR-0028). `retention.photos_days`, `retention.gcode_days`: 1–3650 days, `null` = forever.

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

v0 keys and types: `bridge.name` (`null` = show the PC name), `bridge.start_with_windows`, `bridge.keep_awake` `never` | `during_usb_prints` | `always`, `bridge.discovery.enabled`, `bridge.discovery.networks` (IPv4 CIDR list; empty = the PC's local networks; from M2 each entry must lie inside 10/8, 172.16/12 or 192.168/16 and be at most a /16, else `422 invalid_value`; it limits where the bridge sends mDNS queries and which found addresses it reports, never where a person's typed address may be: that follows the address rules alone), `bridge.job_cache.path` (`null` = the app's data folder), `bridge.job_cache.max_size_gb` (1–1000, default 5), `bridge.update_channel` `stable` | `beta`, `bridge.auto_update` (true; never applied mid-print; one update covers the tray app, the bridge and the server), `bridge.on_server_disconnect` `continue` | `pause`, `bridge.diagnostics` `minimal` | `normal` | `verbose`; detected `bridge.version`, `bridge.os`, `bridge.connectivity` (text, `null` until reported).

## Printer
**Identity:** name, photo, location, tags, enabled, make/model (from template database). Owner: user.

**Connection:** USB (COM port, baud) or Wi-Fi (driver, host, port, credential stored encrypted on the bridge), send mode (stream / SD upload if supported). Owner: user; port/baud auto-detected. From M2 a network connection is `moonraker` or `octoprint` at a private-network host and port, `connection.tls` (false) for `https`; the API key is the printer's access code, a secret on the bridge (`printers-api.md`, "Network printers (M2)").

**Capabilities:** firmware, machine type, build volume, heaters and max temps, SD upload, auto temp report, filament sensor, ABL, camera, multi-material slots, bed levelling and saved mesh, probe offset, maximum feed rates and accelerations. Owner: detected (written only by the bridge's `printer.capabilities` reports; ADR-0033).

**Machine profile:** build volume, nozzle size/material, extruder type, heated bed, max temps, start/end G-code, leveling mode, speed/accel limits, and the catalog profile the person picked. Owner: user (prefilled from what the printer reported and the catalog). The printer's effective profile takes each value from the person, then the printer, then the catalog (`printers-api.md`, "Printer profile").

**Materials loaded:** per slot: material, color, brand, remaining. Owner: user (or detected where the printer reports it).

**Calibration:** fit clearances per material (press/snug/sliding), flow, e-steps, shrinkage, hole compensation, lessons. Owner: `agent_bounded` for fit clearances and hole compensation (an agent may save a value learned from a test print, within a user-set range, default 0–1 mm, via `save_calibration`); user + system for the rest. Never a safety field.

v0 keys: `calibration.fit_clearances_mm` (per material: `{press_mm, snug_mm, sliding_mm}`) and `calibration.hole_compensation_mm` (per material, mm) are `agent_bounded`, 0–5 mm for the user; an agent may change a value only within `calibration.agent_range_mm` `{min_mm, max_mm}` (user, default 0–1 mm, 0 ≤ min ≤ max ≤ 5). `calibration.flow_pct` (50–150), `calibration.e_steps`, `calibration.shrinkage_pct` (0–5) are user-owned, `null` until set; `calibration.lessons` (notes) is system-owned.

**Safety (user only):**
| Field | Default |
|---|---|
| temperature caps | printer max |
| require bed-clear confirmation for remote start (confirmed by a person at start time; under auto-approve, the person's standing acknowledgment stands in for it, ADR-0023; never an agent or a rule) | true |
| allowed remote actions | all except raw G-code |
| after print | cool down + motors off |
| on error / disconnect | pause + notify |
| max job duration without explicit ask | 8 h |
| filament runout | pause + notify |
| raw G-code allowed | false |
| command expiry (`command_expiry_s`; may be set for the install and overridden per printer) | 60 s; at most 600 s (ADR-0016) |

v0 keys and types: `safety.max_nozzle_c`, `safety.max_bed_c` (°C, nozzle 0–500, bed 0–200; `null` = the printer's max, the lower of `machine.max_*_c` and the detected `capabilities.max_*_c` where known). A cap above the printer's known max is refused. If neither the cap nor the printer's max is known, the effective cap is unknown and the bridge refuses heating. From M2 (ADR-0045) a detected maximum only lowers a cap: the effective cap is the lower of the person's values (`safety.max_*_c`, else `machine.max_*_c`) and the detected `capabilities.max_*_c`, and with no person's value it is unknown, whatever the printer reports (Klipper's `max_temp` is a firmware shutdown limit, not a printing cap). Marlin reports no maximum, so nothing changes for USB printers. `safety.require_bed_clear` (true). `safety.allowed_remote_actions` is a list from `start`, `resume`, `heat` (set temperature), `move` (home and move), `camera`; default all of them. Pause, cancel and emergency stop are stop-direction and always allowed, so they are not in the list; raw G-code is governed by `safety.raw_gcode_allowed` alone. `safety.after_print.cool_down`, `safety.after_print.motors_off` (both true). `safety.on_error` and `safety.on_filament_runout` `pause_and_notify` (default) | `notify`. `safety.max_job_duration_s` (60 s–7 days, default 28 800). `command_expiry_s` (1–600 s): a write over 600 s is refused, and a stored value outside 1–600 resolves clamped into it. `safety.allowed_macros` (G-07, ADR-0050): the Klipper extended commands and macros a job file or raw line may call on this printer beyond the gate's own list, by name; a list of up to 64 names, each 1–64 characters from letters, digits and `_`, starting with a letter or `_`, compared case-insensitively, no name twice; default `[]` (none). Its temperature-like parameters are still checked against the caps (`safety-policy.md`, gate rule 10).

**Approval mode (user only, ADR-0023):**
| Field | Default |
|---|---|
| approval_mode (always_ask / auto_approve) | always_ask |
| auto_approve.allowed_agents (agent grants, incl. the Refab Assistant) | none |
| auto_approve.materials | none |
| auto_approve.max_nozzle_c / max_bed_c (never above the temperature caps) | — |
| auto_approve.max_duration | — |
| auto_approve.allowed_hours (e.g. overnight yes/no) | — |
| auto_approve.max_jobs_per_day (standing starts in any 24 hours; M2) | 5 |
| auto_approve.bed_clear_ack {user, printer, at} (required to turn it on; lasts 7 days; cleared when it is turned off or ended, `safety-policy.md`) | — |

v0 types: `auto_approve.allowed_agents` agent grant IDs (`agt_…`); `auto_approve.materials` material names, empty = no material is auto-approved. `auto_approve.max_nozzle_c` / `max_bed_c` `null` = up to the effective temperature cap; a value above the effective cap is refused, and so is a cap change that would leave an existing limit above it. `auto_approve.max_duration_s` `null` = up to `safety.max_job_duration_s`, never above it. `auto_approve.allowed_hours` `null` = any time, or `{start, end}` in local `HH:MM`. `auto_approve.bed_clear_ack` is `{user, printer, at}`: written by a person in the same change that turns `approval_mode` to `auto_approve`, with that person's ID (the tray, or the paired phone), this printer and the time of the change; turning the mode off (by a person or the kill switch) clears it. If no effective temperature cap is known, nothing is auto-approved. From M2 (ADR-0047): `auto_approve.max_jobs_per_day` an integer 1–100 (default 5), counted over the last 24 hours, never `null`; the acknowledgment holds for 7 days from its `at`, after which the system turns `auto_approve` off; a person renews it by writing a new acknowledgment while the mode is on; the events that end it early, and what they write, are in `safety-policy.md` ("What ends it"). When `system` writes `approval_mode` and the acknowledgment (here, and when a back-up is restored, `jobs-api.md`), it only ever turns them off.

**Local, on the bridge (owner `local`):** `allow_auto_approve` per printer, default **off**. Ticked only in the tray on the PC; the app shows it read-only. Auto-approve works only when both this and `approval_mode = auto_approve` are on.

**Camera:** source, URL, rotation/flip, snapshot interval, timelapse. Owner: user.

**Queue & availability:** accept queued jobs (yes/no/only a person's), auto-start next job (default false), schedule. Owner: user.

**Maintenance reminders:** relevel every N prints, nozzle hours, etc. Owner: user; counters system.

v0 keys for the rest of the printer: identity `identity.name` (the printer's display name once set: `printers-api.md`, "Renaming a printer"), `identity.photo`, `identity.location`, `identity.make`, `identity.model` (text or `null`), `identity.tags` (list), `identity.enabled` (true). Connection (user; discovery proposes the port and baud and the user saves them) `connection.kind` `usb` | `network`, `connection.serial_port`, `connection.baud`, `connection.driver`, `connection.host`, `connection.port`, `connection.tls` (M2, `false`), `connection.send_mode` `stream` (default) | `sd_upload`; the access code is a secret, not a field. Capabilities (detected) `capabilities.firmware`, `capabilities.build_volume_mm` `{x, y, z}`, `capabilities.max_nozzle_c`, `capabilities.max_bed_c` (`null` until reported), `capabilities.sd_upload`, `capabilities.auto_temp_report`, `capabilities.filament_sensor`, `capabilities.abl`, `capabilities.camera` (false until reported), `capabilities.material_slots` (1), and (`null` until reported, `bridge-hub-protocol.md` "Printer capabilities") `capabilities.firmware_version`, `capabilities.machine_type` (text), `capabilities.leveling` `none` | `abl` | `mesh`, `capabilities.mesh_saved`, `capabilities.heated_bed` (boolean), `capabilities.probe_offset_mm` `{x?, y?, z}` (each −500–500 mm), `capabilities.max_feedrate_mm_s` `{x, y, z, e?}` (each above 0, at most 10 000 mm/s), `capabilities.max_accel_mm_s2` `{x, y, z, e?}` (each above 0, at most 1 000 000 mm/s²). Machine profile (user, `null` until filled from the template) `machine.build_volume_mm`, `machine.nozzle_diameter_mm`, `machine.nozzle_material`, `machine.extruder` `direct` | `bowden`, `machine.heated_bed` (boolean), `machine.max_nozzle_c`, `machine.max_bed_c`, `machine.start_gcode`, `machine.end_gcode`, `machine.leveling` `none` | `manual` | `abl` | `mesh`, `machine.max_speed_mm_s`, `machine.max_accel_mm_s2`, `machine.catalog_profile` (`null`, or the catalog profile the person picked: `{id, name}` with `id` 1–64 of `a-z 0-9 _ . -` and `name` 1–64 characters, plus any of the catalog's values `build_volume_mm`, `nozzle_diameter_mm`, `nozzle_material`, `extruder`, `heated_bed`, `max_nozzle_c`, `max_bed_c`, `leveling`, `max_speed_mm_s`, `max_accel_mm_s2`, with the same types and ranges as the `machine.*` fields; the catalog's values only fill the effective profile and never set a cap). `materials_loaded` (user) is a list of `{slot, material, color, brand, remaining_g}`. Camera `camera.source` `none` (default) | `printer` | `usb` | `url`, `camera.url` (without credentials: a URL with a user or password in it is refused, since credentials are secrets), `camera.rotation` 0 | 90 | 180 | 270, `camera.flip` (false), `camera.snapshot_interval_s` (5–3600, default 30), `camera.timelapse` (false). Queue `queue.accept` `yes` (default) | `no` | `only_mine` (only jobs a person queued, not an agent's), `queue.auto_start_next` (false), `queue.schedule` (`null` = any time, or `{start, end}`). Maintenance `maintenance.relevel_every_prints`, `maintenance.nozzle_hours_reminder` (user, `null` = off) and the system counters `maintenance.prints_since_relevel`, `maintenance.nozzle_hours`.

## Materials library
type, brand, color, temps, cost/kg, density, per-printer overrides, clearances, drying reminder, properties for the agent (heat resistance, outdoor-safe, flexible). Owner: user.

## Slicing presets
Quality tiers per printer × material, passed to the slicer the user installed (OrcaSlicer or PrusaSlicer). Field locks set by the user; `agent_bounded` ranges (e.g. infill 10–60 %, walls 2–6). Supports/brim/orientation auto by default.

## Job
target (printer or routing), material, color, quality, quantity, priority, deadline, timelapse, notify. Owner: user or agent_bounded. Never overrides safety fields.

v0 keys (all `agent_bounded`, set only in the job layer): `job.target` (`prn_…`, `null` = routing: the job asked for the best printer, "Routing rules"), `job.material` (inherits `default_material`), `job.color`, `job.quality` (inherits `default_quality`), `job.quantity` (1–1000, default 1), `job.priority` `low` | `normal` (default) | `high`, `job.deadline` (timestamp or `null`), `job.timelapse` (inherits `camera.timelapse`), `job.notify` (true).

## Routing rules
M2 (ADR-0046; M2-05 builds it). A job names its printer, or asks for the **best** one (`job.target` `null`; `printer: "best"` in the API and the tools, `jobs-api.md` "Routing (M2)"). The router is a pure function of the job's facts, each printer's resolved settings and last reported state, the queue and `now`; the same inputs always give the same printer.

**When it runs.** Once when the job is made (`POST /v1/jobs`, `queue_job`, `slice`) or when `request_print` asks for `best` on a `ready` job, and again only to re-route ("Re-routing" in `job-lifecycle.md`). For a model (an uploaded model or a design version) it runs before slicing, and the job is sliced for the printer it picked. An uploaded G-code file is never routed: Refab cannot know which machine it was made for, so it names its printer (`routing_needs_a_model`).

**Hard constraints** (a printer failing any is not a candidate; the first it fails is its `reason`):
1. on this install and not removed; in the agent's printer allow-list (a printer outside it is left out silently, never named);
2. `identity.enabled` (`disabled`);
3. its bridge connected and the printer reporting a state other than `offline` (`offline`) or `error` (`error`);
4. not held for a person: not in a fault pause, not under an identity check (`needs_person`);
5. accepts the job: `queue.accept` is `yes`, or `only_mine` and a person queued it (`not_accepting`);
6. the kill switch is not engaged (then nothing is routed at all: `suspended_by_kill_switch`);
7. the job fits it, as the policy's check 5 would decide (`safety-policy.md`): its nozzle diameter, the person's `machine.nozzle_diameter_mm` the policy reads, is known (`nozzle_unknown`) and equals the job's within 0.001 mm (`nozzle_mismatch`); the job's material is in `materials_loaded` (compared without case; `material_not_loaded`); its build volume, as the policy reads it (the smaller of the person's and the detected one, per axis), is known (`size_unknown`) and the model fits it as it is or turned by multiples of 90° about Z, or the G-code's extents fit (`too_large`); its caps are known (`caps_unknown`) and, for G-code, its temperatures within them (`over_cap`);
8. for a job already sliced (re-routing, or `request_print` with `best` on a `ready` job): the same slicing profile, `slice_profile_sha256` (`not_same_profile`). A G-code file made by Refab carries the SHA-256 of the slicer profile Refab made for its printer (the run folder's profile file with the printer's name and ID left out); a printer's current profile hash is computed the same way. An uploaded G-code file has none, so its only candidate is its own printer.

**Order** among the candidates, first difference wins:
1. fewest **jobs ahead**: the printer's jobs that are not final and are past `ready` (`awaiting_approval`, `queued`, `delivering`, `awaiting_bed_clear`, `starting`, `printing`, `paused`), plus those `slicing` for it (the job being routed is never counted);
2. can start now: the local time is inside `queue.schedule` (if set) and outside quiet hours with `no_starts` (a printer that must wait comes after);
3. least recently used: the oldest time a job last finished on it (`completed`, `failed`, `cancelled`), a printer never used first;
4. the printer ID, ascending (ULIDs sort by when the printer was added).

The approval mode is **not** a criterion: routing neither seeks nor avoids a printer because of how it approves. `queue.auto_start_next`, location, cost and materials left are not criteria in M2.

**None qualifies.** At creation the call is refused and nothing is made: `409 no_printer_available` with `detail.printers: [{printer_id, name, reason}]` (only printers the caller may see). When re-routing, the job stays where it is and waits (`job.waiting_for: printer`).

**Never around approval.** Routing only chooses where a job would run. The job is then approved for that printer like any other (`always_ask`: a person's tap that names the printer; `auto_approve`: the standing decision for that printer), and a job that moves after its approval needs a new one (`job-lifecycle.md`, "Routing (M2)"; ADR-0046).

## First run (W-09, ADR-0058)
Install state, not layer keys: in no resolved view, `config.sync` or settings route, and no agent, tool or card reads or writes them (CLAUDE.md rule 6).
| Setting | Owner | Default | Where |
|---|---|---|---|
| `first_run.done` | user (tray only) | `false` for a new install; `true` for a `tray.json` written before W-09 | the tray's `tray.json` (`first_run_done`), set `true` only by the welcome screen's `Done` (`finish_first_run`, a press) |
| `printers.auto_add` (W-11; `printers.auto_add_usb` before) | user (tray only) | `true` | the server's own `usb_auto_add` table (migration 0016; the renamed key keeps the same row, so an update keeps the value a person set), written only by `PUT /v1/printers/auto-add` (tray only, human only, logged); the ports and network printers it added are kept in `usb_auto_added`, so each is added by itself at most once |
| `backups.auto` (W-11) | user (tray only) | `true` | the server's own `upkeep` table (migration 0018), written only by `PUT /v1/backups/auto` (tray only, human only, logged; no control in the window, ADR-0060). On: a back-up a day in `<data folder>\backups\`, the newest 7 kept (`desktop-app.md`, "Automatic upkeep") |
| Phone access at first start | system, then user | on, at the default route's private address, for a new install (a `tray.json` from before W-09 keeps phone access as it was) | the tray's `tray.json` (`lan_addr`, and `phone_access_initialized` once it chose one); a person changes the address in Phones & agents or `Wrong network?` |

`printers.auto_add` adds a USB printer the bridge reports as a 3D-printer board (`printer_board: true`: its USB vendor and product ID are on the USB driver's list; any other serial port, such as a phone's, is only listed in `Add printer`) with the same read-only add as `Add printer` (`desktop-app.md`, "First run"): it grants nothing physical, and every print still needs approval and the bridge's gate. From W-11 (ADR-0060 item 7) it also adds a network printer found by mDNS that the bridge checked and that needs no key (in v1 a Moonraker without a key), with the same read-only add; its temperature limits stay unknown until a person's `Looks right` (ADR-0033, ADR-0045). A network printer that needs a key is never added by itself.

`bridge.auto_update` (W-11, ADR-0060 item 1): on, the updater installs a signed newer version by itself the first time no printer is active, no job is waiting or under way and no approval or bed-clear confirmation is pending (`desktop-app.md`, "Automatic upkeep"); off, nothing is installed by itself. The tray reads it from the server (`GET /v1/upkeep`: `false` when any bridge layer sets it `false`). The window has no control for it; it is changed only with the bridge layer's settings route, by a person.

## Agent grants
**One access level for every agent: `agents.access` (ADR-0059, W-10).** `limited` or `full`, default `full`. It is the only access choice a person makes, it applies to every agent (Claude on this PC, the Refab Assistant, any other connected app), and it decides which tools the MCP server lists and which any agent may call (`mcp-tools.md`, "Scopes"):
- `full` = scopes `view, design, prepare, print, control`;
- `limited` = scopes `view, design, prepare`;
- while the kill switch is engaged every agent keeps only `view`; a revoked grant has none.

`effective_scopes(level, revoked, kill_switch)` in `refab-config` is the one function that says this; the policy, the tool layer and the services read it. Owner: user (a person only), in the Windows app (Phones & agents › Agent access) or on a paired phone (Settings › Agent access). It is not a layer key: the server keeps it in its own `agent_access` table (migration 0017, one row), written only by `PUT /v1/agents/access` (`safety-policy.md`, "Agent access"); it is in no resolved view, `config.sync` or settings route, and no tool reads or writes it. Changing it is logged (`agents.access_changed`, with the person and the old and new level) and takes effect on every agent's next call.

A **grant** is an agent's identity only: `name`, `revoked`, `suspended` (by the kill switch), its token, and its activity. Owner: user only, and only in the tray on the PC: grants are created and revoked there and nowhere else. The app shows them read-only. The install has one grant for the **Refab Assistant**, created at install, managed like any other. Grants carry no scopes and no printer list: every agent reaches every printer of the install, and the access level and the approvals are the limit. Migration 0017 drops the old `scopes` and `printers` columns; `POST /v1/grants` and `PATCH /v1/grants/{agent_id}` ignore `scopes` and `printers` in a request from an older app. Whether an agent is auto-approved on a printer is set on the printer (`auto_approve.allowed_agents`), not on the grant, and is unchanged.

Grant fields (all user-owned; agents, the Assistant included, can change none of them, not even on their own grant): `name`, `revoked`, `suspended`. A suspended grant keeps only `view`; a revoked grant has no scope. The activity log is a record, not a field; `GET /v1/grants` answers each grant's `last_used_at` (its latest `tool.called`, or `null`) from it. A grant's token is a secret, not a field: the tray shows it once and the server stores only its hash (safety policy, "Phone pairing and agent credentials").

**The install's local grant: Claude on this PC (ADR-0057, W-08).** At most one grant per install is the *local grant*, named `Claude on this PC`. Like every grant it has the access level's scopes and every printer (ADR-0059). It is an ordinary `mcp` grant in every other way: listed, edited, suspended by the kill switch and revoked like any other, and only by a person in the tray.
- **Who makes it.** Only a person: the installer's checkbox `Let Claude on this PC use Refab (Claude Code and Claude Desktop)` (on by default, on its last page), which the tray applies at its next start, or the switch `Let Claude on this PC use Refab` in the Windows app's Phones & agents. No tool, card, phone route or the window's `api` gateway reaches it (CLAUDE.md rule 6). Nothing about approvals, bed-clear, the gate or auto-approve changes: `auto_approve.allowed_agents` stays as the person set it (empty by default).
- **Its token.** Besides the usual SHA-256 hash (`agent-token.<agent id>`), the server keeps the token itself in its DPAPI store as the separate secret `local-grant-token` (`<data>\secrets\local-grant-token.dpapi`, readable only by this Windows user). It is never returned by any route, shown, logged, or written to any other file. The stdio launcher `refab-api mcp --local-grant`, run by Claude as the same Windows user, reads it there (`mcp-tools.md`, "Transports"). The grant's row in `local_grant` (one row at most) names which grant it is.
- **Routes** (all tray only: a phone gets `403 tray_only`, an agent `403 human_only`, each logged):
  - `GET /v1/grants/local` → `200 {grant}`: the local grant, or `null` when there is none (a revoked one counts as none).
  - `POST /v1/grants/local` → `201 {grant, created: true}`, or `200 {grant, created: false}` when it already exists (idempotent: one such grant at most). The answer never holds the token.
  - `DELETE /v1/grants/local` → `200 {revoked}`: revokes it (activity `grant.changed`), deletes its token's hash, the `local-grant-token` secret and its `local_grant` row. `revoked` is false when there was none.
  - `PATCH /v1/grants/{agent_id}` `{"revoked": true}` on the local grant does the same.
  - `POST /v1/grants/{agent_id}/token` on the local grant answers `409 local_grant_has_no_token`: its token is never shown; turn it off and on again for a new one.
  - `GET /v1/grants` also answers `local_agent_id`: the local grant's ID, or `null`.

## Assistant
The model provider, its address and model, the monthly usage cap, conversation retention (ADR-0038). Owner: user; usage counters system. The Assistant uses the person's own model: Anthropic's API with their key, any OpenAI-compatible endpoint (a cloud, or a server on this PC or the local network), or none. Keys are secrets, entered only in a secure input, held with DPAPI, and never settings fields. The usage cap guards the person's own spend.

| Field | Owner | Default |
|---|---|---|
| model provider | user | `anthropic` |
| address (OpenAI-compatible only) | user | none |
| model | user | `claude-sonnet-5-5` |
| monthly usage cap | user | 5 000 000 tokens a month |
| conversation retention | user | 90 d |
| usage this month | system | — |

v0 keys and types:
- `assistant.provider`: `anthropic` \| `openai_compatible` \| `none`. `anthropic` calls the Claude Messages API at `https://api.anthropic.com` (no other address); `openai_compatible` calls the Chat Completions API at `assistant.base_url`; `none` makes no model request at all, and the Assistant reports `turned_off` (`app-socket.md`, "Degraded states").
- `assistant.base_url`: an absolute URL, at most 2048 characters, or `null`. Used only while the provider is `openai_compatible`, and then required (not `null`); kept, unused, under the other two, so turning the provider back restores it. Requests go to `{base_url}/chat/completions` (and `{base_url}/models` for the list of models). It must pass the address rules (`safety-policy.md`, "The Assistant's model (ADR-0038)"): `https`, or `http` only to a loopback or private-network address; no user name or password, no query, no fragment; not one of the server's own listeners. Saved without a trailing `/`. Examples: `http://127.0.0.1:11434/v1` (Ollama on this PC), `http://192.168.1.20:1234/v1` (LM Studio on another PC), `https://openrouter.ai/api/v1`. The address is not a secret: it is shown and logged like any value, so an address that holds a secret in its path is not supported (a key goes only in the `Authorization` header).
- `assistant.model`: free text, since IDs vary by provider. Under `anthropic`: 1–64 of `a-z 0-9 - .` (as before). Under `openai_compatible`: 1–128 of `A-Z a-z 0-9 . _ - : / @ +`, no spaces (`llama3.1:8b`, `openai/gpt-…`, `Qwen/Qwen2.5-7B-Instruct`). Under `none`: kept, unused, and checked against the provider it is next used with.
- `assistant.monthly_cap_tokens` (1 – 10<sup>12</sup>): counted as the provider reports usage (input, output, cache-write and cache-read tokens alike), or as the server estimates it when the provider reports none (`app-socket.md`, "Usage meter"), per calendar month in UTC.
- `assistant.retention_days` (1–3650): conversation messages older than this are deleted.

A change is checked as a whole, against the provider it leaves in place: one that leaves `assistant.model` invalid for that provider, or `openai_compatible` without a `base_url`, is `422 invalid_value` naming the key, and nothing changes. The settings forms fill in the provider's default model (`claude-sonnet-5-5` for Anthropic; none for an OpenAI-compatible endpoint, where the person types one or picks one the endpoint lists). In v0 these keys are held by the Assistant service, not yet as a layer of `refab-config`, with a version number that each change raises: only a person changes them (`PATCH /v1/assistant/settings`, `app-socket.md`), and each change is written to the activity log with the old and new values; history and revert come when they move into the install layer.

The secrets: `model-api-key` (Anthropic) and `openai-compatible-api-key` (optional: local servers usually need none), each used only by its own provider; the second is bound to the origin it was entered for (`app-socket.md`, "The model API keys"). The usage counters, the last connection check, the conversation and its summaries are system-owned (`app-socket.md`).

## Classes: set-up and safety (ADR-0037)
Every settings key has exactly one class. The class is the ceiling on who may ever write a key; the owner says who writes it today.
- **Set-up** (`setup`): what the printer *is* and what is on it, and preferences that decide nothing about safety. Only a set-up key may have the owner `assistant` or `agent_bounded`, so an agent may write it, through its own tool and nothing else.
- **Safety** (`safety`): temperature caps and everything the caps are read from, the build volume the policy checks, the approval mode and auto-approve, allowed actions and raw G-code, the queue's auto-start and schedules, quiet hours, start and end G-code, the connection, anything that picks a program, a path or an address Refab uses, the Assistant's own limits, grants and scopes, retention of the person's data, and every limit on agents. A safety key is owned by `user`, `local`, `detected` or `system`. **No agent writes a safety key, through any tool or route** (CLAUDE.md rule 6, unchanged). An agent can only propose one, and only a person's tap on the human-only `SettingsCard` saves it (`mcp-tools.md`, `request_settings_change`).
- **When in doubt, a key is safety.** A new key joins the tables below, with its class, in the same change that adds it; a key missing from them is treated as safety. `refab-config` holds the class beside the owner, and a test checks that every field has a class and that no `safety` field has the owner `assistant` or `agent_bounded` (M1-26).
- **Secrets are not keys** and have no class: they are never proposed, never written by an agent and never shown to one.

Where a section above says `Owner: user` for a key the tables below give the owner `assistant`, the tables are current: ADR-0037 amends ADR-0033 for the profile's set-up facts. The sections above keep their wording until their next edit (M1-22 is changing the Printer section in parallel).

### Install, location and bridge
| Key | Owner | Class | Why |
|---|---|---|---|
| `units` | user | setup | Display only |
| `time_zone` | user | safety | Quiet hours, schedules and auto-approve's allowed hours are read in it |
| `default_material` | user | setup | A default for new jobs; the policy checks each job's material against the printer |
| `default_quality` | user | setup | A default for new jobs |
| `default_approval_mode` | user | safety | The approval mode |
| `notifications.windows` | user | safety | Whether the person hears about approvals, failures and faults on the PC |
| `retention.photos_days`, `retention.gcode_days` | user | safety | Deletes the person's data |
| `location.name`, `location.icon` | user | setup | Labels |
| `quiet_hours` | user | safety | No starts in quiet hours |
| `bridge.name` | user | setup | A label |
| `bridge.start_with_windows`, `bridge.keep_awake`, `bridge.on_server_disconnect` | user | safety | Whether a running print is watched, kept awake or paused |
| `bridge.discovery.enabled`, `bridge.discovery.networks` | user | safety | Which networks the PC searches |
| `bridge.job_cache.path`, `bridge.job_cache.max_size_gb` | user | safety | A path on the PC, and its disk use |
| `bridge.update_channel`, `bridge.auto_update` | user | safety | Picks the program Refab runs |
| `bridge.diagnostics` | user | safety | What is written to logs |
| `bridge.version`, `bridge.os`, `bridge.connectivity` | detected | setup | Reports |

The install's, the location's and the bridge's set-up keys stay owned by `user` in v1: no tool writes them, and an agent proposes them with `request_settings_change`.

### Printer
| Key | Owner | Class | Why |
|---|---|---|---|
| `identity.name`, `identity.photo`, `identity.location`, `identity.tags` | assistant | setup | Labels (see "Names on approval cards" below) |
| `identity.notes` (new: text, at most 2000 characters; `null`) | assistant | setup | Notes about the printer: data, never an instruction |
| `identity.make`, `identity.model` | user | safety | They pick the catalog profile, whose caps and build volume fill the effective profile (ADR-0033) |
| `identity.enabled` | user | safety | Starts, heating and moves need it |
| `connection.kind`, `connection.serial_port`, `connection.baud`, `connection.driver`, `connection.host`, `connection.port`, `connection.send_mode` | user | safety | Which device the bridge sends commands to, and how a file reaches it |
| `connection.tls` (M2: boolean, default `false`) | user | safety | How the bridge reaches the printer (`https` with a checked certificate) |
| `capabilities.max_nozzle_c`, `capabilities.max_bed_c`, `capabilities.build_volume_mm` | detected | safety | The caps and the build volume are read from them |
| `capabilities.firmware`, `capabilities.sd_upload`, `capabilities.auto_temp_report`, `capabilities.filament_sensor`, `capabilities.abl`, `capabilities.camera`, `capabilities.material_slots` | detected | setup | Reports |
| The `capabilities.*` keys M1-22 adds (ADR-0033: levelling state and mesh, probe offset, steps per mm, maximum feed rates and accelerations, firmware build) | detected | setup | Reports. A heater limit or a volume among them is safety, like the three above. As built: `capabilities.firmware_version`, `capabilities.machine_type`, `capabilities.leveling`, `capabilities.mesh_saved`, `capabilities.probe_offset_mm`, `capabilities.max_feedrate_mm_s`, `capabilities.max_accel_mm_s2` are setup; `capabilities.heated_bed` is safety (whether a bed heater may be used, like `machine.heated_bed`) |
| `machine.build_volume_mm` | user | safety | The build volume the policy checks |
| `machine.max_nozzle_c`, `machine.max_bed_c` | user | safety | The caps are read from them |
| `machine.heated_bed` (ADR-0033's "heated bed", if M1-22 adds it) | user | safety | Whether a bed heater may be used |
| `machine.start_gcode`, `machine.end_gcode` | user | safety | G-code that runs on the printer |
| `machine.catalog_profile` (the catalog profile the person picked, if M1-22 stores one) | user | safety | It fills the caps and the build volume |
| `machine.nozzle_diameter_mm` | assistant | setup | Policy-relied (below) |
| `machine.nozzle_material` | assistant | setup | |
| `machine.extruder` | assistant | setup | |
| `machine.hotend` (new: text, at most 64 characters, such as `stock MK8`, `E3D V6`; `null`) | assistant | setup | |
| `machine.leveling` | assistant | setup | |
| `machine.probe` (new: `none` \| `bltouch` \| `inductive` \| `strain_gauge` \| `other`; `null`) | assistant | setup | |
| `machine.mesh_saved` (ADR-0033's "whether a mesh is saved": bool or `null`) | assistant | setup | A record: saving a mesh on the printer is a firmware command, and no set-up change sends one |
| `machine.bed_surface` (new: text, at most 64 characters, such as `textured PEI`, `glass`; `null`) | assistant | setup | |
| `machine.max_speed_mm_s`, `machine.max_accel_mm_s2` | assistant | setup | For slicing only; the firmware keeps its own limits |
| `materials_loaded` | assistant | setup | Policy-relied (below). Where the printer reports it, the value is recorded as `detection` |
| `calibration.fit_clearances_mm`, `calibration.hole_compensation_mm` | agent_bounded | setup | Within `calibration.agent_range_mm`, through `save_calibration` or `update_printer_setup` |
| `calibration.agent_range_mm` | user | safety | A limit on agents |
| `calibration.flow_pct`, `calibration.e_steps`, `calibration.shrinkage_pct` | assistant | setup | Records for slicing. `calibration.e_steps` is the value **as recorded**: changing it never sends `M92` or `M500` (the gate refuses both without raw G-code) |
| `calibration.lessons` | system | setup | |
| `safety.max_nozzle_c`, `safety.max_bed_c`, `safety.require_bed_clear`, `safety.allowed_remote_actions`, `safety.after_print.cool_down`, `safety.after_print.motors_off`, `safety.on_error`, `safety.on_filament_runout`, `safety.max_job_duration_s`, `safety.raw_gcode_allowed`, `safety.allowed_macros` | user | safety | |
| `command_expiry_s` | user | safety | |
| `approval_mode`, `auto_approve.allowed_agents`, `auto_approve.materials`, `auto_approve.max_nozzle_c`, `auto_approve.max_bed_c`, `auto_approve.max_duration_s`, `auto_approve.allowed_hours`, `auto_approve.bed_clear_ack` | user | safety | |
| `auto_approve.max_jobs_per_day` | user | safety | A limit on agents (M2, ADR-0047) |
| `allow_auto_approve` | local | safety | Tray only |
| `camera.source`, `camera.rotation`, `camera.flip`, `camera.snapshot_interval_s`, `camera.timelapse` | assistant | setup | |
| `camera.url` | user | safety | An address the PC connects to |
| `queue.accept`, `queue.auto_start_next`, `queue.schedule` | user | safety | Whose jobs run, and starts without a tap |
| `maintenance.relevel_every_prints`, `maintenance.nozzle_hours_reminder` | assistant | setup | Reminders |
| `maintenance.prints_since_relevel`, `maintenance.nozzle_hours` | system | setup | Counters, kept from the logbook (`printer-logbook.md`, "Counters") |

### Job, and settings that are not layer keys yet
| Key or setting | Owner | Class | Why |
|---|---|---|---|
| `job.target`, `job.material`, `job.color`, `job.quality`, `job.quantity`, `job.priority`, `job.deadline`, `job.timelapse`, `job.notify` | agent_bounded | setup | The policy checks each job against the printer's safety keys |
| Materials library (no keys yet) | user | setup | When it gets keys, they are `assistant`, except anything the policy reads |
| Slicing presets: tier and profile choices (no keys yet) | user | setup | When they get keys, choices that are not limits are `assistant` |
| Slicing presets: field locks and `agent_bounded` ranges | user | safety | Limits on agents |
| The slicer program's path (the window's Settings › Slicer) | user | safety | It picks a program Refab runs. Not a layer key: install state in the data folder, `slicer.json` (`{"path": …}`), written only by a person at the PC with `PUT /v1/slicer` once the server has checked the program is OrcaSlicer or PrusaSlicer, and cleared by `POST /v1/slicer/find` (`jobs-api.md`, "Slicer"). It is in no resolved view, `config.sync` or back-up. `REFAB_SLICER_PATH` still overrides it, for development only |
| `assistant.provider` | user | safety | Picks where the conversation and tool results are sent (ADR-0038) |
| `assistant.base_url` | user | safety | An address Refab sends data, and a key, to (ADR-0038) |
| `assistant.model` | user | safety | Picks the model, and so the spend, at that address (ADR-0038) |
| `assistant.monthly_cap_tokens`, `assistant.retention_days` | user | safety | The Assistant's own limits, the person's spend and data |
| Agent grants: `name`, `revoked`, `suspended` (tray only); `agents.access` (`limited` \| `full`; the tray or a paired phone, not a layer key, ADR-0059) | user | safety | Permissions |
| Paired phones (and each one's remote access); the kill switch | user | safety | Human-only install state |
| The first run: `first_run.done`, `printers.auto_add` (see "First run") | user (tray only) | safety | Whether printers are added by themselves, and what the window shows first; not layer keys |
| Daily back-ups: `backups.auto` (see "First run") | user (tray only) | safety | Writes the person's data to disk every day; not a layer key |
| The remote link: `remote_link.enabled`, `remote_link.port` (47102), `remote_link.stun_servers`, `remote_link.port_mapping` (true) | user (tray only) | safety | It decides whether anything outside the local network can reach the PC (ADR-0055, `remote-link.md`). Not layer keys: the server's own `remote_link` table (migration 0014), written only by `POST /v1/remote-link` (the switch) and the kill switch; in no resolved view, `config.sync` or settings route |

### Source marks, history and Undo
- **Source marks.** For every key a printer layer sets, the server keeps a mark: who wrote the current value (`person`, as `tray` or `phone:<id>`; `agent`, with its grant ID and name; `detection`; `system`), the version that wrote it, the time, and for an agent's value whether a person has **confirmed** it since (`{by, at}`, or `null`). The settings document carries them as `marks` (`printers-api.md`). The app and the window show them in plain words: `Set by you`, `Told the Assistant` (an agent's value; an outside agent by its name), `From printer`, `Usual for this model`, and `Checked by you` once a person confirmed it.
- **History.** An agent's change is a settings version like any other: its actor is the agent, its `reason` the person's words, and it names its logbook entry. `GET /v1/settings/printer/{printer_id}/versions` lists it.
- **Undo** (a person only, `printers-api.md`): undoes one version by writing back, for each key that version wrote, the value it had before. It is refused (`409 changed_since`) if a later version wrote any of those keys, so an Undo never overwrites a newer change; the person then edits the value. It is a new change by the person, checked like any other, and it marks the version and its logbook entry `undone`. The app and the window offer it on each agent change. An agent corrects its own change with another `update_printer_setup`.
- **Confirming** (a person only): marks an agent's value confirmed by this person, without changing it (`printers-api.md`, "Confirming a value"). Approving a start whose approval card showed an agent's value confirms that value too. A later agent change to the key clears the confirmation.
- **Policy-relied set-up keys:** `machine.nozzle_diameter_mm` and `materials_loaded`, the set-up keys the policy reads to decide a start (`safety-policy.md`, check 5). Under `auto_approve`, an agent's value of one of them that no person has confirmed makes a start `needs_human` (`safety-policy.md`, "Setting classes"). A set-up key the policy starts to read joins this list in the same change.
- **Names on approval cards.** An agent may not give a printer a name another printer of the install has (compared without case and spaces): `422 invalid_value`. Where an approval card or a bed-clear confirmation shows a printer whose name an agent set and no person confirmed, it shows the mark `Named by the Assistant` and the printer's connection (`USB · COM3`), so a renamed printer is not mistaken for another.

### Keys M2 adds
New keys the M2 packages add to `refab-config`. Each is listed here, with its class, until the package that adds it moves its row into the tables above **in the same change as the code** (a test holds those tables equal to `refab-config`'s fields, so a row may not appear there before its field exists). Until then a key missing from the tables is `safety` anyway ("When in doubt, a key is safety").

Both M2 keys (`connection.tls`, M2-04; `auto_approve.max_jobs_per_day`, M2-06) are now in the tables above; none is waiting here.
