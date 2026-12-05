# Installing Refab for the hardware test

These are the steps to set up the test builds on your Windows PC and Android phone before you run [the Ender 3 hardware checklist](hardware-checklist-ender3.md). Allow about 15 minutes. Read the checklist's **Safety first** section before you start. Nothing in this guide heats or moves the printer.

The builds are test builds:
- The Windows installer is **not signed** yet (signing is M4), so Windows warns about it.
- The Android app is installed from a file, not from Google Play. A CI build is signed with a test key; a draft release's APK is signed with Refab's app-signing key once the owner has set it. The two cannot update each other: uninstall one before installing the other.

## What you need
- The Windows 10 or 11 PC that will stay next to the printer. Its Wi-Fi or Ethernet network must be set to **Private**: *Settings → Network & internet → (your network) → Network profile type → Private network*.
- The Android phone, on the **same network** as the PC.
- Your Anthropic API key (Claude Console, owner-setup item 1). You type it once into Refab. Never paste it into a chat, an issue or a document.
- The Ender 3, switched off for now, with its USB cable, and no microSD card inserted.

## 1. Download the two test builds
Take them from a draft release if there is one, otherwise from a CI run.

**From a draft release** (once the owner has tagged a version; you need write access to the repository, as drafts are visible only to collaborators):
1. Open the repository's **Releases** page. Drafts are marked **Draft**; open the newest, **Refab X.Y.Z**.
2. Download `Refab_X.Y.Z_x64-setup.exe` and `Refab_X.Y.Z.apk`. Read the notes at the bottom of the draft: if they say **Incomplete**, the APK is the test build signed with the debug key, as below.
3. Optional: download `SHA256SUMS` too and check the files (`sha256sum -c SHA256SUMS`, or `Get-FileHash` in PowerShell).

