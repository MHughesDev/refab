---
title: Dry and store filament
applies_to: [any]
topic: materials
summary: How to tell that filament is wet, how long and how hot to dry each type, and how to store it dry. Use it when prints pop, hiss, string or come out weak, or before printing nylon, TPU or PETG.
updated: 2026-12-03
sources:
  - title: Prusa Knowledge Base, drying filament
    url: https://help.prusa3d.com/
  - title: Bambu Lab Wiki, filament drying
    url: https://wiki.bambulab.com/en/home
licence: MIT
---

## Signs of wet filament
- Popping or hissing at the nozzle, small bubbles or steam.
- More stringing than usual, rough or fuzzy surfaces.
- Weak, brittle parts, or filament that snaps on the spool (PLA gets brittle with age too).

## How to dry
Use a filament dryer, or a food dehydrator that holds a steady temperature. A kitchen oven is risky: its temperature swings, and a spool can melt.

| Filament | Temperature | Time |
|---|---|---|
| PLA | 45 to 50 °C | 4 to 6 h |
| PETG | 60 to 65 °C | 4 to 6 h |
| ABS, ASA | 65 to 80 °C | 4 h |
| TPU | 50 to 55 °C | 4 to 8 h |
| Nylon (PA) | 70 to 80 °C | 8 to 12 h |

Stay below the temperature the spool itself can take: some plastic spools soften at about 60 °C. The maker's label comes first.

Never dry filament on the printer's heated bed through Refab. The bed is for printing, and heating it for hours unattended is not what its controls are for.

## Store it dry
1. Keep open spools in a sealed box or bag with silica gel.
2. Recharge silica gel when its colour changes, as its label says.
3. For nylon, print straight from a dry box if you can.

## Record it
1. Tell the Assistant you dried a spool. It can note it with `log_printer_event`, kind note.
