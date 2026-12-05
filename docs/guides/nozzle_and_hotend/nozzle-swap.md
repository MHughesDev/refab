---
title: Swap a nozzle (brass or hardened steel)
applies_to: [any]
topic: nozzle_and_hotend
summary: Change a worn, clogged or different-size nozzle, including the hot-tighten step that stops leaks, and what to record afterwards. Use it for a size change, a hardened nozzle for abrasive filament, or a worn nozzle.
updated: 2026-12-03
sources:
  - title: E3D help centre (V6 nozzle change and hot tightening)
    url: https://e3d-online.zendesk.com/hc/en-us
  - title: Prusa Knowledge Base, changing or replacing the nozzle
    url: https://help.prusa3d.com/
  - title: Bambu Lab Wiki, hotend and nozzle
    url: https://wiki.bambulab.com/en/home
licence: MIT
---

## Choose the nozzle
- **Brass:** best heat flow, for PLA, PETG, ABS, ASA, TPU and plain nylon. Wears fast with abrasive filament.
- **Hardened steel (or another wear-resistant nozzle):** needed for carbon-fibre or glass-filled filament and glow-in-the-dark filament. It conducts heat less well, so you may print 5 to 10 °C hotter.
- Check the thread and length match your hotend. An Ender 3 uses the common MK8 style; an E3D V6 style hotend uses V6 nozzles; Bambu and Prusa MK4 have their own nozzle parts.

## What you need
- The right wrench for the nozzle and one to hold the heater block, or the printer's own tools.
- Heat-resistant gloves.
- The printer's manual, for its own procedure. Printers with a quick-swap hotend (Bambu, Prusa MK4 and others) follow the maker's steps instead of the ones below.

## Remove the old nozzle
1. Unload the filament: on the printer's screen, or heat the nozzle and pull it out gently.
2. Heat the nozzle to about 230 to 250 °C, below the printer's cap. The person uses Heat in the Refab app or the printer's screen; the Assistant can use `set_temperature`, within the caps.
3. Hold the heater block still with one wrench. Never let the block twist: it bends the heat break and pulls the heater and thermistor wires.
4. Unscrew the nozzle with the other wrench. It is hot: put it on a heat-proof surface.

## Fit the new nozzle
1. With the hotend still hot, screw the new nozzle in by hand with a wrench until it just stops, then back it out a quarter turn.
2. Leave it to heat for a minute.
3. **Hot-tighten:** hold the block, and tighten the nozzle firmly but gently at printing temperature. Firm, not forced: a nozzle torn off its thread is a costly repair. This stops plastic leaking out round the thread.
4. Let the hotend cool, then switch it off.

## Check it
1. Load filament and extrude a little from the printer's screen. The person does this at the printer.
2. Re-check the first layer: a new nozzle may sit at a slightly different height. See `z-offset-first-layer`.

## Record what changed
Refab uses the nozzle size and material when slicing and when checking a print. Tell the Assistant what you fitted, for example "0.6 hardened steel".
1. The Assistant records the nozzle diameter and material with `update_printer_setup`.
2. It adds a logbook entry with `log_printer_event`, kind nozzle changed, so the nozzle hour counter restarts.
3. Change the slicer profile to the new nozzle size before the next print.
