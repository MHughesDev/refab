# Hardware checklist: Ender 3 over USB

The `marlin_usb` driver (M1-03) is tested in CI against a fake Marlin device only (ADR-0020). This checklist is the check against a real printer: the owner runs it on their Ender 3 when the end-to-end slice is ready (M1-12), and sends back what each step asks for. M1-12 records the results at the end of this page.

What comes back is used twice: the real `M115` reply becomes a test fixture next to the ones written from the documentation, and the logs become recorded traces for the fake device, so CI tests what the real printer does.

## Safety first
Read this before every session. The printer heats to 250 °C and moves on its own.

- **Stay at the printer for every step.** Nothing in this checklist is run unattended, including the 20 mm cube.
- **Clear the bed** before any step that heats or moves: no tools, no clips, no previous print.
- **The first heat-up is supervised from start to finish.** Watch the hotend and bed reach temperature on the printer's own screen, and be ready to switch off.
- **Know where the power switch is** (on the power supply, next to the cable) and keep it reachable. Switching off is always allowed and always safe.
- Keep hands and cables out of the way of the moving bed and the print head.
- If anything looks or smells wrong (smoke, a burning smell, a temperature climbing past its target, grinding), switch the printer off at the power switch, then tell us.
- **After the cable is pulled (step 9), the printer keeps its heaters on.** Marlin has no "host is gone" switch-off. Turn them off on the printer (*Prepare → Cooldown*) or switch it off.
- Do every step that heats with PLA settings (hotend 200 °C, bed 60 °C), never higher.

