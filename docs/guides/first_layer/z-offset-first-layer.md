---
title: Set the Z offset for a good first layer
applies_to: [any]
topic: first_layer
summary: Set how far the nozzle sits above the bed on the first layer, with a test print and small adjustments while it prints. Use it after levelling, a nozzle or bed surface change, or when the first layer does not stick or is scraped.
updated: 2026-12-03
sources:
  - title: Ellis' Print Tuning Guide, first layer squish
    url: https://ellis3dp.com/Print-Tuning-Guide/articles/first_layer_squish.html
  - title: Prusa Knowledge Base, first layer calibration
    url: https://help.prusa3d.com/
  - title: Klipper, probe calibration
    url: https://www.klipper3d.org/Probe_Calibrate.html
licence: MIT
---

## What the Z offset is
The Z offset moves the whole print up or down by a small amount, so the first layer is pressed onto the bed just enough. Levelling makes the gap even; the Z offset sets how big it is.

## Before you start
1. Level the bed (`marlin-manual-levelling`, `marlin-probe-mesh`, `klipper-probe-mesh` or `prusa-bambu-automatic-levelling`).
2. Clean the bed surface (`bed-surfaces`) and the nozzle tip.

## Print a first-layer test
1. Use a single-layer test: a large square or a set of squares, one layer high, at your usual first-layer height (often 0.2 mm).
2. Slice it for this printer. The Assistant uploads it with `upload_file`, queues it with `queue_job` and asks to start it with `request_print`. The person approves the start and confirms the bed is clear.
3. Stand by the printer.

## Adjust while it prints
Adjusting moves the nozzle. The person does it on the printer's own screen or web page.
1. Marlin: on the printer's screen, use Z offset or Babystep Z (often under Tune) during the print.
2. Klipper: on the printer's web page, use the Z offset buttons during the print.
3. Prusa: the first-layer calibration on the printer's screen lets you turn the knob while it prints.
4. Change it in small steps, 0.02 to 0.05 mm at a time. A smaller (more negative) number moves the nozzle closer to the bed.
5. Watch each change for a few lines before the next one. See `reading-first-layer-test` for what to look for.

## Save it
1. Marlin: store the settings from the printer's menu (Store Settings), if your firmware does not save the offset by itself.
2. Klipper: save it from the printer's web page.
3. Prusa and Bambu: the printer keeps it.

## Record it
1. Tell the Assistant the first layer is set. It adds a logbook entry with `log_printer_event`, kind calibrated.
