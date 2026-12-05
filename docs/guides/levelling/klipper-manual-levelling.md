---
title: Level bed screws on a Klipper printer
applies_to: [klipper, moonraker]
topic: levelling
summary: Level a bed with adjustment screws on a Klipper printer, with the paper method or Klipper's screw helpers run by the person. Use it after moving the printer or changing the bed surface.
updated: 2026-12-03
sources:
  - title: Klipper, manual levelling
    url: https://www.klipper3d.org/Manual_Level.html
  - title: Klipper, bed level
    url: https://www.klipper3d.org/Bed_Level.html
licence: MIT
---

## Choose a method
- **Paper only:** works on any printer. Follow the steps in `marlin-manual-levelling`; the paper part is the same on Klipper.
- **Klipper's screw helper:** Klipper can walk you from screw to screw, or, with a probe, tell you how far to turn each screw. Both are set up in the printer's configuration file.

## Use the screw helper (no probe)
This moves the printer. The person runs it from the printer's own web page (Mainsail or Fluidd) or its screen.
1. Heat the bed to printing temperature first: in the printer's own web page, or the Assistant's `set_temperature` once network printers are in Refab.
2. **On the printer:** in the console of Mainsail or Fluidd, type `BED_SCREWS_ADJUST`. The printer homes and moves the nozzle over the first screw.
3. Adjust the screw with the paper method until the paper drags lightly.
4. **On the printer:** type `ACCEPT` if you turned the screw, or `ADJUSTED` when you had to change it a lot, to move to the next screw.
5. Repeat until every screw is accepted without turning.

## Use the screw calculator (with a probe)
1. **On the printer:** in the console, type `SCREWS_TILT_CALCULATE`. The probe touches beside each screw.
2. Klipper prints how far to turn each screw, for example "CW 00:15" (a quarter turn clockwise).
3. Turn each screw as shown, then run it again until every screw is within a few minutes of a turn.

## Record it
1. Tell the Assistant you levelled. It adds a logbook entry with `log_printer_event`, kind levelled.
