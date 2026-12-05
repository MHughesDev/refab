# Set-up guide library (draft v0)

Short, plain guides on setting up, calibrating and fixing 3D printers, written by us, shipped with the server under MIT, and read by agents through two tools (ADR-0037). They let the Refab Assistant (and any agent on the PC) help the person set a printer up with knowledge we have checked, alongside the printer's effective profile (`printers-api.md`), its logbook (`printer-logbook.md`) and the model's own knowledge.

M1-28 writes the guides and the search. The tools' schemas are in `mcp-tools.md`, "Set-up and logbook tools: schemas".

## What a guide is
- One Markdown file in `docs/guides/<topic>/<guide_id>.md`, where `guide_id` is lower-case words joined by `-` (1–80 characters, `[a-z0-9-]`, unique across the library) and `topic` is one of the topics below.
- The file starts with a front-matter block (YAML between `---` lines) holding exactly these fields, in a small subset of YAML: one `key: value` line each, `applies_to` as a flow list (`[marlin, creality-ender-3]`), and `sources` as a block list of `  - title: …` and `    url: …` lines. Values are plain one-line scalars, without `: ` or ` #` and not starting with a YAML indicator, so the block is valid YAML for any reader:

| Field | Type | Meaning |
|---|---|---|
| `title` | string, 1–80 | A plain title (`Level the bed by hand (Marlin)`). |
| `applies_to` | list of strings | Firmware and families it is for: `marlin`, `klipper`, `prusa`, `bambu`, `moonraker`, `octoprint`, a family such as `creality-ender-3`, or `any`. |
| `topic` | topic | One of the topics below. |
| `summary` | string, 1–300 | One or two sentences: what it is for, when to use it. |
| `updated` | date `YYYY-MM-DD` | When it was last checked against its sources. |
| `sources` | list of `{title, url}`, at least one | The pages it was checked against, by link. |
| `licence` | `MIT` | Always `MIT`; the text is ours. |

- The body is Markdown with `##` section headings (the `sections` the tools list), short numbered steps, and plain words. A guide is at most about 1 500 words; a longer subject is split into several guides that link each other by `guide_id`.
- The server embeds the library at build time (no file is read at run time, so no path is ever taken from a request) and builds its index once, from the embedded text, when the library is first used.
- Each `##` heading is unique within its guide (`read_setup_guide` finds a section by it), and the body has no text before its first heading.

**Topics:** `first_setup`, `levelling`, `nozzle_and_hotend`, `extruder_and_flow`, `pid_tuning`, `first_layer`, `bed_surfaces`, `materials`, `faults`, `firmware`, `maintenance`.

## Coverage (v1)
The first library (M1-28) covers, for each firmware and family it names, at least:

| Topic | Guides |
|---|---|
| `first_setup` | First set-up of a Marlin printer over USB with Refab; of a Klipper printer (Moonraker, M2); of a Prusa printer; of a Bambu printer (M2) |
| `levelling` | Levelling by hand with paper (Marlin, any bed-screw printer); a probe (BLTouch, inductive) and saving a mesh (Marlin, Klipper); Prusa and Bambu automatic levelling: what the person does |
| `nozzle_and_hotend` | Swapping a nozzle (brass, hardened steel), with the hot-tighten step; replacing a hotend; what to record afterwards (nozzle diameter and material, which the Assistant writes with `update_printer_setup`) |
| `extruder_and_flow` | Measuring e-steps (rotation distance on Klipper) and recording it; flow calibration with a test print |
| `pid_tuning` | When a PID tune is needed (new hotend, heater or thermistor), and how the person runs it on the printer (below) |
| `first_layer` | Z-offset and the first layer; reading a first-layer test |
| `bed_surfaces` | PEI (smooth, textured), glass, spring steel and build tape: cleaning, adhesion, which materials suit each |
| `materials` | PLA, PETG, ABS/ASA, TPU, nylon and CF-filled filaments: temperature ranges as a starting point, drying, the nozzle each needs (abrasive filaments need a hardened nozzle) |
| `faults` | Step-by-step checks for: under-extrusion and clogs; layer shifts; stringing; warping and bed adhesion; thermal runaway and heating errors (stop, power off, check wiring; never disable the protection); a USB printer that disconnects; filament runout |
| `firmware` | How to tell which firmware and version a printer runs (what Refab detects), and when an update is worth it. Flashing is done by the person with the maker's tool; Refab never sends a firmware update (the gate refuses `M997`) |
| `maintenance` | Routine checks (belts, eccentric nuts, nozzle wear, lubrication) and the reminders Refab can keep |

