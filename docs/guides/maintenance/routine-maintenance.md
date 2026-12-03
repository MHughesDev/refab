---
title: Routine maintenance and reminders
applies_to: [any]
topic: maintenance
summary: Regular checks that keep a printer printing well (belts, eccentric nuts, rods and rails, nozzle wear, cleaning, lubrication) and the reminders Refab can keep for them. Use it every few weeks, or when print quality slowly gets worse.
updated: 2026-12-03
sources:
  - title: Prusa Knowledge Base, regular printer maintenance
    url: https://help.prusa3d.com/
  - title: Bambu Lab Wiki, maintenance
    url: https://wiki.bambulab.com/en/home
  - title: Ellis' Print Tuning Guide
    url: https://ellis3dp.com/Print-Tuning-Guide/
licence: MIT
---

## Every few prints
1. Clean the bed surface (`bed-surfaces`).
2. Look at the nozzle tip for plastic build-up. Clean it while warm with a brass brush.
3. Clear plastic scraps from the bed area and the build plate's underside.

## Every month, or every 100 to 200 print hours
Do these with the printer switched off and cold.
1. **Belts:** press each belt in the middle. Firm, not floppy. Check for fraying or missing teeth.
2. **Eccentric nuts (wheel printers like the Ender 3):** hold the frame and try to wobble the bed and the head. If they wobble, turn the eccentric nut until the wheels just grip the rail, so the wheel turns with the part but you cannot spin it with a finger.
3. **Wheels:** look for flat spots or black dust; replace worn wheels.
4. **Rods and rails:** wipe them clean. Oil linear rails and rods lightly with a light machine oil; grease lead screws lightly. Follow the maker's lubricant advice for your printer.
5. **Screws:** check frame screws are tight.
6. **Fans:** blow dust out of the hotend fan, part fan and board fan. Check each spins freely.
7. **Extruder gear:** brush plastic dust from the teeth.
8. **Wiring:** look for worn insulation where cables bend.

## Nozzle wear
- A brass nozzle wears slowly with plain filament and fast with abrasive filament. Signs: worse detail, under-extrusion, a wider opening.
- Replace it after a few hundred hours, or sooner with abrasive filament. See `nozzle-swap`.

## Reminders Refab can keep
Refab counts prints since levelling and hours on the nozzle, from the logbook.
1. The person can set how often to relevel and when to remind about the nozzle; the Assistant can change these reminders too, with `update_printer_setup`.
2. The Assistant reads the counters and the reminders that are due with `get_printer_log`.
3. When you do the work, tell the Assistant. It adds a logbook entry with `log_printer_event` (kind maintenance, levelled, cleaned or nozzle changed), which resets the matching counter.
