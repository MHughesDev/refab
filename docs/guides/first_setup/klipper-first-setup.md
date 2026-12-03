---
title: First set-up of a Klipper printer (Moonraker)
applies_to: [klipper, moonraker]
topic: first_setup
summary: What the person checks on a Klipper printer with Moonraker before Refab can use it over the local network. Network printers come in a later Refab version; this guide prepares the printer.
updated: 2026-12-03
sources:
  - title: Klipper installation
    url: https://www.klipper3d.org/Installation.html
  - title: Klipper config checks
    url: https://www.klipper3d.org/Config_checks.html
  - title: Moonraker documentation
    url: https://moonraker.readthedocs.io/en/latest/
licence: MIT
---

## What Refab needs
1. Klipper running on the printer's host (often a Raspberry Pi or a board inside the printer).
2. Moonraker running next to it, reachable on your home network.
3. The printer and the Refab PC on the same local network. Refab never reaches a printer over the internet.

Refab talks to Moonraker, not to Klipper directly. Adding a network printer is done by the person in the Refab app, because it may need an access key; the Assistant never takes one.

## Check the printer first
Do these on the printer's own web page (Mainsail or Fluidd) or its screen, not through Refab.
1. Open the printer's web page from a browser on the same network. If it loads, Moonraker is running.
2. Check that the configuration loads without errors. Klipper shows an error banner if a section is wrong.
3. Work through Klipper's config checks (linked above): each endstop, each stepper's direction, the heaters and the thermistors. These checks move and heat the printer; the person does them at the printer.
4. Check that both heaters reach a moderate temperature steadily. If a heater climbs slowly or swings, see `pid-tuning`.

## Give it a fixed address
1. In your router, reserve an address for the printer's host, so it keeps the same address after a restart.
2. Write the address down. You enter it in the Refab app when network printers are available.

## Tell the Assistant about the set-up
1. Say what is on the printer: nozzle size and material, extruder type, probe, bed surface.
2. The Assistant records these with `update_printer_setup`, and you can undo each one.

## Next steps
1. Level the bed: `klipper-manual-levelling` for bed screws, or `klipper-probe-mesh` for a probe.
2. Measure the extruder: `klipper-rotation-distance`.
3. Set the first layer: `z-offset-first-layer`.
