---
title: Which firmware and version a printer runs
applies_to: [any]
topic: firmware
summary: How to find a printer's firmware name and version, what Refab detects by itself, and why it matters for set-up. Use it before following a firmware-specific guide or when a menu in a guide is missing.
updated: 2026-12-03
sources:
  - title: Marlin, firmware info report
    url: https://marlinfw.org/docs/gcode/M115.html
  - title: Klipper documentation
    url: https://www.klipper3d.org/Overview.html
  - title: Prusa Firmware releases
    url: https://github.com/prusa3d/Prusa-Firmware/releases
licence: MIT
---

## What Refab detects
When a printer connects, Refab asks it for its firmware name and version and what it can do: levelling, a stored mesh, the probe offset, the steps per mm and the speed limits. These read-only questions change nothing on the printer.
1. The Assistant reads them with `get_printer_profile`. Each value says where it came from: the person, the printer itself, or the catalog profile.
2. When the version or a setting changes between connections, Refab writes a detected entry in the printer's logbook. The Assistant reads it with `get_printer_log`.

## Find it on the printer
- **Marlin:** the version is on the boot screen, or in the printer's menu (often Info, or About Printer). Creality stock firmware shows it under Info.
- **Klipper:** on the printer's web page (Mainsail or Fluidd), in the system or machine panel. Moonraker shows the versions of Klipper, Moonraker and the web page.
- **Prusa:** on the printer's screen under Support (or Info), with the build number.
- **Bambu:** on the printer's screen under Settings, Firmware.

## Why it matters
- Guides and slicer profiles differ between Marlin, Klipper, Prusa and Bambu firmware. Pick the guide whose `applies_to` names the firmware.
- Menus move between versions. A step that names a menu may look different on older firmware.
- Some features (a mesh, a stored Z offset, a runout sensor) exist only when the firmware was built with them.

## Record it
1. If the version came from the person rather than detection, tell the Assistant. It adds a logbook entry with `log_printer_event`, kind note.