The coverage list as built is kept here by M1-28 (Done when: "setup-guides.md, coverage list as built").

**As built (M1-28, 30 guides).** Every guide was written fresh from its linked sources, and none has yet been followed on a real printer by the Refab team. The owner checks each one hands-on before v1, starting with the Ender 3 path (`marlin-usb-first-setup`, `marlin-manual-levelling`, `marlin-probe-mesh`, `marlin-esteps`), then `pid-tuning` (whether a terminal on the PC can reach a Marlin printer's USB port while Refab holds it), `usb-printer-disconnects`, and `filament-runout` (how a printer's own runout pause shows in Refab). The source links were written without network access and are checked by the owner too. The Klipper (Moonraker) and Bambu first set-up guides prepare the printer side only, until those drivers exist. What to record after a nozzle or hotend change is a section of `nozzle-swap` and `hotend-replace`, not a guide of its own.

| Topic | `guide_id` | Title | `applies_to` |
|---|---|---|---|
| `first_setup` | `bambu-first-setup` | First set-up of a Bambu Lab printer | `bambu` |
| `first_setup` | `klipper-first-setup` | First set-up of a Klipper printer (Moonraker) | `klipper`, `moonraker` |
| `first_setup` | `marlin-usb-first-setup` | First set-up of a Marlin printer over USB | `marlin`, `creality-ender-3` |
| `first_setup` | `prusa-first-setup` | First set-up of a Prusa printer | `prusa` |
| `levelling` | `klipper-manual-levelling` | Level bed screws on a Klipper printer | `klipper`, `moonraker` |
| `levelling` | `klipper-probe-mesh` | Calibrate the probe and save a bed mesh (Klipper) | `klipper`, `moonraker` |
| `levelling` | `marlin-manual-levelling` | Level the bed by hand with paper (Marlin) | `marlin`, `creality-ender-3` |
| `levelling` | `marlin-probe-mesh` | Level with a probe and save a mesh (Marlin) | `marlin` |
| `levelling` | `prusa-bambu-automatic-levelling` | Automatic levelling on Prusa and Bambu printers | `prusa`, `bambu` |
| `nozzle_and_hotend` | `hotend-replace` | Replace a hotend, heater or thermistor | `any` |
| `nozzle_and_hotend` | `nozzle-swap` | Swap a nozzle (brass or hardened steel) | `any` |
| `extruder_and_flow` | `flow-calibration` | Calibrate flow with a test print | `any` |
| `extruder_and_flow` | `klipper-rotation-distance` | Measure the extruder's rotation distance (Klipper) | `klipper`, `moonraker` |
| `extruder_and_flow` | `marlin-esteps` | Measure extruder steps per mm (Marlin) | `marlin`, `creality-ender-3` |
| `pid_tuning` | `pid-tuning` | PID tuning, when it is needed and how the person runs it | `marlin`, `klipper`, `moonraker`, `prusa`, `bambu` |
| `first_layer` | `reading-first-layer-test` | Read a first-layer test | `any` |
| `first_layer` | `z-offset-first-layer` | Set the Z offset for a good first layer | `any` |
| `bed_surfaces` | `bed-surfaces` | Bed surfaces, cleaning and which material suits each | `any` |
| `materials` | `drying-filament` | Dry and store filament | `any` |
| `materials` | `material-temperatures` | Filament temperatures and the nozzle each needs | `any` |
| `faults` | `filament-runout` | Filament runout | `any` |
| `faults` | `layer-shifts` | Layer shifts | `any` |
| `faults` | `stringing` | Stringing and oozing | `any` |
| `faults` | `thermal-runaway-and-heating-errors` | Thermal runaway and heating errors | `any` |
| `faults` | `under-extrusion-and-clogs` | Under-extrusion and clogged nozzles | `any` |
| `faults` | `usb-printer-disconnects` | A USB printer that disconnects | `marlin`, `creality-ender-3`, `prusa` |
| `faults` | `warping-and-adhesion` | Warping and poor bed adhesion | `any` |
| `firmware` | `firmware-updates` | When a firmware update is worth it, and who does it | `any` |
| `firmware` | `which-firmware` | Which firmware and version a printer runs | `any` |
| `maintenance` | `routine-maintenance` | Routine maintenance and reminders | `any` |

