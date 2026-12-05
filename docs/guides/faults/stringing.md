---
title: Stringing and oozing
applies_to: [any]
topic: faults
summary: Step-by-step checks for thin strings or hairs between parts of a print. Use it when travel moves leave strings, blobs or a cobweb across gaps.
updated: 2026-12-03
sources:
  - title: Simplify3D, print quality troubleshooting (stringing or oozing)
    url: https://www.simplify3d.com/resources/print-quality-troubleshooting/
  - title: Ellis' Print Tuning Guide, retraction
    url: https://ellis3dp.com/Print-Tuning-Guide/articles/retraction.html
licence: MIT
---

## Check, in this order
1. **Wet filament:** the most common cause, especially for PETG and TPU. Dry it (`drying-filament`) before changing any setting.
2. **Temperature:** print 5 to 10 °C cooler, within the filament's range (`material-temperatures`). A temperature tower shows the best value.
3. **Retraction:** in the slicer, check retraction is on. Typical starting points: direct drive about 0.5 to 1 mm, Bowden about 4 to 6 mm, at about 35 to 45 mm/s. Change in small steps: too much retraction can clog the hotend.
4. **Travel:** turn on the slicer's option to avoid crossing perimeters, and raise the travel speed if it is low.
5. **Nozzle:** a worn or dirty nozzle oozes more. Clean it, or swap it (`nozzle-swap`).

## Test it
1. Print a stringing test (two thin towers a few centimetres apart). Most slicers have one. The Assistant can upload, queue and request it (`upload_file`, `queue_job`, `request_print`); the person approves the start and confirms the bed is clear.
2. Change one setting at a time and compare.

## Record it
1. Retraction and temperature belong to the slicer's filament profile.
2. Tell the Assistant what worked for this filament. It can add a logbook entry with `log_printer_event`, kind calibrated.
