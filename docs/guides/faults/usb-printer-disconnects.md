---
title: A USB printer that disconnects
applies_to: [marlin, creality-ender-3, prusa]
topic: faults
summary: Step-by-step checks when a printer connected by USB drops off Refab, during a print or while idle. Use it when the printer shows offline, a print stops partway, or Windows makes the USB disconnect sound.
updated: 2026-12-03
sources:
  - title: Microsoft, USB selective suspend
    url: https://learn.microsoft.com/en-us/windows-hardware/drivers/usbcon/usb-selective-suspend
  - title: Marlin firmware documentation
    url: https://marlinfw.org/docs/basics/introduction.html
licence: MIT
---

## What happens in Refab
When the USB link drops during a print, the print stops and Refab reports a fault. Refab never resends old commands after reconnecting. Resuming after a fault always needs a person.

## Check, in this order
1. **Cable:** use a short, good USB cable that carries data. Try another one. Avoid long extension cables and unpowered hubs.
2. **Port:** plug into a port on the back of the PC (on the main board), not a front port or a hub.
3. **Power:** check the printer's own power is steady. A printer that browns out when the bed heats resets its board.
4. **PC sleep:** the PC must stay awake while printing. Refab keeps the PC awake while a printer works, but Windows power plans can still put USB ports to sleep. In Windows power settings, turn off USB selective suspend for the plan in use.
5. **Electrical noise:** keep the USB cable away from motor and heater wires. A cable with a ferrite bead helps.
6. **Board powered by USB:** some boards draw a little power from the USB cable. If the screen stays lit with the printer switched off, the board is fed by the PC. Cover the 5 V pin of the cable with a small piece of tape, or use a cable that blocks 5 V. Do this only if you are comfortable doing it.
7. **Another program:** only one program can use the port. Close slicers or terminal programs that may have opened it.

## After a drop during a print
1. Look at the print. Usually it cannot be resumed cleanly. Cancel the job in the Refab app.
2. Clear the bed. The next start needs the person's bed-clear confirmation.

## Record it
1. Tell the Assistant what you changed. It adds a logbook entry with `log_printer_event`, kind problem.
