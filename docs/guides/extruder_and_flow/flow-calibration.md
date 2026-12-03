---
title: Calibrate flow with a test print
applies_to: [any]
topic: extruder_and_flow
summary: Tune the slicer's flow (extrusion multiplier) for one filament with a small test print, after e-steps are right. Use it for a new filament brand or type, or when top surfaces show gaps or ridges.
updated: 2026-12-03
sources:
  - title: Ellis' Print Tuning Guide, extrusion multiplier
    url: https://ellis3dp.com/Print-Tuning-Guide/articles/extrusion_multiplier.html
  - title: Teaching Tech, 3D printer calibration (flow)
    url: https://teachingtechyt.github.io/calibration.html
  - title: OrcaSlicer wiki, flow rate calibration
    url: https://github.com/SoftFever/OrcaSlicer/wiki/Calibration
licence: MIT
---

## Before you start
1. Check e-steps first: `marlin-esteps` or `klipper-rotation-distance`. Flow fixes the filament, not the extruder.
2. Dry the filament if it may be damp (`drying-filament`).
3. Level the bed and set the first layer (`z-offset-first-layer`).

## Print the test
Many slicers have a flow test built in (OrcaSlicer, Bambu Studio and PrusaSlicer each have one). Otherwise use a few flat squares, 30 mm wide and 3 mm tall, each sliced with a different flow.
1. In the slicer, make squares at flow 90 %, 95 %, 100 % and 105 % (or use the slicer's own test).
2. Slice for this printer. The Assistant uploads the file with `upload_file`, queues it with `queue_job` and asks to start it with `request_print`. The person approves the start and confirms the bed is clear.

## Read the result
Look at the top surface of each square under a bright light at a low angle.
1. **Too little flow:** gaps between lines, you can see the layer below.
2. **Too much flow:** ridges, a rough top, plastic piled at the edges.
3. **Right:** lines just touch and the top is smooth.
4. Pick the best square. If two look equally good, take the lower one.

## Record it
1. Set the flow in the slicer's filament profile for this filament.
2. Tell the Assistant the value and the filament. It records the flow with `update_printer_setup` and adds a logbook entry with `log_printer_event`, kind calibrated.
