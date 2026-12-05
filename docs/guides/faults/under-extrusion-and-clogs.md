---
title: Under-extrusion and clogged nozzles
applies_to: [any]
topic: faults
summary: Step-by-step checks when too little plastic comes out, lines are thin or gappy, or nothing comes out at all. Use it for gaps in walls, weak parts, a clicking extruder or a blocked nozzle.
updated: 2026-12-03
sources:
  - title: Simplify3D, print quality troubleshooting (under-extrusion, not extruding)
    url: https://www.simplify3d.com/resources/print-quality-troubleshooting/
  - title: Ellis' Print Tuning Guide
    url: https://ellis3dp.com/Print-Tuning-Guide/
  - title: Prusa Knowledge Base, clogged nozzle
    url: https://help.prusa3d.com/
licence: MIT
---

## First, stop safely
1. If a print is running and nothing comes out, cancel it: the person taps Cancel in the Refab app, or the Assistant uses `cancel_job`.
2. Do not leave a heated nozzle sitting with no filament moving for long.

## Check the easy things
1. **Filament:** is the spool tangled, empty or stuck? Does it unwind freely?
2. **Settings:** does the slicer's filament diameter (1.75 mm) and nozzle size match the printer? Is the flow far below 100 %? Is the temperature at least the low end for the filament (`material-temperatures`)?
3. **First layer:** a nozzle too close to the bed blocks the plastic on the first layer only. See `reading-first-layer-test`.
4. **Moisture:** popping or hissing means wet filament. See `drying-filament`.

## Check the extruder
1. Listen while printing. Clicking or a skipping gear means the extruder cannot push. That points to a clog, a nozzle too close, or a temperature too low.
2. With the printer cold and off, open the extruder lever and look at the drive gear. Clean out plastic dust with a brush.
3. Check the tension: too loose slips, too tight flattens the filament.
4. Check e-steps if every print is under-extruded: `marlin-esteps` or `klipper-rotation-distance`.

## Clear a partial clog
These steps heat the nozzle and push filament. The person does them on the printer's own screen.
1. Heat the nozzle 10 to 20 °C above the filament's usual temperature, still below the printer's cap.
2. Unload the filament from the printer's screen. Cut off the damaged end.
3. **Cold pull:** load a piece of nylon or PLA cleaning filament, heat it to about 250 °C for nylon or 200 °C for PLA, push a little through by hand, then let the nozzle cool to about 90 °C (nylon) or 100 °C (PLA) and pull the filament out firmly. The tip should come out with a nozzle-shaped plug of dirt. Repeat until it comes out clean.
4. If cold pulls do not clear it, swap the nozzle (`nozzle-swap`).

## A clog above the nozzle (heat creep)
1. Signs: prints fail after some time, often with PLA in a warm room or enclosure, and the filament comes out with a swollen end.
2. Check the hotend's heat-sink fan spins whenever the hotend is warm. Replace it if it is slow or noisy.
3. On a hotend with a PTFE tube inside, check the tube sits tight against the nozzle with no gap. A gap fills with plastic.

## Record it
1. Tell the Assistant what you found and fixed. It adds a logbook entry with `log_printer_event`, kind problem, or part replaced if you swapped a part.
