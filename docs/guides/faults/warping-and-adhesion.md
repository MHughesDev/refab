---
title: Warping and poor bed adhesion
applies_to: [any]
topic: faults
summary: Step-by-step checks when prints do not stick, come loose mid-print or lift at the corners. Use it for curled corners, prints that detach, or a first layer that will not hold.
updated: 2026-12-03
sources:
  - title: Simplify3D, print quality troubleshooting (warping, not sticking to the bed)
    url: https://www.simplify3d.com/resources/print-quality-troubleshooting/
  - title: Prusa Knowledge Base, adhesion
    url: https://help.prusa3d.com/
licence: MIT
---

## Check, in this order
1. **Clean surface:** skin oil stops adhesion. Wash the plate with warm water and dish soap, or wipe it with isopropyl alcohol. See `bed-surfaces`.
2. **First layer height:** a nozzle too far from the bed is the next most common cause. See `reading-first-layer-test` and `z-offset-first-layer`.
3. **Level:** a corner that never sticks is often a corner too low. See `marlin-manual-levelling`.
4. **Bed temperature:** use the filament's range (`material-temperatures`). Too hot can make PLA soft and lift too.
5. **Right surface:** some surfaces suit some filaments badly. See the table in `bed-surfaces`.
6. **First-layer speed:** slow the first layer to about 20 mm/s in the slicer.
7. **Part fan:** turn it off for the first layers, and keep it low for ABS and ASA.

## Warping (corners lifting)
Warping comes from the plastic shrinking as it cools.
1. Keep drafts away: close windows, keep the printer away from fans and air conditioning.
2. Print ABS, ASA and nylon in an enclosure.
3. Add a brim in the slicer (5 to 10 mm) for parts with sharp corners.
4. Round sharp corners in the design if you can.
5. Dry nylon and PETG first (`drying-filament`).

## A print that came loose
1. If the print is loose and the head is dragging plastic, cancel it: the person taps Cancel in the Refab app, or the Assistant uses `cancel_job`.
2. Let the printer cool, then clear the bed. The next start needs the person's bed-clear confirmation.

## Record it
1. Tell the Assistant what you changed. It adds a logbook entry with `log_printer_event`, kind problem or cleaned.
