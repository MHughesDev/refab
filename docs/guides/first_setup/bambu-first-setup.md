---
title: First set-up of a Bambu Lab printer
applies_to: [bambu]
topic: first_setup
summary: What the person does to prepare a Bambu Lab printer for Refab on the local network. Bambu printers come in a later Refab version; this guide covers the printer side.
updated: 2026-12-03
sources:
  - title: Bambu Lab Wiki
    url: https://wiki.bambulab.com/en/home
licence: MIT
---

## Unbox and run the printer's own set-up
1. Remove every transport screw and foam piece the quick-start guide names. A missed transport screw stops the bed or the toolhead from moving.
2. Switch the printer on and follow the set-up on its screen: language, Wi-Fi and the start-up calibration.
3. The start-up calibration levels the bed, measures vibration and checks the motors by itself. Keep the printer clear while it runs; the person starts it at the printer.

## Prepare it for the local network
1. Connect the printer to the same home network as the Refab PC.
2. On the printer's screen, find its network settings. LAN-only mode and its access code are there on most models.
3. Refab uses the local network only, never the maker's cloud. The person enters the access code in the Refab app; it is stored encrypted on the PC and never shown to the Assistant.

## Tell the Assistant about the set-up
1. Say which nozzle (size and material) and which build plate are fitted.
2. The Assistant records them with `update_printer_setup`, and you can undo each one.

## Next steps
1. Read `prusa-bambu-automatic-levelling` for what the person does around the automatic levelling.
2. Check the plate type in your slicer matches the plate on the printer.
