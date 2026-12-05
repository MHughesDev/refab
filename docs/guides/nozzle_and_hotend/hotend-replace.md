---
title: Replace a hotend, heater or thermistor
applies_to: [any]
topic: nozzle_and_hotend
summary: Replace a whole hotend, or its heater cartridge or thermistor, safely, and the checks to do afterwards. Use it after a failed heater, a broken thermistor wire, a permanent clog or an upgrade.
updated: 2026-12-03
sources:
  - title: E3D help centre (V6 assembly)
    url: https://e3d-online.zendesk.com/hc/en-us
  - title: Marlin, thermal runaway protection
    url: https://marlinfw.org/docs/configuration/configuration.html
licence: MIT
---

## Safety first
1. Switch the printer off and unplug it before you touch any wiring.
2. Let the hotend cool fully.
3. Take a photo of the wiring and how the hotend sits, before you take anything apart.

## Replace the parts
1. Remove the fan shroud and fans as your printer's manual shows.
2. Unplug the heater and thermistor wires at the board or at the toolhead connector.
3. Undo the hotend's mounting screws and take it off.
4. Fit the new hotend the same way round. Route the wires so nothing rubs on a moving part, and with some slack where the head moves.
5. Push the thermistor fully into its hole and clamp it. A loose thermistor reads too cold, and the heater then overheats the block.
6. Check the heater cartridge is clamped and matches your printer's voltage (12 V or 24 V) and power.
7. If the new hotend uses a different thermistor type, the printer's firmware must be set for it. That is a firmware change the person makes with the maker's tool; see `firmware-updates`.

## Check it before printing
1. Switch on. Check the hotend reads room temperature, about 20 °C. A reading far off, or one that jumps, means a bad thermistor or connection: switch off and check.
2. Heat to a moderate temperature (about 200 °C), watching. The person uses Heat in the Refab app; the Assistant can use `set_temperature`, within the caps.
3. If it heats slowly, overshoots or swings, run a PID tune: see `pid-tuning`.
4. Check for leaks after the first heat-up, and hot-tighten the nozzle (`nozzle-swap`).

## Record what changed
1. Tell the Assistant what you fitted. It records the hotend type, nozzle diameter and material with `update_printer_setup`.
2. It adds a logbook entry with `log_printer_event`, kind part replaced.
3. Level and set the first layer again: `z-offset-first-layer`.
