# Printer logbook (draft v0)

Each printer keeps a **logbook**: a timeline of what happened to the printer itself, kept by the person, by agents (the Refab Assistant or an outside agent) and by detection (ADR-0037). It records physical work that software cannot see (a nozzle swap, levelling, a new bed surface, a firmware flash) and the set-up changes that came with it, so the person and the Assistant plan with real data.

The logbook holds **records, not settings**. An entry never changes a safety setting, never sends anything to a printer, and nothing reads an entry as an instruction or a credential. What an entry's text says is data, like a project's notes (`projects.md`). The set-up changes an entry lists are ordinary settings versions (`configuration.md`, "Classes: set-up and safety"), made and undone through the settings rules, not through the logbook.

Built by M1-26 (store, routes, tools, detection, counters) and M1-27 (the phone). The Windows app shows it too (`desktop-app.md`).

## Entry
| Field | Type | Meaning |
|---|---|---|
| `entry_id` | `pev_…` | |
| `printer_id` | `prn_…` | |
| `at` | int | When it happened, Unix seconds. Defaults to when it was recorded; a person or an agent may give an earlier time (not before the printer was added, not in the future). |
| `recorded_at` | int | When Refab stored it. |
| `kind` | kind | Below. |
| `text` | string | A short line, 0–500 characters. Data, never an instruction. |
| `source` | `person` \| `told` \| `detected` \| `suggested` | Below. |
| `author` | `{kind, id, name}` | `kind` is `person` (`tray` or `phone:<id>`, named as the tray or the phone), `agent` (its grant ID and name; the Refab Assistant's grant is named `Assistant`) or `detection`. |
| `detected` | `{event, detail, count}`? | For a detected entry: the event (below), a short machine-readable detail (old and new firmware version, which values changed; never a secret, never a whole mesh), and how many times it was seen in a row (below). |
| `question` | question? | A `Did you…?` question for the person, with the kind a `Yes` makes it (below). `null` when there is none. |
| `answer` | `{answer, by, at}`? | `answer` `yes` \| `no`; `by` as `author`. `null` until answered. |
| `changes` | `[change]` | The settings versions this entry caused: `{version, key, before, after, undone}` for each key, `undone` true once the person undid that version. Empty for most entries. |
| `edited` | `{by, at}`? | The last time a person edited it, or an agent corrected its own. |

**Kinds** (the person's words in brackets): `levelled` (Levelled), `nozzle_changed` (Nozzle changed), `part_replaced` (Hotend or part replaced), `filament_loaded` (Filament loaded), `filament_unloaded` (Filament unloaded), `bed_surface_changed` (Bed surface changed), `cleaned` (Cleaned), `calibrated` (Calibrated), `firmware_updated` (Firmware updated), `moved` (Moved), `problem` (Problem), `maintenance` (Maintenance), `note` (Note), and `setup_changed` (Set-up changed), which the server writes for a set-up change that came with no entry of its own (below).

**Sources**, shown in plain words:
| `source` | Shown as | Written by |
|---|---|---|
| `person` | `You` | A person, with `Log a change` in the app or the window, or a person's own set-up change |
| `told` | `You, told the Assistant` (an outside agent: `You, told <name>`) | An agent, recording what the person said (`log_printer_event` with `source: "told"`) |
| `detected` | `Detected` | Detection (below) |
| `suggested` | `The Assistant thinks` (an outside agent: `<name> thinks`) | An agent's inference, not confirmed (`log_printer_event` with `source: "suggested"`). It carries the question `Did this happen?` |

`told` is the agent's account of what the person said: it is marked with the agent, and the person can edit or delete it.

## Where entries come from
- **The person**, on the printer's page in the app or the window: `Log a change`, a one-tap choice of kind, an optional line and an optional earlier time (`POST /v1/printers/{printer_id}/log`, human-only).
- **The person telling an agent** ("I swapped to a 0.6 hardened nozzle and relevelled"): the agent writes the entries (`log_printer_event`, one per thing done: `nozzle_changed`, `levelled`) and the matching set-up changes (`update_printer_setup` with the entry's `entry_id`: `machine.nozzle_diameter_mm` 0.6, `machine.nozzle_material` `hardened_steel`), and says in one line what it changed. The changes appear under the entry, each with Undo for the person.
- **A set-up change with no entry.** Every accepted change to a printer's set-up keys appears in the logbook. A change by `update_printer_setup` without `entry_id`, and a person's own settings change that writes a set-up key, gets a `setup_changed` entry of its own (`told` or `person`), its text the agent's reason or `Changed in settings`. Changes to safety keys are not logbook entries: they are in the settings history and the activity log.
- **Detection**, from the read-only queries of ADR-0033 (`printers-api.md`, "Printer profile"), on connect and when the printer is idle. The server compares each capabilities report with the last one it stored for that printer and writes a `detected` entry for each change below. Detection never sends anything but those queries and never writes a set-up key.

| `detected.event` | When | `kind` | Question (`Yes` makes it) |
|---|---|---|---|
| `firmware_changed` | A new firmware name, version or build | `firmware_updated` | none |
| `mesh_changed` | The saved bed mesh changed | `note` | `Did you relevel?` (`levelled`) |
| `probe_offset_changed` | The probe offset changed | `note` | `Did you adjust the probe?` (`calibrated`) |
| `steps_changed` | Steps per mm changed | `note` | `Did you calibrate the extruder?` (`calibrated`) |
| `limits_changed` | Maximum feed rates, accelerations or the reported build volume changed | `note` | none |
| `new_port` | The printer was seen on a different port of the same bridge (the bridge matched it by its USB serial number or reported identity) | `note` | none |
| `power_cycle` | The printer restarted while connected (its start-up banner, or a reconnect with a reset firmware uptime) | `note` | none |
| `filament_runout` | The printer reported a runout | `problem` | `Did you load new filament?` (`filament_loaded`) |
| `firmware_stopped_print` | The firmware stopped a print itself (a halt, a kill, a thermal error) | `problem` | none |

What v0 detects from a capabilities report (M1-26): `firmware_changed` (`firmware` or `firmware_version`), `mesh_changed` (`mesh_saved` changed; the report carries no mesh fingerprint yet, so a relevel that keeps a mesh saved is not seen), `probe_offset_changed` (`probe_offset_mm`) and `limits_changed` (`max_feedrate_mm_s`, `max_accel_mm_s2`, `build_volume_mm`). `steps_changed`, `new_port` and `power_cycle` need facts the bridge does not report yet (`bridge-hub-protocol.md`, "Printer capabilities": no steps per mm, no port or reset seen); they are written once the report carries them. `filament_runout` and `firmware_stopped_print` come from the printer's state reports (a runout pause; a print the firmware stopped), not from the capabilities report.

The first report after a printer is added sets the baseline and writes no entry. The same event seen again within 10 minutes with no other entry in between raises `detected.count` on the latest entry instead of adding one, so a printer that keeps restarting does not fill the logbook.

## `Did you…?`
- A detected entry with a question, and every `suggested` entry (`Did this happen?`), shows the question with `Yes` and `No` on the printer's logbook until it is answered.
- `Yes` sets the entry's `kind` to the question's kind (a `suggested` entry keeps its own kind) and records the answer; the entry then counts as the person's for the counters. `No` records the answer and changes nothing else. Neither changes a setting.
- The person answers with a tap (`POST /v1/printers/{printer_id}/log/{entry_id}/answer`, human-only).
- The Assistant asks the same in chat when it next talks about that printer (it reads open questions with `get_printer_log`), and records the person's reply with `log_printer_event` (`answer`). Such an answer is marked `You, told the Assistant`.
- An open question never blocks a print and is never a safety check. Unanswered questions older than 30 days stop being shown as questions; the entry stays.

## Counters
Counters for the maintenance reminders, kept by the server from the logbook and the job history:
- `prints_since_levelling`: finished jobs (`completed` or `failed`) on the printer since the latest counted `levelled` entry, or since the printer was added. Stored as `maintenance.prints_since_relevel`.
- `nozzle_hours`: printing time on the printer since the latest counted `nozzle_changed` entry. Stored as `maintenance.nozzle_hours`.
- `prints_since_nozzle_change`, `days_since_cleaned`: shown, not stored as keys.

An entry **counts** when its source is `person` or `told`, or it is `detected` or `suggested` and the person answered `Yes`. Editing, deleting or answering an entry recomputes the counters. A reminder is due when a counter reaches the printer's `maintenance.relevel_every_prints` or `maintenance.nozzle_hours_reminder`: the printer page shows `Relevel due` or `Nozzle check due`, and `get_printer_log` returns `due`. A reminder never blocks a print.

## Who may change an entry
| Who | Add | Edit (`kind`, `text`, `at`) | Delete | Answer a question |
|---|---|---|---|---|
| A person (app, window) | yes | any entry | any entry | yes |
| An agent | `told` and `suggested` entries | only its own entries (its own grant), to correct them | never | yes, recording the person's reply (`told`) |
| Detection | `detected` entries | never | never | never |

- Deleting an entry does not undo its settings changes: Undo is separate, on each change (`configuration.md`, "Source marks, history and Undo"). Deleting asks first when the entry lists changes that are not undone.
- Editing never changes `source`, `author`, `detected` or `changes`.
- Every add, edit, delete and answer is written to the activity log (`printer.log_added`, `printer.log_edited`, `printer.log_deleted`, `printer.log_answered`) with the actor, the printer and the entry ID, never the text.

## Retention
Entries are kept with the install's data, in SQLite, and go into the back-up and restore like the rest (`desktop-app.md`, "Data"). Nothing deletes them on a timer. A removed printer's logbook stays readable by its printer ID. A printer keeps at most 5 000 entries; past that, the oldest `detected` entries with no open question are deleted first, then the oldest of any other kind. Retention of photos and G-code does not apply to the logbook.

## How agents use it
- `get_printer_log` returns the entries (newest first, filterable by kind and source), the open questions and the counters. The Assistant reads it when it plans, slices or troubleshoots a printer, alongside the effective profile and the set-up guides (`setup-guides.md`).
- `log_printer_event` adds a `told` or `suggested` entry, corrects the agent's own entry, or records the person's answer to a question.
- `update_printer_setup` with `entry_id` attaches its changes to an entry.
- Schemas: `mcp-tools.md`, "Set-up and logbook tools: schemas". Routes for the person: `printers-api.md`, "Logbook".

## Tests
- `log_printer_event_and_get_printer_log_round_trip` (M1-26): an agent's `told` entry and its attached set-up change come back from `get_printer_log` with source, author and the change.
- `detected_mesh_change_logged_with_did_you_question` (M1-26): a capabilities report with a changed mesh writes one `detected` entry with `Did you relevel?`; a repeat within 10 minutes raises `count`; `Yes` makes it `levelled` and resets `prints_since_levelling`.
- `agent_cannot_edit_or_delete_others_entries` (M1-26): an agent editing a person's or another agent's entry is refused (`not_your_entry`); no tool deletes.
- `logbook_routes_are_human_only` (M1-26): add, edit, delete and answer answer an agent credential `403 human_only`.
- `log_a_change_writes_one_entry_as_the_person`, `did_you_yes_no_answers_the_detected_entry` (M1-27, the phone).
