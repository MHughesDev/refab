---
title: Automatic levelling on Prusa and Bambu printers
applies_to: [prusa, bambu]
topic: levelling
summary: Prusa and Bambu printers measure the bed by themselves before each print. This guide says what the person still does to keep that working, and when to run the printer's own calibration.
updated: 2026-12-03
sources:
  - title: Prusa Knowledge Base
    url: https://help.prusa3d.com/
  - title: Bambu Lab Wiki
    url: https://wiki.bambulab.com/en/home
licence: MIT
---

## What the printer does by itself
- Prusa MK3, MK4 and MINI probe a grid on the steel sheet at the start of each print, when the slicer's start code asks for it (the stock Prusa profiles do).
- Bambu printers can level the bed before each print; the option is in the print dialog of Bambu Studio or on the printer's screen.
- Neither needs bed screws turned by hand.

## What the person does
1. Keep the sheet or plate clean and free of plastic. Dirt under a sheet tilts it; dirt on top makes the probe read wrong.
2. Seat the sheet or plate fully on its pins or locating edge each time.
3. Keep the nozzle tip clean. A blob on the nozzle makes the probe (on a Prusa MK4 the nozzle itself is the probe) read a false height.
4. Leave bed levelling turned on in the slicer or print dialog. Turning it off saves time, but only when the plate and printer have not changed.

## When to run the full calibration
Run it from the printer's own menu, standing by the printer:
- After moving the printer, swapping the nozzle or hotend, or changing the sheet type.
- When the first layer is uneven although levelling ran.
- Prusa: run the first-layer calibration from the Calibration menu (see `z-offset-first-layer`).
- Bambu: run the calibration from the printer's settings screen; it levels, measures vibration and checks the motors.

## Record it
1. Tell the Assistant what you ran. It adds a logbook entry with `log_printer_event`, kind calibrated or levelled.
