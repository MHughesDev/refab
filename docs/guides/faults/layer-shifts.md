---
title: Layer shifts
applies_to: [any]
topic: faults
summary: Step-by-step checks when layers suddenly move sideways partway up a print. Use it for a print that looks like a stair step on one or both axes.
updated: 2026-12-03
sources:
  - title: Simplify3D, print quality troubleshooting (layer shifting)
    url: https://www.simplify3d.com/resources/print-quality-troubleshooting/
  - title: Ellis' Print Tuning Guide
    url: https://ellis3dp.com/Print-Tuning-Guide/
licence: MIT
---

## What a layer shift is
The printer loses track of where the head is, and every layer after that is offset. The cause is almost always mechanical, or the nozzle hitting the print.

## Check, in this order
Do mechanical checks with the printer switched off and cold.
1. **Collision:** look at the print. Curled-up edges or blobs can catch the nozzle and knock the head. Fix warping (`warping-and-adhesion`), or turn on z-hop when travelling in the slicer.
2. **Belts:** press each belt in the middle. It should feel firm, like a low guitar string, not floppy. Tighten a loose belt with the printer's tensioner.
3. **Pulleys:** check the small grub screws that hold each pulley on its motor shaft. A loose pulley slips. One screw should sit on the flat of the shaft.
4. **Free movement:** with the motors off, move the head and the bed by hand. They should move smoothly with no tight spots. Clean the rails or rods, and adjust the eccentric nuts on wheel printers (`routine-maintenance`).
5. **Cables and obstacles:** check no cable or object stops the head or bed at one point.
6. **Speed:** very high speeds or accelerations in the slicer can make motors skip. Slow down by a quarter and test again.
7. **Motor heat:** a stepper driver that overheats can skip. Check the board's fan runs.

## Test it
1. Print a small, tall test part. The Assistant can upload, queue and request it (`upload_file`, `queue_job`, `request_print`); the person approves the start and confirms the bed is clear.

## Record it
1. Tell the Assistant what you found and fixed. It adds a logbook entry with `log_printer_event`, kind problem or maintenance.
