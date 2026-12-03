# Klipper's extended commands and macros are checked by the bridge gate

## Status
Accepted (2026-12-03). The owner gave the orchestrator authority for decisions like this one; the orchestrator decided it for work package G-07. Extends the G-code scan of gate rule 10 (M1-01, ADR-0005) and the raw-line check; ADR-0045 (network printers) stands unchanged. Implemented by G-07.

## Context and Problem Statement
The bridge gate's G-code scan (gate rule 10, and the same check on a raw `printer.gcode` line) reads only `G` and `M` codes. Klipper, behind the `moonraker` driver (M2), also takes **extended commands**: a line whose first word is a name, followed by `KEY=VALUE` parameters (`SET_HEATER_TEMPERATURE HEATER=extruder TARGET=999`), and every macro the printer's configuration defines (`START_PRINT EXTRUDER=260 BED=110`) is called the same way. None of them are read today, so a job file or a raw line can heat a nozzle past the person's cap, heat a chamber (refused in v1 as `M141`), or run a macro that does either, and the gate lets it through (rules 1 and 3 of CLAUDE.md). The Moonraker driver's own check compares targets with Klipper's `max_temp`, a firmware shutdown limit, not the person's cap.

## Decision Drivers
- Rule 3: the bridge enforces the caps and the allowed command set even if the server is wrong, for every driver.
- The gate must read a line the way the firmware will; anything it cannot read for sure is refused.
- Slicers emit a handful of extended commands in ordinary Klipper files (object labels for cancelling one object, print-stats layer info, pressure advance); refusing those would make Klipper printers unusable.
- A macro can do anything its author wrote, and the bridge cannot see its body (it lives in the printer's configuration).
- Only a person changes a safety setting (rule 6).

## Considered Options
1. Keep reading only `G` and `M` codes; rely on Klipper's `max_temp` (status quo).
2. Refuse every extended command.
3. Parse extended commands; check the heater commands against the caps; allow a short list of harmless ones; refuse every other one unless the person allowed it by name for that printer, and still check its temperature-like parameters (chosen).
4. Read the printer's macro definitions from Moonraker and check their bodies.

## Decision Outcome
Option 3.

1. **Parsing, for every driver.** In a job file and on a raw line, a line whose first word (after an optional `N` line number) is a name of two or more letters, digits and `_`, not a single letter with a number, is an extended command: `NAME KEY=VALUE …`, the name and the keys case-insensitive, the parameters read the way Klipper reads them (up to the first `#`, `*` or `;`; quoted values; each parameter must have `=`). A line Klipper would read as a different command than the gate (a name that runs into digits and letters, `N10MACRO`, a stray character), or whose parameters do not split cleanly, is refused. A Marlin printer never sees one; a word its firmware does not know is refused by these rules anyway.
2. **Heaters.** `SET_HEATER_TEMPERATURE` (`HEATER`, `TARGET`) and `TEMPERATURE_WAIT` (`SENSOR`, `MINIMUM`, `MAXIMUM`): a heater `extruder`, `extruder1`, … is checked against the nozzle cap, `heater_bed` against the bed cap; any other heater or sensor (a chamber, a `heater_generic`, a `temperature_sensor`) is refused like `M141` (chamber heat is refused in v1). A missing or unreadable target is refused (for `TEMPERATURE_WAIT`, at least one of `MINIMUM` and `MAXIMUM`, each readable and within the cap).
3. **Allowed without asking**, with no heat or motion risk beyond ordinary G-code: `EXCLUDE_OBJECT_DEFINE`, `EXCLUDE_OBJECT_START`, `EXCLUDE_OBJECT_END`, `EXCLUDE_OBJECT`, `SET_PRINT_STATS_INFO`, `SET_PRESSURE_ADVANCE`, `SET_VELOCITY_LIMIT` (within the printer's maximum speed and acceleration where they are known), `BED_MESH_PROFILE` with `LOAD=` only, `SET_GCODE_OFFSET` with `Z=` only and within ±2 mm, `SET_FAN_SPEED`, `RESPOND`, `SET_IDLE_TIMEOUT`. `M486` object labels are ordinary G-code and are read by the `M` rules. The exact list is in `safety-policy.md`.
4. **Every other extended command or macro** is refused unless the person allowed it by name for this printer: a new safety key `safety.allowed_macros` (a list of names, default empty), class `safety`, owner `user`, set only through human-only UI, never by an agent and never through a proposal. A command allowed by name still has every parameter whose name contains `TEMP`, `EXTRUDER`, `HOTEND` or `NOZZLE` checked against the nozzle cap, every one containing `BED` against the bed cap, and every one containing `CHAMBER` refused above 0; such a parameter whose value looks like a number but is not a plain decimal is refused. The rules of points 2 and 3 apply first: naming `SET_HEATER_TEMPERATURE` or `SET_GCODE_OFFSET` in the list does not loosen them. `SDCARD_PRINT_FILE` (it starts a file the scan has not seen, like `M23`/`M24`/`M32`) is refused whatever the list says, and `PID_CALIBRATE`, if allowed by name, has its `HEATER` and `TARGET` checked like `SET_HEATER_TEMPERATURE` (as `M303`'s target is).
5. **The Moonraker driver's own check** compares targets with the lower of Klipper's `max_temp` and the person's caps from the last `config.sync`, which the bridge core hands it, in typed controls, job files and raw lines; an unknown cap refuses any target above 0, as at the gate.
6. **Refusals.** In a job file a violation fails the scan (`gcode_scan`). On a raw line a temperature over a cap, or unreadable, is `over_cap`; anything else is `not_allowed`, as for the `M` codes.

### Consequences
- **Good:** a job file or raw line can no longer heat a Klipper printer past the person's caps, or heat its chamber, through Klipper's own commands or a macro the person did not allow.
- **Good:** ordinary Klipper slicer output (object labels, layer info, pressure advance) prints unchanged.
- **Bad:** a file that calls the printer's own `START_PRINT`/`END_PRINT` macros (a common Klipper set-up) is refused until the person adds those names in the printer's safety settings (G-09 builds the UI). Its temperatures are still checked; what the macro does with parameters that are not temperature-like is the person's choice when they allow it.
- **Bad:** a macro that defines a traditional name (`M600`, an override of `M104`) is read by the `M` rules, which do not know what the macro does. That gap stays; a later decision may read macro definitions (option 4).
- **Neutral:** the allow-list is short on purpose; a command it misses is refused, and the person can allow it by name.

## Pros and Cons of the Options
- **1. Status quo:** no work; leaves the gap open, so a wrong server or a bad file reaches Klipper's firmware limit, not the person's cap.
- **2. Refuse all:** simplest and safe; Klipper slicer output stops printing, so people would turn the check off by other means.
- **3. Parse, allow a few, allow more by name (chosen):** closes the gap for heaters and chambers, keeps ordinary files printing, and keeps every exception in a person's hands.
- **4. Read macro bodies:** could check what a macro does, but its body is Jinja evaluated by Klipper at run time; the bridge cannot evaluate it faithfully, and it would trust what the printer reports about itself.
