---
title: Filament runout
applies_to: [any]
topic: faults
summary: What to do when the spool runs out or the runout sensor trips during a print, and how to check a sensor that trips falsely. Use it when a print pauses for filament.
updated: 2026-12-03
sources:
  - title: Marlin, filament runout sensor
    url: https://marlinfw.org/docs/gcode/M412.html
  - title: Prusa Knowledge Base, filament sensor
    url: https://help.prusa3d.com/
licence: MIT
---

## When the printer pauses for filament
A printer with a runout sensor pauses by itself when the filament ends. Refab treats a pause the printer starts itself as a fault, so it does not resume without a person.
1. Go to the printer.
2. Unload what is left of the old filament from the printer's screen, if it does not do it itself.
3. Load the new filament from the printer's screen until it flows cleanly.
4. Remove the purged plastic from under the nozzle with tweezers. Do not touch the print.
5. Continue as the printer's screen asks (on many printers, press the knob once the new filament flows).
6. If Refab still shows the print as paused after a fault, the person resumes it in the Refab app. The Assistant cannot resume after a fault.
7. Check the first new layer bonds to the old ones.

## When there is no sensor
The printer keeps "printing" with no plastic.
1. The person cancels the job in the Refab app, or the Assistant uses `cancel_job`.
2. Check spool weights before long prints. Record what is loaded so the Assistant can warn when a print needs more than is left.

## A sensor that trips falsely
1. Check the filament path: the sensor needs the filament to pass through it straight.
2. Check its cable and connector.
3. Clean dust out of an optical sensor with a puff of air.

## Record it
1. Tell the Assistant you loaded a new spool. It records the material loaded with `update_printer_setup` and adds a logbook entry with `log_printer_event`, kind filament loaded.
