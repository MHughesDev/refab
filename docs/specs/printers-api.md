# Bridges, printers and settings: HTTP API (draft v0)

The routes the app and the tray use to see the PC's bridge, add, list, remove and stop printers, find printers on USB, and read and change settings (M1-07, M1-08, M1-19). They call the same application services as the agent tools (`services/api › fleet`, `› config`; ADR-0012, ADR-0021); a route holds no rule of its own. Printer state comes from the bridge, the server keeps a shadow copy (ADR-0004). Settings, owners and the resolver are in `configuration.md`; the bridge messages are in `bridge-hub-protocol.md`.

Every route is under `/v1/…`, needs a credential (`safety-policy.md`, "Phone pairing and agent credentials") and is served on both listeners. Errors are `{"error": {"code", "message", …}}`; a request without a valid credential gets `401` (`unauthenticated`, `invalid_credential` or `credential_expired`) and nothing else. **Human-only** routes answer an agent credential `403 human_only` before reading the body, and log the attempt (`human_only.refused`). "`view`" means a person, or an agent whose grant holds `view`; an agent without it gets `403 scope_missing`. A body that does not parse, or has a field the route does not know, is `400 bad_request`.

## Objects

**Device** (`{device}`): a paired bridge, the tray's bridge core on the PC.

| Field | Type | Meaning |
|---|---|---|
| `device_id` | `dev_…` | |
| `name` | string | The PC's name, as the tray paired it. |
| `online` | bool | A live hub session right now. |
| `last_seen_at` | int? | Last traffic, Unix seconds. |
| `revoked` | bool | The pairing was removed in the tray; it cannot connect. |
| `config_version` | int | The settings version last built for it. |

**Printer** (`{printer}`): a printer and its shadow state. It never holds an access code.

| Field | Type | Meaning |
|---|---|---|
| `printer_id` | `prn_…` | |
| `device_id` | `dev_…` | The bridge it is on. |
| `name` | string | The display name, 1–64 characters: the printer layer's `identity.name` when it sets one, else the name it was added with (see "Renaming a printer"). |
| `driver` | string | The driver module (`marlin_usb`, …). |
| `connection` | connection | As in `printer.add`: `{kind: "usb", port, baud?}` or `{kind: "network", host, port?}`. |
| `discovery_key` | string? | The `printer.discovered` key it was added from. |
| `state` | printer state? | Last reported by the bridge; `null` until it reports. |
| `local_settings` | `{allow_auto_approve}`? | Last reported bridge-local settings (read-only). |
| `telemetry` | telemetry? | Last telemetry. |

**Settings document** (`SettingsDoc`): `{scope, id, version, layer, resolved, violations, local?}`. `scope` is `install`, `bridge` or `printer`; `id` is `install` or the bridge's or printer's ID; `version` the layer's version (`0` before its first change); `layer` the keys this layer sets (flat dotted keys); `resolved` the complete resolved view, nested by the dotted key (`safety.max_nozzle_c` is `resolved.safety.max_nozzle_c`); `violations` the rules the resolved view breaks (normally none); `local` (printers only) the bridge-local settings as last reported, `{"allow_auto_approve": false}` until a report.

**Change** (`Changed`): `{version, writes, settings}`: the layer's new version, every write applied (`{key, value}` or `{key, unset: true}`, including writes the rules added, such as clearing the acknowledgment), and the settings document after it.

## Bridges
| Route | Who | Answer |
|---|---|---|
| `GET /v1/devices` | `view` | `200 {devices: [device]}`, oldest first |

Pairing and removing a bridge happen only in the tray, over the hub's loopback endpoints (`bridge-hub-protocol.md`).