## What you need
- The Ender 3 with its stock firmware, a microSD card **not** inserted (so nothing prints from the card by mistake), PLA loaded.
- A USB cable that carries data (a phone-charging-only cable will not show a port).
- The Windows PC with Refab installed, the Android app paired, and the Ender 3 added: follow [Installing Refab for the hardware test](hardware-test-install.md) first.
- The **CH340 driver** on Windows, if the port does not appear on its own (most Ender 3 boards use a CH340 USB serial chip).
- For step 2 only: a serial terminal (for example the Arduino IDE's Serial Monitor, or PuTTY), used to send two read-only commands.
- A 20 mm calibration cube sliced **by you** in your usual slicer with its Ender 3 PLA profile (the cube in the driver's tests is synthetic test data, not for printing).
- A stopwatch (a phone is fine).

## Steps

Each step says what to do, what should happen, and what to send back. If a step does not go as expected, stop there, make the printer safe, and send back what you saw.

### 1. Connect the cable
**Do:** Plug the printer into the PC by USB and switch the printer on. Open Windows *Device Manager → Ports (COM & LPT)*.

**Expected:** a port such as *USB-SERIAL CH340 (COM3)* appears when the cable goes in and disappears when it comes out.

**Send back:** the port name (COM number) and the device name shown.

### 2. Capture the M115 reply
**Do:** Close the Refab bridge (right-click the tray icon, *Quit*) so the port is free. Open the serial terminal on the printer's COM port at **115200** baud, line ending *newline* (LF). The printer restarts when the port opens: wait for its start-up text to stop. Type `M115` and send it. Then type `M105` and send it. **Send nothing else.** Close the terminal.

**Expected:** after `M115`, a line starting `FIRMWARE_NAME:Marlin`, then lines starting `Cap:`, then `ok`. After `M105`, a line like `ok T:21.3 /0.0 B:21.0 /0.0 @:0 B@:0`.

**Send back:** everything the terminal shows, from the start-up text to the `M105` reply, as plain text (copy and paste, not a screenshot). It contains no secrets. Note especially `Cap:EMERGENCY_PARSER`, `Cap:AUTOREPORT_TEMP` and `Cap:HOST_ACTION_COMMANDS`.

### 3. Connect in Refab and read temperatures
**Do:** Start the bridge again and add the printer on that COM port at 115200 baud. Leave it idle for one minute.

**Expected:** the printer connects within about 5 seconds and shows as *Idle*; the firmware shown matches step 2; hotend and bed temperatures appear and update about every 2 seconds, at room temperature.

**Send back:** how long connecting took, the firmware and capabilities shown, and the bridge log from the moment you added the printer to one minute later.

### 4. Heat and home (supervised)
**Do:** With the bed clear, set the bed to 50 °C from the app. Watch it on the printer's screen. When it is reached, set it to 0. Then use *Home* in the app.

**Expected:** the target appears on the printer's screen within a second or two; the reported temperature climbs and settles; setting 0 turns the heater off. Homing moves X, Y and Z to their end stops and the app shows no error while it runs (the printer sends `busy` keepalives during long moves).

**Send back:** anything that did not match, and the bridge log of this step.

### 5. Print a 20 mm cube (supervised first heat-up)
**Do:** Upload your sliced cube and start it from the app. Watch the whole heat-up and the first layer. Stay for the rest of the print.

**Expected:** the state goes *Printing*, then *Finishing*, then *Idle* with the job finished; progress rises from 0 to 100 % and never goes back; the layer number follows the print; no errors. The cube looks like it does when you print from the SD card.

**Send back:** the total print time, a photo of the cube, the bridge log of the whole print (it may be long: attach it as a file), and whether the log shows any `Resend` or timeout lines.

### 6. Pause and resume
**Do:** Start the cube again. At about 20 %, pause from the app and start the stopwatch. Wait one minute, then resume.

**Expected:** the head stops within a few seconds (the printer finishes the few moves it already holds); it stays where it stopped and stays hot (it does not park). After resume, the print carries on from the same place. A small blob where it paused is normal.

**Send back:** how many seconds the head kept moving after you paused, and a photo of the spot where it paused.

### 7. Cancel
**Do:** Start the cube again. At about 10 %, cancel from the app and start the stopwatch.

**Expected:** the head stops within a few seconds and the printer shows as *Idle*; the job is not reported as finished. What happens to the heaters next is the after-print setting (cool down and motors off by default, `docs/specs/safety-policy.md`).

**Send back:** how many seconds until the head stopped, and what the heaters did.

### 8. Emergency stop
**8a. Cold, while moving.** **Do:** With the printer cold and the bed clear, start *Home* from the app and, while the head is moving, press *Stop Ender 3* in the app (the red Stop in the header, or in the printer's sheet). Start the stopwatch at the press.

**Expected:** the printer stops and its screen says it is halted or stopped. On firmware without the emergency parser (`Cap:EMERGENCY_PARSER:0`, likely on stock Marlin 1.1.x) the printer first finishes the command it is running (the homing), then halts: that delay is what we want to measure. The app shows the printer stopped and does not offer to print.

**Then:** reconnect the printer from the app. **Expected:** the printer restarts (the USB reconnect resets the board), shows *Idle*, and works again without switching it off.

**8b. During a print.** **Do:** Start the cube, and during the first layer press *Stop Ender 3* (the red Stop in the header).

**Expected:** as in 8a, and the hotend and bed heaters switch off (the screen shows the targets at 0 and the temperatures falling).

**Send back:** for 8a and 8b, the seconds from the press until the printer stopped, the printer's screen message, whether the heaters went off, and whether reconnecting from the app worked without a power cycle.

### 9. Pull the cable mid-print
**Do:** Start the cube. During the second or third layer, pull the USB cable out at the PC end. **Then turn the heaters off on the printer** (*Prepare → Cooldown*), because the printer keeps them on.

**Expected:** within a second or two the app shows the printer as disconnected (an error, not finished). The head stops after the moves it already held. Nothing restarts by itself.

**Then:** plug the cable back in and reconnect the printer from the app. **Expected:** it shows *Idle*; the old print is **not** resumed or restarted by itself; the job shows as paused by a fault (interrupted) or failed, and only you can resume or reprint it (`docs/specs/job-lifecycle.md`, `docs/specs/safety-policy.md` rule 8).

**Send back:** how long the app took to show the disconnect, what the printer did after the cable came out, and the bridge log from just before the pull to after the reconnect.

## Results
Filled in by M1-12 with the date, the firmware version, and for each step: passed, failed (with what was seen), or not run (with why).

| Step | Result | Notes |
|---|---|---|
| 1. Connect the cable | not run yet | |
| 2. Capture the M115 reply | not run yet | |
| 3. Connect in Refab and read temperatures | not run yet | |
| 4. Heat and home | not run yet | |
| 5. Print a 20 mm cube | not run yet | |
| 6. Pause and resume | not run yet | |
| 7. Cancel | not run yet | |
| 8. Emergency stop | not run yet | |
| 9. Pull the cable mid-print | not run yet | |
