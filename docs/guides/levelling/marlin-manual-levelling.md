---
title: Level the bed by hand with paper (Marlin)
applies_to: [marlin, creality-ender-3]
topic: levelling
summary: Level a bed that has adjustment knobs under each corner, using a sheet of paper as a feeler. Use it on an Ender 3 or any bed-screw printer after moving it, changing the bed surface, or when the first layer is uneven.
updated: 2026-12-03
sources:
  - title: Marlin, bed levelling overview
    url: https://marlinfw.org/docs/features/auto_bed_leveling.html
  - title: Teaching Tech, 3D printer calibration (first layer and levelling)
    url: https://teachingtechyt.github.io/calibration.html
licence: MIT
---

## When to level
- After the printer was moved or knocked.
- After changing or refitting the bed surface or the nozzle.
- When the first layer is thick in one corner and thin in another.

## What you need
- A sheet of ordinary printer paper (about 0.1 mm thick).
- A clean nozzle with no plastic stuck to its tip.

## Warm up first
The bed and nozzle grow a little when hot, so level at printing temperature.
1. Heat the bed to the temperature you print at (for PLA about 60 °C) and the nozzle to about 150 °C, hot enough to soften a stray blob but not to ooze. The person uses Heat in the Refab app or the printer's own screen; the Assistant can use `set_temperature`, within the printer's caps.
2. Wait five minutes for the bed to settle.

## Level
1. Home all axes: Home in the Refab app, the Assistant's `home`, or Auto Home on the printer's screen.
2. On the printer's screen, turn the stepper motors off (on an Ender 3: Prepare, then Disable steppers), so the person can move the head by hand. Do not move the head by hand while the motors hold it.
3. Move the nozzle over the first corner, about 30 mm in from each edge.
4. Slide the paper between the nozzle and the bed.
5. Turn that corner's knob until the paper drags lightly: it moves, but you feel the nozzle scratch it.
6. Repeat for the other three corners.
7. Go round all four corners a second time. Changing one corner moves the others a little.
8. Check the middle of the bed. If the paper is loose there and tight at the corners, the bed is bowed; see `bed-surfaces` about glass or a flatter plate.

## Check with a print
1. Print a first-layer test (see `reading-first-layer-test`).
2. If the line is thin, see-through or scraped near one corner, the nozzle is too close there: lower the bed a little at that corner.
3. If the line is round, does not stick, or lifts near one corner, the nozzle is too far there: raise the bed a little at that corner.

## Record it
1. Tell the Assistant you levelled. It adds a logbook entry with `log_printer_event`, kind levelled, which resets the "prints since levelling" counter.
