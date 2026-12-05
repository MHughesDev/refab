---
title: First set-up of a Prusa printer
applies_to: [prusa]
topic: first_setup
summary: Set up a Prusa printer (MK3, MK4, MINI and similar) with its own wizard, then connect it to Refab. Use it for a new Prusa or one after a factory reset.
updated: 2026-12-03
sources:
  - title: Prusa Knowledge Base
    url: https://help.prusa3d.com/
  - title: Prusa Firmware (MK3) source and documentation
    url: https://github.com/prusa3d/Prusa-Firmware
licence: MIT
---

## Run the printer's wizard
Prusa printers come with a set-up wizard on their own screen. It checks the fans, the axes, the heaters and the probe, and it calibrates the first layer.
1. Switch the printer on. If the wizard does not start, open it from the printer's menu (Calibration, then Wizard).
2. Follow each step on the printer's screen. The person does this at the printer; Refab is not involved.
3. When the wizard asks for the first-layer calibration, follow `z-offset-first-layer` and the printer's own instructions.

## Connect it to Refab
1. A Prusa with a USB port can be connected to the Refab PC with a data USB cable, like a Marlin printer. Then follow "Add it to Refab" in `marlin-usb-first-setup`.
2. Network connection (PrusaLink) comes in a later Refab version.

## Fill in the profile
1. In the Refab app, pick the printer's catalog profile if one fits, and check the build volume, the nozzle and the temperature limits.
2. Tell the Assistant which nozzle and sheet are fitted. It records them with `update_printer_setup`.

## Record it
1. Tell the Assistant the wizard passed. It adds a logbook entry with `log_printer_event`, kind calibrated.