## Printers
| Route | Who | Body | Answer |
|---|---|---|---|
| `GET /v1/printers` | `view` | | `200 {printers: [printer]}`, oldest first; an agent sees only the printers in its grant's allow-list |
| `GET /v1/printers/{printer_id}` | `view` | | `200 {printer}`; `404 not_found` if unknown, removed, or outside an agent's allow-list |
| `GET /v1/printers/{printer_id}/profile` | `view` | | `200 {profile}` (see "Printer profile"); `404 not_found` as above |
| `POST /v1/printers/scan` | human-only | `{}` or none | `200 {found: [found printer], note?}` (see "Finding printers") |
| `POST /v1/printers` | human-only | add printer | `201 {printer, access_code_relayed}` |
| `PATCH /v1/printers/{printer_id}` | human-only | `{name}` | `200 {printer}` (see "Renaming a printer") |
| `DELETE /v1/printers/{printer_id}` | human-only | | `200 {removed: true, relayed}` |
| `POST /v1/printers/{printer_id}/stop` | human-only | | `202 {sent: "printer.emergency_stop"}` |

**Adding a printer.** Body: `{device_id, name, driver, connection, access_code?, discovery_key?}`. `name` is trimmed and must be 1–64 characters (`400 bad_request`); `driver` is `[a-z0-9_]{1,32}`; `connection` as in `printer.add`. The bridge must be paired and not revoked (`404 not_found`). The server stores the printer, with an empty printer settings layer, only if `printer.add` reached the bridge's live session; otherwise nothing is stored and the answer is `409 bridge_offline`. Then it sends the bridge a fresh `config.sync`. The access code is relayed once inside `printer.add` and never stored, logged or answered; `access_code_relayed` says whether one was sent. The activity log records `printer.added` (or `printer.add_failed`) with the person, never the code.
- A new printer starts in `always_ask`: its layer sets nothing, the field's default is `always_ask`, and `approval_mode` never inherits the install's `default_approval_mode` (`configuration.md`).
- Its machine profile is unset (`machine.*` `null`), so its temperature caps are unknown and the policy and the bridge refuse heating and starts until a person fills the profile or the caps. The app does this right after adding, as an ordinary settings change by the person (see "Printer profile").

**Renaming a printer** (G-01). A printer has one display name, and one place it is changed: the printer layer's `identity.name` (`configuration.md`, a set-up key owned by `assistant`). The `name` stored when the printer was added is kept as it was and is the display name only while the layer sets no `identity.name`; every place that shows a printer's name (this API's `{printer}`, jobs, approval requests and cards, notifications, the activity's words, projects' print jobs, the tools) reads the display name, so a rename shows everywhere at once. Undoing or reverting a rename that unsets `identity.name` brings back the name it was added with.
- `PATCH /v1/printers/{printer_id}` `{name}` is the person's Rename: `name` is trimmed and must be 1–64 characters (`400 bad_request`). It is one settings change by the person, `{set: {"identity.name": name}}`, through the same service and rules as `PATCH /v1/settings/printer/{printer_id}` (a version, the activity log's `settings.changed`, the `setup_changed` logbook entry `Changed in settings` with its Undo, a fresh `config.sync`), and answers the printer with its new name. An unknown or removed printer is `404 not_found`. A person may give two printers the same name; the app does not stop them.
- An agent credential gets `403 human_only` on the route. A name is a set-up value, not a safety one (`safety-policy.md`, "Setting classes"): an agent renames a printer with `update_printer_setup` (`{"identity.name": …}`, scope `prepare`, `mcp-tools.md`), which changes the same key, so the new name shows everywhere in the same way and the person can undo it. An agent may not give a printer a name another printer has (`422 invalid_value`, `configuration.md`, "Names on approval cards").

**Removing a printer** marks it removed, sends `printer.remove` when the bridge is connected (`relayed`), and a fresh `config.sync` without it. `404 not_found` if it is unknown or already removed.

