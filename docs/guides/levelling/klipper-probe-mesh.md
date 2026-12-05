---
title: Calibrate the probe and save a bed mesh (Klipper)
applies_to: [klipper, moonraker]
topic: levelling
summary: Set a probe's Z offset and store a bed mesh on a Klipper printer. The person runs each command from the printer's own web page. Use it after fitting a probe or a new bed surface.
updated: 2026-12-03
sources:
  - title: Klipper, probe calibration
    url: https://www.klipper3d.org/Probe_Calibrate.html
  - title: Klipper, bed mesh
    url: https://www.klipper3d.org/Bed_Mesh.html
licence: MIT
---

## Before you start
1. Level the bed screws roughly first (`klipper-manual-levelling`).
2. Heat the bed to printing temperature and wait five minutes.
3. Keep the nozzle clean. Plastic on the tip makes the offset wrong.

## Set the probe's Z offset
Every command here moves the printer. The person types it in the console of Mainsail or Fluidd, standing by the printer.
1. **On the printer:** type `G28` to home.
2. **On the printer:** type `PROBE_CALIBRATE`. The printer probes the bed's centre, then lowers the nozzle near it.
3. Slide a sheet of paper under the nozzle.
4. **On the printer:** lower the nozzle in small steps with `TESTZ Z=-0.05` (and raise it with a positive number) until the paper drags lightly.
5. **On the printer:** type `ACCEPT`, then `SAVE_CONFIG`. Klipper writes the offset to its configuration and restarts.

## Store a mesh
1. **On the printer:** type `BED_MESH_CALIBRATE`. The probe touches a grid of points.
2. **On the printer:** type `SAVE_CONFIG` to keep the mesh as the default profile.
3. Your slicer's start code, or the printer's start macro, must load the mesh before a print. The person checks this; start code is a safety setting in Refab that only the person changes.

## Fine-tune with a print
1. Print a first-layer test (`reading-first-layer-test`).
2. Adjust the offset while it prints from the printer's web page (Z offset buttons), then save it there.

## Record it
1. Tell the Assistant the probe is set and a mesh is saved. It records the probe and levelling method with `update_printer_setup` and adds a logbook entry with `log_printer_event`.
