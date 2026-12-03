---
title: Measure extruder steps per mm (Marlin)
applies_to: [marlin, creality-ender-3]
topic: extruder_and_flow
summary: Check that the extruder pushes the length of filament it is asked to, and work out the right e-steps value. Use it after changing the extruder, its gear or motor, or when every print is under- or over-extruded.
updated: 2026-12-03
sources:
  - title: Marlin, set axis steps per unit
    url: https://marlinfw.org/docs/gcode/M092.html
  - title: Teaching Tech, 3D printer calibration (extruder e-steps)
    url: https://teachingtechyt.github.io/calibration.html
  - title: Ellis' Print Tuning Guide
    url: https://ellis3dp.com/Print-Tuning-Guide/
licence: MIT
---

## What e-steps are
E-steps (steps per mm of the extruder) tell the firmware how many motor steps push 1 mm of filament. A wrong value makes every print under- or over-extruded, whatever the slicer says. Measure e-steps before tuning flow (`flow-calibration`).

## What you need
- A ruler or calipers and a fine marker.
- The current e-steps value. On most Marlin printers it is shown on the printer's screen (often Control, Motion, Steps/mm, E steps). Refab also reads it when the printer connects and shows it in the printer's profile.

## Measure
Heating and extruding are done by the person on the printer's own screen.
1. Heat the nozzle to the filament's usual printing temperature. The person uses Heat in the Refab app or the printer's screen; the Assistant can use `set_temperature`, within the caps.
2. Mark the filament 120 mm above where it enters the extruder.
3. On the printer's screen, extrude 100 mm slowly (often Prepare, Move axis, Extruder, in 10 mm steps). Slow matters: fast extrusion slips and reads low.
4. Measure from the extruder's entry to the mark. If 20 mm is left, it pushed exactly 100 mm.

## Work out the new value
New e-steps = current e-steps × 100 ÷ (120 − what is left).

Example: the screen shows 93, and 25 mm is left. The extruder pushed 95 mm. New value = 93 × 100 ÷ 95 ≈ 97.9.

## Set it
The value is set by the person on the printer, not by Refab.
1. On the printer's screen, enter the new E steps value, then choose Store Settings so it survives a restart. Some stock firmware hides this menu; then the person uses the maker's tool or a firmware with the menu.
2. Measure again. Within 1 mm of 100 is good.

## Record it
1. Tell the Assistant the new value. It records e-steps with `update_printer_setup` and adds a logbook entry with `log_printer_event`, kind calibrated.
2. Refab only records the value. It never writes it to the printer.
