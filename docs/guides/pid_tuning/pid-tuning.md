---
title: PID tuning, when it is needed and how the person runs it
applies_to: [marlin, klipper, moonraker, prusa, bambu]
topic: pid_tuning
summary: A PID tune teaches the firmware how a heater warms up, so the temperature stays steady. Use it after a new hotend, heater cartridge, thermistor, silicone sock or part-cooling fan, or when the temperature swings.
updated: 2026-12-03
sources:
  - title: Marlin, PID autotune
    url: https://marlinfw.org/docs/gcode/M303.html
  - title: Klipper, config checks (PID calibration)
    url: https://www.klipper3d.org/Config_checks.html
  - title: Prusa Knowledge Base
    url: https://help.prusa3d.com/
licence: MIT
---

## When it is needed
- After replacing the hotend, heater cartridge or thermistor (`hotend-replace`).
- After adding or removing a silicone sock on the heater block.
- When the temperature swings more than about 2 °C while printing, overshoots by more than 5 °C, or heating ends in a heating error.
- Not needed for a nozzle swap of the same type.

A tune heats the printer for several minutes. The person runs it on the printer, standing by it. Refab does not run PID tunes: a tune is a firmware command outside the Refab controls, and a guided routine for it may come in a later Refab version, started by a person.

## Before you tune
1. Clean the nozzle and the heater block.
2. Fit the silicone sock if you print with it.
3. Let the hotend cool to room temperature.
4. Turn the part-cooling fan to the speed you usually print at, if your firmware's tune allows it.

## Marlin
1. Many Marlin printers have PID Autotune in the printer's own menu (Configuration, Advanced, Temperature). Choose the hotend, set your usual printing temperature, and start it.
2. If the menu is missing, a person can run it from a terminal program on a PC that has the printer's USB port. Refab must not be connected to the printer at that moment, because only one program can use the port.
3. **On the printer:** in that terminal, the person types `M303 E0 S210 C8 U1` (hotend, 210 °C, eight cycles, use the result), then `M500` to store it.
4. Repeat for the bed with E-1 at your bed temperature, if the firmware has bed PID turned on.

## Klipper
1. **On the printer:** in the console of Mainsail or Fluidd, the person types `PID_CALIBRATE HEATER=extruder TARGET=210`.
2. Wait until it finishes (several minutes).
3. **On the printer:** type `SAVE_CONFIG`. Klipper stores the values and restarts.
4. For the bed: **On the printer:** `PID_CALIBRATE HEATER=heater_bed TARGET=60`, then `SAVE_CONFIG`.

## Prusa
1. On the printer's screen, open Calibration, then PID calibration. Enter the temperature and start it.
2. The printer stores the result itself.

## Bambu
1. Bambu printers tune their heaters themselves during the start-up calibration. Run it again from the printer's screen after a hotend change.

## Check it
1. Heat the nozzle to printing temperature (Heat in the Refab app, or the Assistant's `set_temperature`, within the caps) and watch the graph in the Refab app. It should rise smoothly and hold within about 1 °C.

## Record it
1. Tell the Assistant you ran a PID tune. It adds a logbook entry with `log_printer_event`, kind calibrated.