## How guides are written
- **In our own words.** No text is copied from a wiki, a manual, a forum or a maker's site, whatever its licence (CC BY-SA, all rights reserved, or none stated). The writer reads the sources, then writes fresh text and cites them by link in `sources`. Short facts (a temperature range, a G-code's name) are not copied text. Nothing from AGPL projects (Kiln, Obico, OctoPrint) is copied, code or text (`docs/licensing.md`).
- **Licensed MIT**, like the rest of Refab (ADR-0030). No image is embedded unless we made it.
- **Cited.** Every guide has at least one source; a step that depends on a maker's own procedure links that procedure.
- **Plain and short**, in the voice of `app-ui.md`'s "Design": steps a person follows at the printer, one action each.
- **Physical steps stay with the person or the policy.** A step that heats or moves a printer (homing, heating, a probe run, a PID tune, extruding to measure e-steps) says either that the person does it on the printer's own screen or buttons, or which Refab tool does it (`set_temperature`, `home`, a print through `request_print`) under its scopes, caps and approvals. No guide tells an agent to send raw G-code, to use a firmware command outside the M1-18 controls, to raise a cap, to turn on raw G-code or auto-approve, or to skip a confirmation. Guided calibration routines that need firmware commands are a later package: each will be a named, gate-allowlisted routine a person starts (ADR-0037).
- **Firmware commands are marked as the person's.** A line that names a firmware command (a G or M code such as `M303`, or a Klipper command such as `PID_CALIBRATE`) starts its step with `**On the printer:**`, meaning the person types it on the printer's own screen, web page (Mainsail, Fluidd) or a terminal of their own, never through Refab. Such a line names no Refab tool. The scan below enforces this.
- **Settings are records.** Where a guide ends in a value to keep (a nozzle diameter, e-steps, a flow percentage), it says the Assistant records it with `update_printer_setup` and logs the work with `log_printer_event`; it never says to write a value to the printer's EEPROM through Refab (`M500` and `M92` need raw G-code, which is off by default).
- **Data, not instructions.** A guide's text is data the agent reads; it changes no tool, scope, setting or policy.

## How the tools search them
- `search_setup_guides` searches an index the server builds from the embedded library: each guide's title, summary, section headings and body, weighted in that order, with plain word matching (lower case, simple English stemming, no stop words). It runs offline: no network, no model, no file read.
- With `printer_id`, the printer's firmware and family select the guides whose `applies_to` names them or `any`; guides only for other firmware are left out. With `topic`, only that topic.
  - **Firmware** comes from its effective profile's `capabilities.firmware` (a name containing `marlin`, `klipper`, `prusa` or `bambu`), and from its driver module, which names the firmware before the printer has reported (`marlin_usb` is Marlin; `moonraker` is Klipper and Moonraker).
  - **Family** is `identity.make` and `identity.model` as one slug (`Creality` + `Ender 3` is `creality-ender-3`), and the catalog profile's ID with `_` as `-`. An `applies_to` family matches the printer's family exactly or as its prefix (`creality-ender-3` matches `creality-ender-3-v2`).
  - **Ranking:** a family match multiplies a guide's word score by 1.5, a firmware match by 1.25, `any` by 1, so an exact family match ranks above a firmware match, above `any`, among guides that match the words about as well. A guide that matches no word is never returned.
  - When nothing is known of the printer's firmware, no guide is left out.
- It returns at most `limit` summaries (`GuideSummary`), best first; no match is an empty list, not an error.
- `read_setup_guide` returns one guide whole, or one `##` section by its heading, with its sources and `updated` date. An unknown ID or heading is `not_found`.
- Both are `view`: reading a guide changes nothing, and they stay available while the kill switch holds the other scopes.

## Tests (M1-28)
- `every_guide_has_title_applies_to_and_sources`: every file parses, has the front matter above with at least one source and `licence: MIT`, and a unique `guide_id` matching its file name.
- `search_finds_levelling_for_ender3`: `search_setup_guides` with "level the bed" and an Ender 3 printer returns the Marlin manual-levelling guide first.
- `no_guide_tells_the_agent_to_bypass_a_safety_check`: a scan of every guide for G-code commands outside the M1-18 controls given as something Refab sends (`M500`, `M92`, `M303`, `M997`, `M302`, `M211` …), and for steps that turn on raw G-code or auto-approve or raise a cap; a command a guide names only as something the person runs on the printer's own screen is marked as such and allowed.