**From a CI run:**
1. Open the pull request [MHughesDev/refab#1](https://github.com/MHughesDev/refab/pull/1), then the **Checks** tab. Open the latest **CI** run that finished green.
2. At the bottom of the run's summary page, under **Artifacts**, download:
   - `refab-tray-installer-unsigned`: a zip holding `Refab_…_x64-setup.exe`;
   - `refab-android-test-apk`: a zip holding `app-release.apk`.

   You must be signed in to GitHub. Artifacts are kept for 14 days.
3. Unzip both.

Do not use the artifacts of a **Release** workflow *dry run*: they are signed with throwaway keys, so a later build signed with the real key cannot update them.

## 2. Install Refab on the PC
1. Run `Refab_…_x64-setup.exe`.
2. Windows SmartScreen says *"Windows protected your PC"* because the installer is not signed yet. Choose **More info**, then **Run anyway**. Only do this for the file you downloaded from the draft release or the CI run above.
3. Finish the installer. Refab starts, opens its window the first time, and its icon appears in the system tray, by the clock. The window has the pages on the left (**Home**, **Printers**, **Jobs**, … **Settings**; **Ctrl+1** to **Ctrl+8** go to them) and red **Stop everything** at the bottom left.
   - The installer's last page has **Let Claude on this PC use Refab (Claude Code and Claude Desktop)**, ticked. Leave it ticked to have Claude connected automatically: Refab makes the grant **Claude on this PC** (view, design, prepare, ask to print; every print still waits for your OK) and adds itself to Claude Code's and Claude Desktop's settings, with no token to copy. Restart Claude Desktop if it was open. **Phones & agents → Claude on this PC** shows what was connected and has the switch to turn it off.
   - Closing the window keeps Refab running in the tray, so printers stay watched; click the tray icon to open it again. To quit, right-click the icon and choose **Quit Refab**. While a printer is printing or heating, Refab asks first.

What the installer puts in Refab's install folder (the folder it showed; it installs for your user only):
- `refab-bridge.exe`, the tray app and the bridge;
- `refab-api.exe`, the local server the tray starts;
- `workers\`, the Photos → CAD workers: their own Python runtime (`workers\python\`, the Windows embeddable Python 3.13 with the `refab_workers` code and its pinned libraries) and `workers\licences-native.md`, the licence of every native file in it. Nothing in it runs until a design task starts one, and this hardware test does not use it. The CAD kernel and the optional photogrammetry engine pack are not in this build yet.

## 3. The welcome screen on the PC
When the window first opens it shows **Welcome to Refab**: one screen, nothing on it required (W-09). You can open it again later with **Set up** on **Home**.
1. **Phone:** a QR code is already on screen. Phone access turned itself on, on the network address your PC uses for the internet (usually `192.168.…` or `10.…`). If your phone's Wi-Fi is another network, choose **Wrong network?** and pick the right address. If the screen says the PC is not on a private network, connect it to your home Wi-Fi or router first.
   - The installer already added Refab's Windows Firewall rules (phones on Private networks only, and the remote link's port), so Windows should not ask about the firewall. If a rule is missing, Home → This PC says so: choose **Fix** and answer **Yes** to Windows' administrator prompt (or run the installer again). Make sure Windows calls your home network **Private**, not Public.
   - The code expires after a few minutes; a fresh one appears by itself.
2. **Away from home:** **Also let this phone reach Refab away from home** is ticked. Leave it ticked to test the remote link: the phone you pair next can then reach the PC from mobile data too, with no second step and no administrator prompt. Untick it to keep the phone on your local network only (the code is replaced).
3. **Printers:** the list fills in by itself (step 5).
4. **Claude on this PC:** says which Claude apps were found and connected.
5. **API key (optional):** paste your Anthropic key into **Anthropic API key** and choose **Save key**, or **Skip**. Refab keeps the key encrypted on this PC (Windows DPAPI). It never shows the key again, never logs it, and never sends it anywhere except to Anthropic when the Assistant answers you. You can also enter it later in **Settings → Assistant**, or from the phone, in its Settings. Saving the key checks it at once and says **Works** (or why not).
6. Keep the screen open for the next steps; choose **Done** at the end.

## 4. Install the app on the phone and pair
1. Copy the APK (`app-release.apk` or `Refab_X.Y.Z.apk`) to the phone (USB, or a cloud drive you already use) and open it.
2. Android asks to allow installs from that app (Files, Drive or the browser). Allow it for this install, then install **Refab**. You can turn the permission off again afterwards.
3. Open Refab and allow the camera. The camera is used only to scan the code. There is no name to type: the phone sends its model (for example **Pixel 8**), and you can rename it later in the Refab window under **Phones & agents**.
4. Scan the QR code shown on the welcome screen. The phone pairs and opens the chat (with **Away from home: on** under it when the tick was on): a one-line header on top (**☰** for the menu, one chip per printer, and red **Stop** once there is a printer), **What shall we make?** with three suggestions, and the message box at the bottom. The app follows the phone's light or dark setting.
5. Check the Refab window: under **Phones & agents → Phones**, your phone is listed by its model (with **Away from home** on in its row, and **Reach from anywhere** on, when the tick was on). The code under **Phones & agents** has the same tick, on by default, for any further phone.

## 5. Add the Ender 3
1. Plug the printer into the PC by USB and switch it on.
   - If no port appears in *Device Manager → Ports (COM & LPT)*, install the CH340 driver (hardware checklist, "What you need").
2. Within a few seconds the welcome screen lists it as **Added Ender 3.** (the model its firmware reports; at first it may show the USB port's name) with **Rename**. Refab added it by itself, read-only: it asked the printer what it is and nothing moved or heated. Choose **Rename** if you want another name. (Turn this off in **Settings → Printers → Add printers when they are found**. A network printer that needs no key, such as a Klipper printer whose Moonraker has no API key, is added the same way; its row then shows **Looks right**: check its hottest nozzle and bed and press it, as until then Refab will not heat or print on it.)
3. To check what Refab read, open **Printers → Ender 3** in the window, or on the phone tap the **Ender 3** chip in the header.
4. On the printer's page, check **This printer**: **Bed size** 220 × 220 × 250 mm, **Nozzle** 0.4 mm and **Hottest allowed** Nozzle 260° · Bed 110° are marked **Usual for this model** (from the Creality Ender 3 profile); **Bed levelling** is marked **From printer**. If something is wrong (for example you fitted a 0.6 mm nozzle), choose **Change** (on the PC, **Edit**), correct it in the form (the value you change is marked **Set by you**) and tap **Save**. The 260 °C and 110 °C are the Ender 3's own maximums; you can lower them under **☰ → Settings** (**Safety limits**), and the hardware checklist never goes above 200 °C and 60 °C. 
5. Within a few seconds the header shows an **Ender 3** chip with a green dot and **Ready**. The printer's page (also a tap on the chip) has **Back**, its name and a red **Stop** on top; then its status, two big **Nozzle** and **Bed** tiles (for example **24°** and **Off**), **Heat and home** (the heater fields and **Home all**), **Up next** (**Nothing queued**), **This printer** (each value with **From printer**, **Usual for this model** or **Set by you**, and **Change**), **Before each print** and **Ask about this printer**. Do not tap Home all or set a heater now.
6. On the page, tap **Before each print** (it reads **Always ask me**) and check that the **Approval** card says **Always ask me**. Every print waits for your approval on the phone. The same cards are under **☰ → Settings**, by printer name. Choose **Back** to return.

With the automatic adding turned off, add it by hand: in the Refab window, **Printers → Add printer** finds it, you pick it, name it and choose **Add printer**; **Is this right?** shows what Refab read with **Creality Ender 3 (stock firmware)** ticked, and **Looks right** opens the printer's page (its temperatures, controls, **This printer**, **Safety** and **Connection**). Home then shows it as a card. You can also do all of this by asking the Assistant in the chat (for example "add my Ender 3 on USB"); it shows the same cards for you to tap.

## 6. You are ready
Where things are on the phone:
- **Stop** (red, top right) stops the one printer that is printing or heating in one tap, and says what stopped (**Ender 3 stopped**). With more than one, or none, it opens a sheet from the bottom with **Stop** for each printer and **Stop everything**. Each printer's page has its own Stop too.
- **☰** opens the menu: **Printers**, **Jobs** and **Settings** (the model API key, each printer's settings, and the open-source licences at the bottom), and **Stop everything** (the kill switch) at the bottom. **Back**, or Android's back gesture, returns to the chat.
- While the kill switch is on, the header shows **Kill switch on** in place of Stop; tap it and choose **Release kill switch** to turn things back on.
- A print waiting for you shows its approval card (**Needs your OK**) just above the message box, with **Not now** and **Approve**. With more than one, **+1 more waiting** opens the others under **☰ → Jobs**.

Refab keeps itself up to date (ADR-0060): it installs updates by itself only while no printer is in use and nothing waits for your OK (**Settings → Updates** shows the state), and backs up its data every day into the `backups` folder of its data folder (**Settings → Data**).

The checklist asks for "the bridge log". It is `%LOCALAPPDATA%\Refab Data\logs\tray.log` (paste that path into the File Explorer address bar). Secrets are removed before anything is written to it, so you can send it as it is.

Go to the [hardware checklist](hardware-checklist-ender3.md) and start at step 1. Steps 1 and 2 are already partly done: you plugged the printer in during step 5 above. Note the COM port and capture the `M115` reply exactly as step 2 says (quit Refab first).

If something in this guide does not match what you see, stop there and send back what you saw, with a screenshot if it helps. Never include the API key.

## Optional: reach the PC from mobile data
The remote link (ADR-0055). With **Also let this phone reach Refab away from home** ticked when you paired (step 3), it is already on for your phone: skip to step 4. Otherwise:
1. In the Refab window, **Phones & agents → Reach from anywhere**: turn the switch on and read what it does, then choose **Turn on**. The installer added its firewall rule, so Windows only asks for administrator permission if the rule is missing. If you decline, the switch stays off and says why.
2. Under the switch, note the status line (for example **Phones connect by hole punching** or **Reachable directly (IPv6)**).
3. In the phone's row under **Paired phones**, turn **Away from home** on (it turns **Reach from anywhere** on too, if it was off). Without it the phone cannot use the link.
4. On the phone, turn Wi-Fi off so it uses mobile data, open Refab and check that the printers load (it can take up to 15 s). The window shows the phone under **Connected remotely now** and a Windows notification says it connected from outside your network. If the phone says it can't reach your PC from this network, send back the status line from step 2.
5. Choose **Disconnect** next to the phone, then turn **Reach from anywhere** off again (allow the prompt that removes the rule).

## Removing it afterwards
- **On the PC:** *Settings → Apps → Installed apps → Refab → Uninstall*. Your data stays in `%LOCALAPPDATA%\Refab Data` until you delete that folder (an install from before ADR-0044 moves it there from `%LOCALAPPDATA%\Refab` at its first start).
- **On the phone:** uninstall Refab as any app.
