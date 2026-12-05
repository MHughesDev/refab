---
title: Thermal runaway and heating errors
applies_to: [any]
topic: faults
summary: What to do when the printer stops with a heating failed, thermal runaway, min or max temperature error. Stop, power off and check the wiring; the protection always stays on. Use it whenever the firmware halts for a temperature reason.
updated: 2026-12-03
sources:
  - title: Marlin, configuration (thermal protection)
    url: https://marlinfw.org/docs/configuration/configuration.html
  - title: Klipper, config checks (heaters)
    url: https://www.klipper3d.org/Config_checks.html
licence: MIT
---

## What the error means
The firmware's thermal protection watches each heater. It stops the printer when:
- a heater does not warm up as fast as expected (heating failed);
- the temperature falls or rises unexpectedly while holding (thermal runaway);
- the reading is impossible, too low or too high (min temp or max temp). This usually means a broken thermistor or wire.

This protection prevents fires. It must stay on. Refab treats such a halt as a fault: the printer does not resume without a person, and the cause is fixed first.

## Stop and make safe
1. Switch the printer off at its power switch.
2. Let it cool fully.
3. Do not restart a print until you have found the cause.

## Check, with the printer off and cold
1. **Thermistor:** check it is pushed fully into the heater block (or the bed) and clamped. A thermistor that slipped out reads too cold, and the firmware sees the heater "not heating".
2. **Wires:** follow the heater and thermistor wires from the hotend to the board. Look for breaks, pinches, melted insulation or loose connectors, especially where the wires bend as the head moves.
3. **Heater cartridge:** check it is clamped in the block.
4. **Draughts and fans:** a part-cooling fan blowing on the heater block, or a strong draught, can cool it faster than it heats. Fit a silicone sock and check the fan duct.
5. **Bed:** for a bed error, check the bed's thick power wires and its connector for brown or melted spots. A burnt connector is a fire risk: replace it before using the printer.

## After a fix
1. Switch on. Both heaters should read room temperature (about 20 °C) and stay steady.
2. Heat to a moderate temperature while watching: Heat in the Refab app, or the Assistant's `set_temperature`, within the caps.
3. If the error came after changing parts, run a PID tune (`pid-tuning`).
4. If it happens again and you cannot find the cause, replace the thermistor, then the heater cartridge.

## Record it
1. Tell the Assistant what happened and what you fixed. It adds a logbook entry with `log_printer_event`, kind problem, or part replaced.
