# Getting help and reporting a bug

Refab has no support desk and no account. Help happens in the open, on the project's GitHub repository (github.com/MHughesDev/refab).

## Before you report
- **A printer is doing something unsafe right now?** Press `Stop` on the printer, or `Stop everything` in the Refab window or the tray menu. Then report.
- Look at the window's Home › This PC: it says whether the server, the bridge, the firewall rules and phone access are working, with `Fix` where Refab can fix it.
- Check that you have the latest version: Settings › Updates › `Check now`.

## How to report a bug
1. On the PC, open Refab, go to **Settings › About** and press **`Save diagnostics…`**. Choose where to save the file (`refab-diagnostics-<date>.json`).
2. Open the file and read it if you like: it is plain text (JSON).
3. Open a new issue on GitHub (**Issues › New issue**). Say what you did, what you expected, and what happened instead, with the time it happened. Name your printer's make and model.
4. Attach the diagnostics file to the issue.

Do not paste API keys, access codes, agent tokens or the pairing QR code into an issue. The diagnostics file never holds them.

## What the diagnostics file holds
- Refab's version and Windows' version.
- The PC's scan tier, its graphics card and the scan engine's version.
- Whether Refab's Windows Firewall rules are in place.
- The state of the Refab server and the bridge.
- For each printer, as `printer 1`, `printer 2` and so on: its driver (for example `marlin_usb` or `moonraker`), whether it is connected by USB or the network, its state and its firmware.
- The latest 200 activity log entries: when, what kind of action (`job.approved`, `printer.scan`, …), whether a person, an agent, the bridge or Refab did it, and how it ended.
- The settings for the PC and each printer, and which AI model provider and model the Assistant uses.
- The last lines of the server's, the bridge's and the Refab app's logs.

## What Refab takes out
Before the file is written, Refab removes these wherever it finds them (the activity entries and the settings never carry them at all):
- API keys, printer access codes, agent tokens, phone and tray credentials, the pairing QR code, passwords;
- the names you gave printers, phones, agents and projects, file names, notes and anything you typed, the Assistant chat, photos and models;
- IP addresses and network host names;
- email addresses;
- your Windows user name and the PC's name. A path such as `C:\Users\you\AppData\Local\Refab Data` is written `%LOCALAPPDATA%\Refab Data`.

The file is written only when you press `Save diagnostics…`, only where you choose, and Refab sends it nowhere. It can only be made in the Refab window on the PC: not from the phone, and never by an agent or the Refab Assistant. How it is made: `docs/specs/desktop-app.md`, "Save diagnostics".

## Security problems
If you find a way around Refab's safety rules (a print that starts without approval, a heater above its limit, a secret in a log or a file), report it privately through the repository's **Security › Report a vulnerability** where it is offered; otherwise open an issue with the label `safety` that says what kind of problem it is, without the secret itself or the steps to repeat it. The release checklist does not publish a version while a `safety` issue is open.