**Stop Printer** sends `printer.emergency_stop` at once (Control class, always allowed). `404 not_found` if the printer is unknown; `503 unavailable` if the bridge is not connected (the message says to use the printer's power switch). The tray's own Stop reaches the bridge directly and works without the server (`safety-policy.md`).

## Finding printers
`POST /v1/printers/scan` asks every connected bridge to list the printers it can see, and answers with what they found. It is a Prepare-class action: the bridge lists its USB serial ports and opens none of them, so nothing on a printer moves, heats or resets.

1. The server subscribes to the hub's fan-out of bridge reports **before** it sends anything, so no report is missed.
2. It sends `discovery.scan` (device-scoped, a fresh command ID and the default 60 s expiry, once, never re-sent) to every bridge with a live session.
3. It collects the `printer.discovered` reports of those bridges until each has finished, with its `result` for the scan or an ack other than `accepted` (`rejected`, `expired`, `duplicate`), or until **3 s** have passed, whichever is first. A bridge that has not finished by then is answered with what it reported so far.
4. It answers `200 {found, note?}` and writes `printer.scan` to the activity log: the person, the number of bridges asked, ports found and bridges that did not finish.

**Found printer** (one per bridge and `discovery_key`; a later report of the same key replaces an earlier one; ordered by bridge, then by `address`):

| Field | Type | Meaning |
|---|---|---|
| `device_id` | `dev_…` | The bridge that sees it. |
| `discovery_key` | string | Stable per physical printer on that bridge (`usb:COM3`). |
| `transport` | `usb` \| `network` | |
| `driver` | string? | The driver that would handle it (`marlin_usb`), if the bridge knows. |
| `name` | string? | The name the port or printer reports (a USB product name). |
| `model` | string? | The model the printer reports. |
| `address` | string? | The COM port, or `host:port`. |
| `added_printer_id` | `prn_…`? | A printer on this install already uses it: same bridge, and the same `discovery_key` or a USB connection on the same port (compared without case). `null` otherwise. An agent's scan (`scan_for_printers`) leaves out an entry whose printer is outside its grant's allow-list. |

`note` is a plain sentence for the person, present only when something is missing: no bridge is connected (`found` is then empty: "The Refab tray on your PC is not connected…"), or a bridge did not finish within 3 s. A scan never fails because a bridge is offline or slow.

The route itself is the person's: an agent credential gets `403 human_only`. Agents scan with the `scan_for_printers` tool (`mcp-tools.md`, scope `prepare`; ADR-0029), which calls the same service; the service takes a person or a grant holding `prepare` (`403 scope_missing` without it), and the activity log names the agent.

**An agent adding a found printer** (`add_printer` tool, scope `prepare`; ADR-0029) calls the same add service as `POST /v1/printers`, which stays human-only as a route. Its input is `{device_id, discovery_key, name}`; the server looks the entry up in a fresh scan of that bridge (`404 not_found` if the bridge does not see it now, `409 already_added` if it has an `added_printer_id`) and builds the connection itself: v1 accepts only a USB entry with a `driver` (`connection: {kind: "usb", port: <address>, baud: 115200}`), anything else is `400 bad_request` with a message telling the person to add it from Printers in the app. No access code is ever taken from an agent. The printer is added exactly as a person's would be, `always_ask` and with no machine profile, and no settings change follows: the person picks the profile in the `SettingsCard` (`machine_profile`) the Assistant places. The activity log records the fresh scan (`printer.scan`) and `printer.added` (or `printer.add_failed`) with the agent.
- The service takes a person or a grant holding `prepare` (`403 scope_missing` without it, logged as `printer.add_failed`); the kill switch suspends `prepare`, so a suspended agent cannot add a printer. The name is checked (1–64 characters after trimming) before the scan.
- The new printer is in no grant's printer allow-list: an agent whose grant lists printers does not see it, in any tool, until a person adds it to that list in the tray. The tool says so in its result (`in_allow_list: false`).
- Through the tool layer a `400 bad_request` is `bad_input`, as for every tool (`mcp-tools.md`, "Slice tools: schemas").

**Adding a found printer.** The app adds the chosen entry with `POST /v1/printers`: its `device_id`, `driver` and `discovery_key`, the name the person gives, and for a USB port `connection: {kind: "usb", port: <address>, baud: 115200}`. An entry with `added_printer_id` is shown as already added and is not offered.

## Printer profile
A printer's profile is what Refab knows about the machine itself: the facts the policy checks (build volume, nozzle), slicing uses, and design uses to split a part too large for the bed (ADR-0033). Each value has three possible sources, and the **effective** value is the first one known:
1. **the person**: `machine.*` (owner `user`), what they saved in the app's profile form;
2. **the printer**: `capabilities.*` (owner `detected`), what the bridge read from the printer through read-only queries and reported (`bridge-hub-protocol.md`, "Printer capabilities"; `printer-driver-interface.md`, "Detection");
3. **the catalog**: the catalog profile the person picked, as recorded in `machine.catalog_profile`.

**Profile** (`{profile}`): `{printer_id, catalog_profile, values, temperature_caps}`.
- `catalog_profile`: `{id, name}` of the catalog profile the person picked, or `null`.
- `values`: every field below, each `{value, source}` with `source` `person`, `detected` or `catalog`; a field no source knows is `{value: null, source: null}`.
- `temperature_caps`: `{nozzle_c, bed_c}`, the caps the policy and the bridge enforce (`configuration.md`, `safety.max_*_c`), `null` where unknown. A catalog value never sets a cap: it shows in `values`, but the caps come only from the person's settings and what the printer reported.

| Field | The person | The printer | The catalog |
|---|---|---|---|
| `build_volume_mm` `{x, y, z}` | `machine.build_volume_mm` | `capabilities.build_volume_mm` | yes |
| `nozzle_diameter_mm` | `machine.nozzle_diameter_mm` | (not reported) | yes |
| `nozzle_material` | `machine.nozzle_material` | (not reported) | yes |
| `extruder` | `machine.extruder` | (not reported) | yes |
| `leveling` | `machine.leveling` | `capabilities.leveling` | yes |
| `mesh_saved` | | `capabilities.mesh_saved` | |
| `heated_bed` | `machine.heated_bed` | `capabilities.heated_bed` | yes |
| `probe_offset_mm` `{x?, y?, z}` | | `capabilities.probe_offset_mm` | |
| `max_nozzle_c`, `max_bed_c` | `machine.max_nozzle_c`, `machine.max_bed_c` | `capabilities.max_nozzle_c`, `capabilities.max_bed_c` | yes |
| `max_speed_mm_s` | `machine.max_speed_mm_s` | the lower of the X and Y maximum feed rates (`capabilities.max_feedrate_mm_s`), rounded down | yes |
| `max_accel_mm_s2` | `machine.max_accel_mm_s2` | the lower of the X and Y maximum accelerations (`capabilities.max_accel_mm_s2`), rounded down | yes |
| `firmware` | | `capabilities.firmware` | |
| `machine_type` | | `capabilities.machine_type` (the `MACHINE_TYPE` of Marlin's `M115`, e.g. `Ender-3`) | |

**Who writes what.**
- Only a person writes `machine.*`, through `PATCH /v1/settings/printer/{printer_id}`; an agent gets `403 settings_change_refused` (rule 6). The profile is read-only for agents: they read it with `get_printer_profile` (scope `view`), and no tool writes it.
- Only the bridge's reports write `capabilities.*` (actor `detection`); a person or an agent writing one gets `403 settings_change_refused`. A report that changes the stored values is one version of the printer's layer (`actor_kind: detection`), logged as `printer.capabilities_detected` with the system as the actor, and the bridge then gets a fresh `config.sync`; a report that changes nothing writes nothing. A value the printer no longer reports is unset, and one outside its field's range is left out.

**The catalog** lives in the app, not the server. When the person picks a catalog profile (right after adding the printer, or later in its settings), the app saves, as one settings change by the person (`PATCH /v1/settings/printer/{printer_id}`): `machine.catalog_profile`, the picked profile's `id`, `name` and values, so the server knows which one was picked and what it said; and the values the person confirmed in the form as `machine.*`. The catalog (G-01: four Creality models; one table in `packages/client`, `status/catalog.ts`, used by the phone and the Windows app alike):

| Profile (`id`) | Matched by | Values |
|---|---|---|
| Creality Ender 3 (stock firmware) (`creality_ender_3`) | `Ender 3` | `build_volume_mm` `{x: 220, y: 220, z: 250}` · `nozzle_diameter_mm` `0.4` · `max_nozzle_c` `260` · `max_bed_c` `110` · `heated_bed` `true`; and `identity.make` `"Creality"` · `identity.model` `"Ender 3"` |
| Creality Ender 3 Pro (stock firmware) (`creality_ender_3_pro`) | `Ender 3 Pro` | `build_volume_mm` `{x: 220, y: 220, z: 250}` · `nozzle_diameter_mm` `0.4` · `extruder` `bowden` · `leveling` `manual` · `max_nozzle_c` `255` · `max_bed_c` `110` · `heated_bed` `true`; and `identity.make` `"Creality"` · `identity.model` `"Ender 3 Pro"` |
| Creality Ender 3 V2 (stock firmware) (`creality_ender_3_v2`) | `Ender 3 V2` | `build_volume_mm` `{x: 220, y: 220, z: 250}` · `nozzle_diameter_mm` `0.4` · `extruder` `bowden` · `leveling` `manual` · `max_nozzle_c` `255` · `max_bed_c` `100` · `heated_bed` `true`; and `identity.make` `"Creality"` · `identity.model` `"Ender 3 V2"` |
| Creality Ender 3 S1 (stock firmware) (`creality_ender_3_s1`) | `Ender 3 S1` | `build_volume_mm` `{x: 220, y: 220, z: 270}` · `nozzle_diameter_mm` `0.4` · `extruder` `direct` · `leveling` `abl` · `max_nozzle_c` `260` · `max_bed_c` `100` · `heated_bed` `true`; and `identity.make` `"Creality"` · `identity.model` `"Ender 3 S1"` |

The values are the maker's published limits, rounded down where they differ between sources; they are suggestions the person confirms, and a catalog value never sets a cap by itself.

**Matching a printer to the catalog.** The app suggests the catalog profile a printer matches, from what the printer says about itself: its `machine_type` (the profile's value from the printer), its firmware line, its model and its name. Each text and each `Matched by` phrase is split into words (lower case; letters and digits are separate words, so `Ender-3`, `Ender 3` and `ender3` are the same two words `ender 3`, and `Ender-3 V2` is `ender 3 v 2`); a profile matches when its phrase's words appear in a row in one of the texts, and **the longest phrase that matches wins** (most words, then most letters), so `Ender-3 V2` suggests the Ender 3 V2, never the Ender 3. No match suggests nothing (`None of these`). A profile the person picked before is kept; a match is only a suggestion the person confirms in the form.

Saved as the person's values, the caps are 260 °C (nozzle) and 110 °C (bed) until a person lowers them with `safety.max_nozzle_c` / `safety.max_bed_c`. If the change is refused, the printer stays added without a profile and the app shows the server's error.

## Settings
| Route | Who | Body | Answer |
|---|---|---|---|
| `GET /v1/settings/install` | `view` | | `200` settings document |
| `PATCH /v1/settings/install` | human-only | change | `200` change |
| `GET /v1/settings/install/versions` | `view` | | `200 {versions: [version]}`, newest first |
| `POST /v1/settings/install/revert` | human-only | `{to_version, base_version?}` | `200` change |
| `GET /v1/settings/{scope}/{id}` | `view` | | `200` settings document |
| `PATCH /v1/settings/{scope}/{id}` | human-only | change | `200` change |
| `GET /v1/settings/{scope}/{id}/versions` | `view` | | `200 {versions: [version]}` |
| `POST /v1/settings/{scope}/{id}/revert` | human-only | `{to_version, base_version?}` | `200` change |

`{scope}/{id}` is `bridge/{device_id}` or `printer/{printer_id}`; anything else is `400 bad_request`. An unknown or removed bridge or printer is `404 not_found`, and so is a printer outside an agent's allow-list. A **change** is `{set?: {key: value}, unset?: [key], base_version?}` with flat dotted keys (`configuration.md`, "Keys, layers and the resolver"). A **version** is `{version, layer, writes, actor_kind, actor_id, reverts_version, at}`.

Refusals change nothing; the `409`, `403` and `422` ones are written to the activity log (`settings.change_refused`):
| Status | `code` | When |
|---|---|---|
| `400` | `bad_request` | The change is empty |
| `409` | `version_conflict` | `base_version` is not the layer's version |
| `403` | `settings_change_refused` | The field is not the person's to write here (a `local` field such as `allow_auto_approve`, or a `detected`/`system` field) |
| `422` | `not_settable` | Unknown key, or a key this layer cannot set |
| `422` | `invalid_value` | The value breaks the field's type or range |
| `422` | `over_cap` | A cap above the printer's known max, or an auto-approve limit above the cap |
| `422` | `bed_clear_ack_required` | `auto_approve` without the person's standing acknowledgment, or one that does not match |
| `404` | `not_found` | A revert to a version that does not exist |

`422` refusals carry the setting's `key`. Each accepted change to a bridge or printer layer sends the affected bridge a fresh `config.sync`.

## Set-up changes, Undo, confirming and proposals (ADR-0037)
Additions to "Settings" for the two classes of key (`configuration.md`, "Classes: set-up and safety"). Built by M1-26.

**Additions to the objects.**
- A printer's settings document also carries **`marks`**: for each key its layer sets, `{by_kind, by_id, by_name, version, at, confirmed}`, where `by_kind` is `person`, `agent`, `detection` or `system`, and `confirmed` is `{by, at}` or `null` (only an agent's value is ever unconfirmed: a value a person, detection or the system wrote carries `confirmed` with its own writer and time, and a key no version wrote has `by_kind` `system` and `version` 0).
- A **version** also carries `reason` (an agent's change: the person's words, else `null`), `entry_id` (its logbook entry, `pev_…`, or `null`), `proposal_id` (the proposal a person saved with it, or `null`) and `undone_by` (the version that undid it, or `null`). `actor_kind` gains `agent` for a set-up change through `update_printer_setup`.
- A **change** body may carry `proposal_id` (`spr_…`): the person is saving that proposal. The change is checked like any other; on success the proposal becomes `saved` and the version names it. A proposal that is not `waiting` is `409 proposal_closed`.

**Agents and these routes.** Every route below that writes is human-only. Agents write set-up keys only through `update_printer_setup` and propose through `request_settings_change` (`mcp-tools.md`); both call the same settings service as these routes, as the agent, and the service refuses an agent any key that is not `assistant`- or `agent_bounded`-owned (`403 settings_change_refused`, logged).

| Route | Who | Body | Answer |
|---|---|---|---|
| `POST /v1/settings/printer/{printer_id}/versions/{version}/undo` | human-only | `{base_version?}` | `200` change |
| `POST /v1/settings/printer/{printer_id}/confirm` | human-only | `{keys: [key], version}` | `200 {marks}` |
| `GET /v1/settings/proposals` | `view` | query `printer_id?`, `state?` (`waiting`, default) | `200 {proposals: [proposal]}`, newest first |
| `GET /v1/settings/proposals/{proposal_id}` | `view` | | `200 {proposal}` |
| `POST /v1/settings/proposals/{proposal_id}/dismiss` | human-only | `{}` | `200 {proposal}` (`Not now`) |

**Undo** writes back, for each key the version wrote, the value it had before that version (unsetting a key the layer did not set before). It is refused `409 changed_since` (with the `keys`) when a later version wrote any of those keys, `409 already_undone` when it was undone, and `404 not_found` for an unknown version. It is a change by the person, checked like a `PATCH` (a revert's rules included), and is written to the activity log (`settings.undone`). The undone version and its logbook entry's changes show `undone`.

**Confirming a value.** The person confirms that agent-set values are right, without changing them: `keys` (1–32) must each be set in the printer's layer with an agent's mark, and `version` must be the layer's current version (`409 version_conflict` otherwise, so the person confirms what they saw). Each mark gets `confirmed: {by, at}`; nothing else changes and no version is stored. Written to the activity log (`settings.confirmed`). Approving a start confirms the agent-set values its approval card showed, in the same way (`jobs-api.md`, approval). Confirmation matters under `auto_approve` (`safety-policy.md`, "Setting classes").

**Proposal** (`{proposal}`), stored by `request_settings_change`:

| Field | Type | Meaning |
|---|---|---|
| `proposal_id` | `spr_…` | |
| `scope`, `id` | as in a settings document | The layer. |
| `base_version` | int | The layer's version when proposed. |
| `items` | `[{key, now, proposed, class}]` | Each key with its resolved value at `base_version` and the value proposed. |
| `reason` | string | The agent's reason for the person, 0–500 characters, shown as the agent's words. |
| `by` | `{kind: "agent", id, name}` | |
| `state` | `waiting` \| `saved` \| `dismissed` \| `superseded` \| `expired` | |
| `created_at`, `closed_at` | int, int? | |

- A layer holds at most 5 `waiting` proposals. A new proposal from the same agent for the same layer supersedes its earlier waiting one; past 5, the oldest is `expired`. A waiting proposal expires after 7 days.
- A proposal is never applied by itself. Only a person's change with its `proposal_id` saves it, with the values the person had on screen (the card lets the person change them first). Saving a proposal whose `base_version` is no longer the layer's version is the change's ordinary `409 version_conflict`; the card then shows the values now and the person decides again.
- A proposal never holds a secret, a `local` field or a grant field (`mcp-tools.md`, `request_settings_change`).

## Logbook
The printer logbook (`printer-logbook.md`): the person's routes. Built by M1-26. Agents use `get_printer_log` and `log_printer_event` (`mcp-tools.md`), which call the same logbook service.

| Route | Who | Body | Answer |
|---|---|---|---|
| `GET /v1/printers/{printer_id}/log` | `view` | query `kind?` (repeatable), `source?` (repeatable), `open_questions?` (bool), `before?` (an `entry_id`), `limit?` (1–200, default 50) | `200 {entries: [entry], counters, due, next_before}` |
| `POST /v1/printers/{printer_id}/log` | human-only | `{kind, text?, at?}` | `201 {entry}` |
| `PATCH /v1/printers/{printer_id}/log/{entry_id}` | human-only | `{kind?, text?, at?}` | `200 {entry}` |
| `DELETE /v1/printers/{printer_id}/log/{entry_id}` | human-only | | `200 {deleted: true}` |
| `POST /v1/printers/{printer_id}/log/{entry_id}/answer` | human-only | `{answer: "yes" \| "no"}` | `200 {entry}` |

- `entry` is as in `printer-logbook.md`, "Entry"; `counters` is `{prints_since_levelling, nozzle_hours, prints_since_nozzle_change, days_since_cleaned}` (each a number or `null`); `due` lists the reminders due (`relevel`, `nozzle`).
- A person's `POST` writes a `person` entry; `kind` is one of the kinds a person may pick (every kind but `setup_changed`), `text` 0–500 characters, `at` not in the future and not before the printer was added (`422 invalid_value`).
- `answer` on an entry with no question is `409 no_question`; on an answered one it replaces the answer.
- An unknown printer or entry, or an entry of another printer, is `404 not_found`; an agent outside its allow-list gets `404` on `GET`.
- Each write is written to the activity log (`printer.log_added`, `printer.log_edited`, `printer.log_deleted`, `printer.log_answered`), never with the text.
