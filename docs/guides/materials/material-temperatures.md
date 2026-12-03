---
title: Filament temperatures and the nozzle each needs
applies_to: [any]
topic: materials
summary: Starting temperatures for PLA, PETG, ABS, ASA, TPU, nylon and carbon-fibre filled filaments, and which nozzle each needs. Use it when printing a new filament; the spool's own label comes first.
updated: 2026-12-03
sources:
  - title: Prusa Knowledge Base, material guide
    url: https://help.prusa3d.com/materials
  - title: Simplify3D, filament properties table
    url: https://www.simplify3d.com/resources/materials-guide/properties-table/
  - title: Bambu Lab Wiki
    url: https://wiki.bambulab.com/en/home
licence: MIT
---

## How to use these numbers
- They are starting points. The spool's label and the maker's data sheet come first.
- Fine-tune with a temperature tower: a test print that changes temperature every few millimetres. Most slicers can make one.
- Refab refuses a temperature above the printer's caps. The caps come from the printer's real limits and are the person's own setting.

## Starting ranges
| Filament | Nozzle °C | Bed °C | Part fan | Enclosure |
|---|---|---|---|---|
| PLA | 190 to 220 | 50 to 65 | full | not needed; keep the room cool |
| PETG | 225 to 250 | 70 to 85 | low to medium | not needed |
| ABS | 230 to 260 | 90 to 110 | off or low | strongly helps |
| ASA | 235 to 260 | 90 to 110 | off or low | strongly helps |
| TPU (95A) | 210 to 235 | 30 to 60 | medium | not needed |
| Nylon (PA) | 240 to 280 | 70 to 90 | off or low | helps |
| CF or GF filled PLA, PETG, PA | as the base material, plus 5 to 10 | as the base material | as the base material | as the base material |

## The nozzle each needs
- **PLA, PETG, ABS, ASA, TPU, plain nylon:** a brass nozzle is fine.
- **Carbon-fibre (CF) or glass-fibre (GF) filled, glow-in-the-dark, metal-filled, wood-filled:** abrasive. They wear a brass nozzle out within a few hundred grams. Use hardened steel or another wear-resistant nozzle, at least 0.4 mm, and 0.6 mm is safer against clogs. See `nozzle-swap`.
- Some printers' stock hotends (an all-metal hotend or a PTFE-lined one) limit temperature. A PTFE tube that reaches into the hotend should stay below about 240 °C, which rules out most nylon.
- Refab checks the loaded material against the recorded nozzle when deciding a start. Keep the nozzle record right: tell the Assistant after any nozzle change.

## Moisture
- PETG, TPU and nylon take up water from the air quickly; PLA slowly. Wet filament pops, strings and prints weak. See `drying-filament`.

## Fumes
- ABS and ASA give off fumes with a smell. Print them in a ventilated room or an enclosure with a filter.

## Record it
1. Tell the Assistant which filament is loaded. It records the material loaded with `update_printer_setup`, and adds a logbook entry with `log_printer_event`, kind filament loaded.
