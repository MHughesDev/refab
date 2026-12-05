---
title: First set-up of a Marlin printer over USB
applies_to: [marlin, creality-ender-3]
topic: first_setup
summary: Connect a Marlin printer such as an Ender 3 to the Refab PC by USB, add it, fill its profile and print a first test. Use it for a new printer or one moved to a new PC.
updated: 2026-12-03
sources:
  - title: Marlin firmware documentation
    url: https://marlinfw.org/docs/basics/introduction.html
  - title: Creality Ender 3 support and downloads
    url: https://www.creality.com/pages/download-ender-3
licence: MIT
---

## Before you start
1. Put the printer on a steady table, away from drafts.
2. Check that the power supply's voltage switch (if it has one) matches your mains.
3. Check that the bed and the hotend are clean, and that nothing lies on the bed.
4. Have a USB cable that carries data, not only power. A short cable is best.

## Connect the printer
1. Switch the printer on.
2. Plug the USB cable into the printer and into the Refab PC.
3. Wait a few seconds. Windows installs the USB serial driver by itself for most printers. Some older boards need the CH340 driver from the board maker.
4. Check that the Refab tray app on the PC is running.

## Add it to Refab
1. Ask the Assistant to look for printers, or open Add printer in the Refab app. The Assistant uses `scan_for_printers`, which only lists what the PC sees on USB; nothing moves or heats.
2. Pick the printer from the list and give it a name, for example "Ender 3 workshop". The Assistant adds it with `add_printer`.
3. A new printer starts with no profile. Nothing can heat it or start a print until the person fills in its profile.

## Fill in the profile
1. In the Refab app, open the printer's settings and pick its catalog profile if one fits (for example Creality Ender 3, stock firmware).
2. Check the build volume, the nozzle diameter and the temperature limits against the printer's manual. Only the person sets the temperature caps.
3. Tell the Assistant what is on the printer: the nozzle size and material, the bed surface, the extruder type. It records these set-up facts with `update_printer_setup`, and you can undo each one on the printer's page.

## Check that it answers
1. Open the printer's page in the app. The temperatures should show and update.
2. Home the printer: tap Home in the app, or the Assistant uses `home`, under the printer's approval settings. Stand by the printer the first time.
3. If an axis hits its end and keeps grinding, switch the printer off at once and check the endstop switch and its cable.

## Level the bed and print a test
1. Level the bed. See `marlin-manual-levelling`, or `marlin-probe-mesh` if the printer has a probe.
2. Print a small first-layer test. Slice it in your slicer, then the Assistant uploads it with `upload_file`, queues it with `queue_job` and asks to start it with `request_print`. The person approves the start and confirms the bed is clear.
3. Watch the first layer. See `reading-first-layer-test`.

## Record what you did
1. Tell the Assistant you levelled and printed a test. It writes a logbook entry with `log_printer_event`.
