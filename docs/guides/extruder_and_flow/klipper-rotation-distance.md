---
title: Measure the extruder's rotation distance (Klipper)
applies_to: [klipper, moonraker]
topic: extruder_and_flow
summary: Klipper sets the extruder with rotation distance instead of e-steps. Measure it after changing the extruder or its gear, or when every print is under- or over-extruded.
updated: 2026-12-03
sources:
  - title: Klipper, rotation distance
    url: https://www.klipper3d.org/Rotation_Distance.html
licence: MIT
---

## What rotation distance is
Rotation distance is how far filament moves for one full turn of the extruder motor. It is the reverse of e-steps: a bigger value pushes less per step. Measure it before tuning flow (`flow-calibration`).

## Measure
The person does this from the printer's own web page (Mainsail or Fluidd), at the printer.
1. Find the current `rotation_distance` in the extruder section of the printer's configuration file.
2. Heat the nozzle to the filament's usual temperature from the printer's web page.
3. Mark the filament 120 mm above the extruder's entry.
4. Extrude 100 mm slowly with the printer web page's extrude button at a low speed (about 1 to 2 mm/s).
5. Measure from the entry to the mark. If 20 mm is left, it pushed exactly 100 mm.

## Work out the new value
New rotation distance = current × (120 − what is left) ÷ 100.

Example: current 22.68, and 18 mm is left. It pushed 102 mm. New value = 22.68 × 102 ÷ 100 ≈ 23.13.

## Set it
1. The person edits `rotation_distance` in the configuration file on the printer's web page and restarts the firmware from there.
2. Measure again. Within 1 mm of 100 is good.

## Record it
1. Tell the Assistant the new value. It records it with `update_printer_setup` and adds a logbook entry with `log_printer_event`, kind calibrated.
2. Refab only records the value. It never changes the printer's configuration.
