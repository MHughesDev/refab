---
title: Read a first-layer test
applies_to: [any]
topic: first_layer
summary: How to tell from the first layer whether the nozzle is too close, too far or right, and what to change. Use it while a first-layer test prints, or when a print fails in its first minutes.
updated: 2026-12-03
sources:
  - title: Ellis' Print Tuning Guide, first layer squish
    url: https://ellis3dp.com/Print-Tuning-Guide/articles/first_layer_squish.html
  - title: Simplify3D, print quality troubleshooting
    url: https://www.simplify3d.com/resources/print-quality-troubleshooting/
licence: MIT
---

## Too far from the bed
- Lines are round, like spaghetti, with gaps between them.
- Lines do not stick, drag around, or lift at corners.
- Fix: lower the nozzle (Z offset more negative) by 0.02 to 0.05 mm. See `z-offset-first-layer`.

## Too close to the bed
- Lines are very thin or see-through, or the surface looks scraped.
- Ridges or rough waves appear, with plastic pushed up beside the nozzle.
- The extruder clicks, or no plastic comes out on parts of the bed.
- Fix: raise the nozzle by 0.02 to 0.05 mm.

## About right
- Lines are flat on top and touch each other with no gaps.
- The surface is smooth and even, and a fingernail cannot lift a line.
- The bottom of the finished part is flat with no visible lines between paths.

## Uneven across the bed
- Good in one area, too close or too far in another: the bed is not level, or the mesh is out of date.
- Fix: level again (`marlin-manual-levelling`) or store a new mesh (`marlin-probe-mesh`, `klipper-probe-mesh`).

## Good height but poor sticking
- Clean the bed with soap and water or isopropyl alcohol (`bed-surfaces`).
- Check the bed temperature suits the filament (`material-temperatures`).
- See `warping-and-adhesion`.

## Using the camera
If the printer has a camera set up in Refab, the person can watch the first layer from the app. Changing the Z offset is still done by the person on the printer.
