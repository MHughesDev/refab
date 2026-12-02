# Configuration model (draft v0)

Settings are layered (ADR-0010): **account → location → bridge → printer → job**. Each layer stores only what it overrides; a resolver merges them. Every field has an **owner** that controls who may change it:

- `user` — only the user, through the app (all safety and permission fields)
- `agent_bounded` — the user or an agent, within limits the user sets
- `detected` — read from the printer/bridge, shown read-only (re-detect button)
- `system` — managed by the platform

All changes are versioned with actor and timestamp, and can be reverted.

## Account
| Field | Owner | Default |
|---|---|---|
| units (mm / in) | user | mm |
| time_zone | user | from phone |
| default_material | user | PLA |
| default_quality (draft/standard/fine/strong) | user | standard |
| approval_rule | user | always_ask |
| notifications (channels × events) | user | push: done, failed, needs attention, approval |
| retention (photos / scans / gcode / cad) | user | 90 d / 90 d / 90 d / forever |
| security (2FA, sessions, devices) | user | 2FA prompted |

## Location (optional)
name, icon, quiet hours (no starts / no notifications), visibility. Owner: user.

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

## Printer
**Identity:** name, photo, location, tags, enabled, make/model (from template database). Owner: user.

**Connection:** USB (COM port, baud) or Wi-Fi (driver, host, port, credential stored encrypted on the bridge), send mode (stream / SD upload if supported). Owner: user; port/baud auto-detected.

**Capabilities:** firmware, build volume, heaters and max temps, SD upload, auto temp report, filament sensor, ABL, camera, multi-material slots. Owner: detected.

**Machine profile:** build volume, nozzle size/material, extruder type, max temps, start/end G-code, leveling mode, speed/accel limits. Owner: user (pre-filled from template).

**Materials loaded:** per slot: material, color, brand, remaining. Owner: user (or detected where the printer reports it).

**Calibration:** fit clearances per material (press/snug/sliding), flow, e-steps, shrinkage, hole compensation, lessons. Owner: user + system (filled from clearance test and print feedback); agents read it.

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

**Camera:** source, URL, rotation/flip, snapshot interval, timelapse, visibility. Owner: user.

**Queue & availability:** accept queued jobs (yes/no/only mine), auto-start next job (default false), schedule. Owner: user.

**Maintenance reminders:** relevel every N prints, nozzle hours, etc. Owner: user; counters system.

## Materials library
type, brand, color, temps, cost/kg, density, per-printer overrides, clearances, drying reminder, properties for the agent (heat resistance, outdoor-safe, flexible). Owner: user.

## Slicing presets
Quality tiers per printer × material. Field locks set by the user; `agent_bounded` ranges (e.g. infill 10–60 %, walls 2–6). Supports/brim/orientation auto by default.

## Job
target (printer or routing), material, color, quality, quantity, priority, deadline, timelapse, notify. Owner: user or agent_bounded. Never overrides safety fields.

## Routing rules
Hard constraints: fits bed, material loaded, nozzle matches, printer idle/enabled, schedule allows. Preferences (ordered): soonest finish, same location, least used, cheapest. If none qualifies: wait or ask.

## Agent grants
scopes, printer allow-list, approval rule per grant (subject to account rule), monthly credit cap, activity log, revoke. Owner: user only.

## Photo → CAD pipeline
accuracy target (±0.1–0.2 mm), scale reference type, processing quality, output (CAD+STL / mesh only / auto), caliper prompts for fits, photo guidance and minimum count, photo retention. Owner: user.
