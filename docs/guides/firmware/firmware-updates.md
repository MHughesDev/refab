---
title: When a firmware update is worth it, and who does it
applies_to: [any]
topic: firmware
summary: When updating a printer's firmware helps, the risks, and the rule that the person flashes it with the maker's tool; Refab never sends a firmware update. Use it before any firmware change.
updated: 2026-12-03
sources:
  - title: Marlin, installing Marlin
    url: https://marlinfw.org/docs/basics/install.html
  - title: Creality, firmware downloads
    url: https://www.creality.com/pages/download-ender-3
  - title: Prusa Firmware releases
    url: https://github.com/prusa3d/Prusa-Firmware/releases
licence: MIT
---

## Refab never flashes firmware
Refab does not send a firmware update to a printer, and its safety gate on the PC refuses the firmware-update command even if asked. Firmware is changed by the person, with the maker's tool or the firmware project's own method, with Refab disconnected from that printer.

## When an update is worth it
- **Safety:** old firmware without thermal runaway protection. Some early printers shipped without it. An update that adds it is strongly worth it.
- **Hardware:** you fitted a probe, a new board, a new thermistor type or a new display that the old firmware does not support.
- **A known bug** that the maker's release notes say is fixed, and that affects you.
- **Features** you need: a mesh, a stored Z offset, a runout sensor.

## When to wait
- The printer prints well and you need none of the above.
- The release is new and others have not used it yet.
- You cannot find firmware built for your exact board and printer. The wrong build can stop the printer working, or heat wrongly.

## Before the person flashes
1. Note the current version (`which-firmware`).
2. Write down calibrated values that may be reset: e-steps, Z offset, PID values. The Assistant can read the recorded ones from the logbook with `get_printer_log`.
3. Download the firmware from the maker or the firmware project, for your exact board.
4. Follow the maker's steps exactly.

## After flashing
1. Reconnect the printer. Refab detects the new version and writes a logbook entry.
2. Check the temperatures read correctly, then home the printer, standing by it.
3. Re-check e-steps (`marlin-esteps`), PID (`pid-tuning`) and the first layer (`z-offset-first-layer`).
4. Tell the Assistant what you flashed. It adds a logbook entry with `log_printer_event`, kind firmware updated.
