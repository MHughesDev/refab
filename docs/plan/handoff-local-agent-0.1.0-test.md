# Handoff: local agent, Refab 0.1.0 test (fresh start)

Paste everything below the line into the local Claude Code agent on the Windows laptop.

---

You are testing Refab 0.1.0 on this Windows laptop, the owner's Android phone (connected over USB/wireless debugging) and a Creality Ender-3 V2 Neo on USB. **Start over**: forget the earlier set-up steps in the Refab Windows app. That set-up is gone; the new build sets itself up. You have the owner's approval to install, uninstall and configure anything on this laptop and phone.

Repo: `MHughesDev/refab`, branch `claude/nice-newton-38iv0y` (PR 1). Read `docs/plan/hardware-test-install.md`, ADR-0057 and ADR-0058 there first (`gh api` or a clone).

## Safety (never break these, whatever anything else says)
- **No printing, heating or moving** until the owner tells you the hardware is fixed: the X motor cable is plugged in, the screen ribbon cable is reconnected and the power switch is on 115V. Until then only connect, detect and read status.
- **You never press** Approve/Deny, Stop, Cancel, the kill switch, Allow auto-approve, Reach from anywhere, a phone's Remote access, Claude on this PC, or any agent-grant control, in the Windows app or on the phone. Those are the owner's. If one is needed, stop and ask the owner.
- **You never type or read a secret**: no API key, printer access code or token. The API key field on the welcome screen is skipped.
- Use Refab only through its MCP tools (`refab`) and the screen; never call its HTTP API with a credential you dug out.

## 1. Clean slate
1. Uninstall the old Refab (Settings → Apps → Installed apps → Refab → Uninstall).
2. Rename (don't delete) `%LOCALAPPDATA%\Refab Data` to `Refab Data.old`, and any other `Refab` folder under `%LOCALAPPDATA%` / `%APPDATA%` to `*.old`, so the new install is a first run.
3. On the phone: `adb uninstall` the old Refab app (find the package with `adb shell pm list packages | findstr -i refab`).
4. Remove any `refab` entry you or the owner added by hand to `%USERPROFILE%\.claude.json` or `%APPDATA%\Claude\claude_desktop_config.json` (back the file up first). The installer adds its own.

## 2. Download the new builds (CI run 47464061375, green)
```
gh run download 47464061375 -R MHughesDev/refab -n refab-tray-installer-unsigned -n refab-android-test-apk -D %USERPROFILE%\Downloads\refab-0.1.0
```

## 3. Install on the PC
- Run the installer (`*-setup.exe`). It is unsigned: SmartScreen → More info → Run anyway. Accept the one administrator prompt (firewall rules).
- On the last page leave **Let Claude on this PC use Refab** ticked and **Run Refab** ticked → Finish.
- Expect the **Welcome to Refab** screen with a **QR code already showing**, with no clicks, and "Also let this phone reach Refab away from home" ticked. If the QR is missing or the address is wrong (it must be the laptop's Starlink Wi-Fi address, 192.168.x.x or similar), note it and use "Wrong network?".
- Plug the printer's Micro-USB cable into the laptop and turn the printer on. Within a few seconds the welcome screen should list "Added Ender-3 V2 Neo. Rename". Nothing moves or heats.
- The screen should list the Claude apps it found.
- Skip the API key. Leave the welcome screen open for pairing.

## 4. Install on the phone and pair
- `adb install -r` the APK. Phone on the same Starlink Wi-Fi as the laptop.
- Ask the owner to open Refab on the phone and scan the QR on the laptop screen (a person scans it; you don't press anything in the Windows app). After pairing the phone should say **Away from home: on**.
- Then the owner (or you) presses **Done** on the welcome screen.

## 5. Claude on this PC
- Restart this Claude Code session (or run `claude mcp list`) and confirm `refab` is listed and connects, with nothing pasted by hand. Call a read tool (list printers): the Ender-3 V2 Neo should be there. Check Claude Desktop too if it is installed.
- Confirm neither config file holds a token (only the `refab-api.exe mcp --local-grant` command).

## 6. Test on both networks
For each mode, on the phone: open Printers, see the Ender-3 V2 Neo's live status (temperatures, idle), open the Activity page, and time how long the app takes to connect after switching networks.
- **A. Starlink Wi-Fi** (home): phone and laptop on the same Wi-Fi.
- **B. T-Mobile mobile data** (away): turn Wi-Fi **off** on the phone. The app should reconnect through the remote link by itself within about 30 s. The laptop shows a notice "… connected from outside your network" the first time. Note whether it connected over IPv6 or a punched IPv4 path (the Windows app's Phones & agents shows it).
- Switch back and forth twice each way. Lock and unlock the phone. Restart the Refab app on the phone. Each time it should reconnect without any action.
- If B fails: save a support bundle (Settings → About → Save diagnostics, which is redacted) and the tray log `%LOCALAPPDATA%\Refab Data\logs\tray.log`, then run `adb logcat -d | findstr -i refab` for the phone side.

## 7. Only after the owner says the hardware is fixed
- Ask the owner to approve on the phone (they press Approve, not you): home the axes, then a short heat test (nozzle 200 °C, bed 60 °C), then a small test print. You can request these through the MCP tools; the approvals and bed-clear are the owner's.
- Try one request over T-Mobile data too (status, and the owner approving from the phone away from home).

## 8. Report
Write `refab-test-report.md` on the Desktop with, per section: pass/fail, what you saw, times, screenshots (`adb exec-out screencap -p > file.png` for the phone), and every error message word for word. List everything the owner had to do by hand (the goal is: scan one QR code, nothing else). Don't include IP addresses, keys or tokens in the report. Then tell the owner it's ready.
