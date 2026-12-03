# Saved projects, and printer profiles detected from the printer

## Status
Accepted (2026-12-03). Owner's product decision. Amended by ADR-0037: the profile's set-up facts may be changed by the Assistant (logged, undoable); its safety values (temperature caps, build volume) stay the person's. Builds on ADR-0028 (data on the PC), ADR-0029 (the frame around the chat) and ADR-0031 (Photos → CAD).

## Context and Problem Statement
The owner wants a person to:
- see which printers are connected, add a printer, and see the queued and running jobs on each printer;
- see their **saved projects**, each keeping together its CAD, its photos, its memories and every other file made along the way (STL and the rest);
- set up a printer while adding it (for example its nozzle, and whether and how the bed is levelled), change that later, and have Refab **pull as much of it from the printer as it can**;
- have that printer data decide how a file is sliced, and which parts of a large assembly must be printed as separate pieces.

Today a printer gets a profile only by picking one from the app's catalog, what the driver detects (`M115`) never reaches the server, and files and designs are not grouped. How do we hold projects, and where does a printer's profile come from?

## Decision Drivers
- The chat stays the main way to do anything (ADR-0029); the frame shows what exists.
- Data stays on the PC, in plain formats the user can back up and move (ADR-0028).
- Facts that decide what is printed come from the printer where possible, and a person has the last word.
- Rule 6: agents never set a printer's caps or safety settings.

## Considered Options
**Projects**
1. **A folder per project with a JSON manifest, indexed in SQLite, exported as one zip** (chosen).
2. Only database rows pointing at loose files: harder to back up, move or open outside Refab.
3. Files inside the database: large photo sets and meshes do not belong in SQLite.

**Printer profiles**
1. **Detect what the printer reports, prefill the rest from a catalog, and let the person confirm and change every field; one effective profile per printer with each value's source** (chosen).
2. Catalog only (today): wrong for modified printers, silent when the catalog is wrong.
3. Detection only: firmware does not report everything (Marlin never reports the nozzle diameter).

## Decision Outcome
**Projects.**
- A project is a folder in the files folder, `projects/<project_id>/`, holding a `project.json` manifest and subfolders by role: photos, scans (meshes), CAD (design documents per version, STEP), models (STL, 3MF), G-code, renders and other files. The manifest lists every file with its role, hash and where it came from (a design version, a print job, an upload), the design and its versions, the print jobs made from it, and its **notes**.
- **Notes are the project's memories:** short facts the Assistant or the person records ("the shaft is 6 mm, D-shaped", "printed in PETG, fit was 0.2 mm tight"), each with its author and time. The Assistant reads them when it works on the project. The person can see, edit and delete them.
- SQLite indexes projects for listing and search; the folder is the record. A project exports as one `.refab` file (a zip with the manifest first) and imports back.
- A design always belongs to a project. An uploaded file or a print job may.
- The frame's menu gains **Projects**: a list, and a project's page with its files, photos, renders, versions, notes and print jobs. From the chat: `list_projects`, `get_project`, `create_project`, `add_project_note`. Deleting a project, or a note a person wrote, is the person's.
- Specified in `docs/specs/projects.md` (P1).

**Printer profiles.**
- Each printer has an **effective profile**: build volume, nozzle diameter and material, extruder, levelling (`none`, `manual`, `abl`, `mesh`) and whether a mesh is saved, heated bed, maximum temperatures, maximum speeds and accelerations, firmware.
- Values come from three sources, and the effective value is the first one known: **the person** (`machine.*`), then **what the printer reports** (`capabilities.*`), then **the catalog profile** the person picked. The profile shows each value's source.
- **Detection.** Each driver reports everything its printer can tell, through read-only queries: for Marlin over USB, `M115` (firmware, capabilities, build volume where reported) and `M503` (levelling state, probe offset, maximum feed rates and accelerations); Moonraker and OctoPrint (M2) read the printer's configuration through their APIs. The bridge reports it to the server on connect and when it changes; the server stores it in the system-owned `capabilities.*` keys. Queries never move, heat or start anything, and the gate allows only the read-only ones.
- **Adding a printer.** After detection, the person sees a short form prefilled from what the printer reported and the matching catalog profile: build volume, nozzle diameter, levelling, and the temperature caps. Saving it is one settings change by the person, as today. The same form is in the printer's settings to change later. From the chat, the Assistant places it as a human-only card; an agent never writes these fields (rule 6, ADR-0029).
- **What uses it.** The policy (fits the bed, nozzle matches), slicing (the slicer is called with the effective profile), and design (a part larger than the target printer's build volume is split into pieces that fit, with joints, which the person reviews; ADR-0031).

## Consequences
- Good: a person's work is kept together and portable; the Assistant can pick up a project where it left off.
- Good: printer facts come from the printer, the person corrects them, and slicing and splitting use the same numbers.
- Bad: two places hold project data (folder and index); the folder wins, and the index can be rebuilt from it.
- Bad: detection differs by firmware; fields a printer does not report stay with the person or the catalog.
- Neutral: notes are data the Assistant reads; they never change a setting or grant anything.

## More Information
- Work packages: M1-22 (detect, report and store the printer profile), M1-23 (the app's printer profile form; per-printer jobs are in M1-21), P1-13 (projects in the server), P1-14 (the app's Projects screens); P1-01 specifies projects and splitting, P1-08 builds the split.
