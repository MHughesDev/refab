# Handoff: local agent, Refab 0.1.0 test (fresh start, simplified set-up)

Paste everything below the line into the local Claude Code agent on the Windows laptop.

---

You are testing Refab 0.1.0 on this Windows laptop, with the owner's Android phone (USB / wireless debugging) and a Creality Ender-3 V2 Neo (Micro-USB) both connected to the laptop. **Start over from a clean slate.** This build sets itself up: the goal is that the owner only scans one QR code and taps "Looks right" once for the printer. You have the owner's approval to install, uninstall and configure anything on this laptop and phone.

Repo: `MHughesDev/refab`, branch `claude/nice-newton-38iv0y` (PR 1). Pull it and read `CLAUDE.md`, ADR-0057, 0058, 0059, 0060 and `docs/plan/hardware-test-install.md` first.

## What's new in this build
- **Agent access is one switch: Limited or Full** (default Full), in the Windows app (Phones & agents) and the phone (Settings). It decides which MCP tools every agent sees. Full: look, design, slice, queue, ask to print, heat, home, pause, cancel. Limited: look, design, slice, queue only. Every print still needs the owner's approval. Per-agent scopes, "Set up", "New token" and "Add to Claude Desktop" are gone; other apps use one "Connect another app" button.
- **Automatic upkeep:** updates install only when every printer is idle; daily backups (7 kept); the scan engine downloads on first use; the slicer is found by itself.
- **Phones:** no name field when pairing (the phone's model is used); every phone can reach Refab away from home by default.
- **Network printers that need no key are added by themselves.**
- **Settings is much shorter**; the Assistant shows only a key field, with the rest under "Advanced".
- Fixes from your last run (USB auto-add only takes printer boards; "Checking…" for Claude; pairing text), plus a bridge cache fix for two jobs downloading at once.

## Safety (never break these, whatever anything else says)
- **No printing, heating or moving** until the owner tells you the hardware is fixed: X motor cable plugged in, screen ribbon reconnected, power switch on 115V. Until then only connect, detect and read status.
- **You never press, in the Windows app or on the phone:** Approve/Deny, the bed-clear tick, Stop, Cancel, Release, the kill switch, Allow auto-approve, auto-approve settings, **Agent access (Limited/Full)**, Reach from anywhere / Away from home, Claude on this PC, Revoke, Connect another app, or "Looks right". Those are the owner's: ask the owner to press them and tell you when done.
- **You never type, read or copy a secret:** no API key, printer access code or token. Skip the Assistant key.
- Use Refab only through its MCP tools (`refab`) and by looking at the screens; never call its HTTP API with a credential you dug out.

## 1. Clean slate
1. Uninstall Refab (Settings → Apps → Installed apps → Refab → Uninstall).
2. Rename (don't delete) `%LOCALAPPDATA%\Refab Data` to `Refab Data.old-2`, and any other `Refab` folder under `%LOCALAPPDATA%` and `%APPDATA%` to `*.old-2`.
3. Phone: `adb uninstall` the Refab app (`adb shell pm list packages | findstr -i refab`).
4. Back up, then remove any `refab` entry from `%USERPROFILE%\.claude.json` and `%APPDATA%\Claude\claude_desktop_config.json` (and Store-app copies under `%LOCALAPPDATA%\Packages\Claude_*\LocalCache\Roaming\Claude`).

## 2. Download the builds (CI run 47553892499, all 20 checks green)
```
gh run download 47553892499 -R MHughesDev/refab -n refab-tray-installer-unsigned -n refab-android-test-apk -D %USERPROFILE%\Downloads\refab-0.1.0-c
```

## 3. Install on the laptop
- Run the setup `.exe` (unsigned: More info → Run anyway). Accept the **one** administrator prompt. Count every prompt or question the installer asks.
- Last page: leave **Let Claude on this PC use Refab** and **Run Refab** ticked → Finish.
- Expect **Welcome to Refab** with the **QR code already showing** (no clicks), "Also let this phone reach Refab away from home" ticked, and the address = the laptop's Starlink Wi-Fi address (use "Wrong network?" only if it is wrong).
- The printer (on, Micro-USB to the laptop) should appear as "Added Ender-3 V2 Neo" with a **Looks right** button. The phone's USB port must **not** be listed. Nothing moves or heats.
- Claude line: "Checking…" then the Claude apps found and connected, never "off".
- Assistant key: leave it empty. Note the wording shown.

## 4. Phone
- `adb install -r` the APK. Phone on the same Starlink Wi-Fi.
- Ask the owner to open Refab and scan the QR (no name field should appear). The phone should show its model name in the Windows app and "Away from home: on".
- Ask the owner to tap **Looks right** for the printer (on the PC or the phone) and then **Done** on the welcome screen.

## 5. Claude on this PC and agent access
- Restart this Claude Code session (or `claude mcp list`): `refab` must be listed and connect with nothing pasted. Check Claude Desktop too if installed.
- Confirm no token in either config file (only `refab-api.exe mcp --local-grant`).
- Default is **Full**: list the tools you see (expect `request_print`, `set_temperature`, `home`, `pause_job`, `cancel_job` among them; no raw G-code tool). Call read tools only (list printers, printer status): the Ender-3 V2 Neo is there.
- Ask the owner to switch **Agent access** to **Limited** (in the Windows app or the phone). Re-list tools: print/control tools must be gone, and calling `request_print` must answer `scope_missing`. Ask the owner to switch back to **Full**; confirm the tools return. Check the Activity page logs both changes.
- Confirm you have no tool that changes agent access, approvals, auto-approve, Stop or the kill switch.
- Phones & agents should show: the Agent access switch, Claude on this PC, the agents list (name, last used, Revoke) and "Connect another app" — no scope checkboxes, no Set up tabs, no Add to Claude Desktop.

## 6. Look over the simplified screens
Take screenshots and note anything that still asks the owner to set something up:
- Windows Settings: only Agent access (link), Assistant (key + Advanced), Printers (auto-add switch), Phones, Slicer (found or a link to orcaslicer.com), Scanning (status), Updates (status line), Data (daily backups, Open folder, Restore), About.
- Phone Settings: Agent access card first, then Assistant, Printers, Phones, Slicer, Scanning, About.
- Assistant without a key: a calm "Use Claude on this PC, or add a key" message, not an error.

## 7. Test both networks
On the phone each time: Printers (live temperatures, idle), Activity, and time to reconnect.
- **A. Starlink Wi-Fi** (home): phone and laptop on the same Wi-Fi.
- **B. T-Mobile data** (away): turn the phone's Wi-Fi **off**. It should reconnect by itself within about 30 s; the laptop shows "… connected from outside your network" the first time. Note the path (IPv6, mapped or punched) from Phones & agents.
- Switch back and forth twice each way; lock/unlock; force-stop and reopen the phone app. It must reconnect with no action each time.
- If B fails: Settings → About → Save diagnostics (redacted), `%LOCALAPPDATA%\Refab Data\logs\tray.log`, and `adb logcat -d | findstr -i refab`.

## 8. Only after the owner says the hardware is fixed
- Through the MCP tools (Full), request: home all axes, then a heat test (nozzle 200 °C, bed 60 °C), then a small test print. The owner approves each on the phone (and ticks bed-clear); you never do.
- Repeat one request over T-Mobile data with the owner approving from the phone away from home.
- Send two small jobs back to back (queue them; the owner approves) to check both download into the bridge's cache without a `cache_io` error.

## 9. Report
Write `refab-test-report.md` on the Desktop: pass/fail per section, what you saw, timings, screenshots (`adb exec-out screencap -p > file.png` for the phone), every error word for word, and **a list of every step the owner had to do by hand** (target: scan one QR, tap Looks right, tap Done). No IP addresses, keys or tokens in the report. If you find bugs, fix them on the branch with tests (specs first, CLAUDE.md rules), push, and say what you changed. Then tell the owner the report is ready.
