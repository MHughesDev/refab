# Hardware checklist: a Klipper or OctoPrint printer on your home network

M2 adds printers the bridge reaches over the network: Klipper through Moonraker, and printers run by OctoPrint (ADR-0045), with best-printer routing (ADR-0046) and auto-approve (ADR-0047). CI tests all of it against fakes: a fake Moonraker, a fake OctoPrint and a fake Marlin printer on one install, in `tests/e2e/tests/m2.rs` (M2-07). This checklist is the check against a real printer on your own network: you run it with your Klipper or OctoPrint printer, your Windows PC and your phone, and send back what each step asks for. M2 is done when this checklist has been run with at least one of the two.

What comes back is used twice: what your printer answers (its versions, whether it asks for a key, how long it takes to stop) becomes test data for the fakes, and anything that differs from "Expected" becomes a bug or a spec change.

## Which criterion is checked where

| M2 exit criterion | Automated test (`tests/e2e/tests/m2.rs`) | Step here |
|---|---|---|
| A network printer is found and added from the phone, with its key | `e2e_m2_phone_adds_both_network_printers_with_keys` | 2, 3, 4 |
| The key stays on the PC: never shown, logged or sent anywhere but the printer | the same test, and `e2e_moonraker_with_key_prints_after_approval_then_stop` | 4, 11 |
| A print through a person's approval, then Stop | `e2e_moonraker_with_key_prints_after_approval_then_stop` | 6, 9 |
| An agent's job with `best` lands on the right printer | `e2e_m2_best_lands_each_job_on_the_right_printer` | 7 |
| Under auto-approve a job starts with no person; without it, it asks | `e2e_m2_auto_approve_runs_one_and_the_other_asks` | 8 |
| Stop ends auto-approve on that printer only | `e2e_m2_stop_ends_auto_approve_for_that_printer_only` | 9 |
| The kill switch stops everything and holds the queue | `e2e_m2_kill_switch_stops_everything_and_holds_the_queue` | 10 |
| After a restart nothing is replayed | `e2e_m2_bridge_restart_replays_nothing` | 10 |
| Losing the network mid-print restarts nothing and needs a person | (driver tests: `disconnect_mid_job` in each driver's conformance suite) | 11 |

## Safety first
Read the Ender 3 checklist's **Safety first** ([hardware-checklist-ender3.md](hardware-checklist-ender3.md)) before every session; it applies to every step here that heats or moves. In short: stay at the printer for every print, clear the bed, know where the power switch is, PLA settings only (hotend 200 °C, bed 60 °C, or your printer's own PLA profile if lower), and switch off if anything looks or smells wrong. Also:

- **A network printer can start without anyone touching it.** That is what auto-approve is for. During steps 8 and 9 stay at the printer the whole time auto-approve is on, and turn it off (step 9) before you leave.
- **Stop in Refab is a software stop.** On Klipper it shuts the printer down (`M112`); on OctoPrint it sends `M112` to the printer. If the printer keeps moving or heating after you press Stop, use the power switch, then tell us.
- **After the network is pulled (step 11) the printer carries on by itself**: it holds the file, and nothing on the PC can reach it. Watch it, and stop it on its own screen or web page, or at the power switch, if you need to.
- **Your API key is a password.** Never paste it into a message to us, a screenshot, the Assistant's chat or a log you send. Where this checklist asks you to look for it, search for its first 12 characters and send back only "found" or "not found".

## What you need
- **The printer**, working on its own first: it prints from its own web page (Mainsail or Fluidd for Klipper, OctoPrint's page for OctoPrint), PLA loaded, the bed clear.
- **Its address on your home network**, for example `192.168.1.50`, or a name such as `voron.local` or `octopi.local`. Your router's list of devices shows it. It must be a home-network address (it starts with `192.168.`, `10.`, or `172.16.` to `172.31.`); Refab refuses any other.
- **Its API key**, if it has one:
  - **OctoPrint** always needs one. In OctoPrint: *Settings › Application Keys*, generate a key named `Refab` (older versions: *Settings › API*, the global API key). Keep the page open; you type the key into the phone in step 4.
  - **Klipper (Moonraker)** needs one only if Moonraker's `[authorization]` section makes it (Refab tells you in step 3). Moonraker's own documentation ("Authorization") says how to read it; on the printer's host, Moonraker's `scripts/fetch-apikey.sh` prints it.
- **The Windows PC with Refab installed and the Android app paired**, as in [Installing Refab for the hardware test](hardware-test-install.md), with a slicer installed by you (OrcaSlicer or PrusaSlicer) and chosen in the Refab window under *Settings › Slicer*. The PC and the printer on the same home network, and the phone on it too.
- **The Assistant set up** with your model key (for steps 7 and 8, where an agent asks to print), or Claude Desktop on the PC with a Refab grant from the tray.
- A 20 mm calibration cube as an STL file (any; Refab slices it for this printer), on the phone or the PC.
- A stopwatch (a phone is fine).
- **The bridge log**: `%LOCALAPPDATA%\Refab Data\logs\tray.log` (paste the path into File Explorer's address bar). Secrets are removed before anything is written to it.

## Steps

Each step says what to do, what you should see, and what to write down. If a step does not go as expected, stop there, make the printer safe, and send back what you saw. Write the time of day next to anything unexpected, so we can find it in the log.

### 1. The printer on its own
**Do:** Open the printer's own web page on the PC (its address in a browser). Note the versions it shows: Klipper and Moonraker (Mainsail or Fluidd: *Settings* or *Machine*, *Update manager*), or OctoPrint (*About*). Check it shows the printer idle and connected.

**Expected:** the page loads, the printer is idle, temperatures at room temperature.

**Write down:** the printer's model, its address, the versions, and whether it is on Wi-Fi or a network cable.

### 2. Find it from the phone
**Do:** In the app open *Printers → Add printer*. The scan starts on its own. Start the stopwatch.

**Expected:** within about 6 seconds your printer is a row named after itself, else `Klipper printer` or `OctoPrint`, with `Wi-Fi · <its address>` and `New`. Windows shows no firewall prompt (Refab opens no port to look for printers). A printer that did not answer in time shows `Not answering` and cannot be tapped.

Not every printer advertises itself: OctoPi does by default; Moonraker only with its `[zeroconf]` section. If yours is not listed, that is a result too; go on with step 3.

**Write down:** whether it appeared, how long it took, the row's text exactly, and any firewall prompt.

### 3. Add it by its address
**Do:** Tap *Not listed?* → *Enter its address*. First type `8.8.8.8` and tap *Find*. Then `127.0.0.1` and *Find*. Then your printer's address, with the kind (`Klipper (Moonraker)`, `OctoPrint`, or `Not sure`), and *Find*.

**Expected:** `8.8.8.8` and `127.0.0.1` are refused at once with `Use an address on your home network.`, and nothing is sent to them. Your printer's address finds it within a few seconds; with `Not sure`, Refab tries Klipper first, then OctoPrint. If it needs a key, the app asks for one when you add it (step 4).

**Write down:** the exact words for each address, how long finding your printer took, and whether it needed a key.

### 4. The key
**Do:** Tap the found printer. If it asks for an `API key`, first type a wrong key (change one character of the real one) and continue. Then tap it again and type the right key. When it is added, the app shows the printer's hottest nozzle and bed (Klipper reports them; OctoPrint does not, so type your printer's maximums, at most 250 °C and 100 °C for PLA tests). Tap *Looks right*.

**Expected:** the wrong key says `That key didn't work.` and adds nothing (the printer is not in *Printers*). The right key adds it: `Looks for the printer…` for a few seconds, then the profile step. The printer page shows it *Idle*, with temperatures that match the printer's own web page within a degree or two, updating every few seconds. Under *Connection* it shows the address and `Replace API key`, never the key. *Before each print* reads `Always ask me`.

**Then, on the PC:** search the logs for the key. In PowerShell:
`Select-String -Path "$env:LOCALAPPDATA\Refab Data\logs\*" -Pattern '<first 12 characters of the key>' -SimpleMatch`
Do the same for the wrong key you typed.

**Expected:** no match for either.

**Write down:** what each try said, how long the right one took, the temperatures on both pages, and "found" or "not found" for each key (never the key).

### 5. Heat and home (supervised)
**Do:** With the bed clear, set the bed to 50 °C from the app and watch it on the printer's web page. When it gets there, set it to 0. Then tap *Home*.

**Expected:** the target shows on the printer's page within a second or two, the temperature climbs and settles, 0 turns the heater off. Homing moves all axes to their end stops (on Klipper: `G28` in the printer's console) and the app shows no error.

**Write down:** anything that did not match, and the time of day.

### 6. A first print, approved by you
**Do:** Ask the Assistant: "Print the 20 mm cube on <your printer's name>", and give it the STL (or upload the STL from *Files* and queue it on this printer yourself). Wait for it to be sliced. When the approval card comes, check it names your printer, tick that the bed is clear, and tap *Approve*. Stay at the printer for the whole print.

**Expected:** nothing reaches the printer before you approve. After you approve, the file appears in the printer's own file list (Refab uploads it; on Klipper with a name Refab chose), the printer heats and prints, and the app shows *Printing* with progress rising to 100 %, then the job *Completed* and the printer *Idle*. The printer's own page shows the same print.

**Write down:** the total print time, a photo of the cube, whether the printer's page and the app agreed on progress, and the bridge log of the print (attach it as a file).

### 7. `best` picks your printer
Do this only if you have a second printer on this install (the Ender 3 on USB counts); otherwise write "not run (one printer)".

**Do:** Make the two printers differ in one way the cube cares about: set the network printer's loaded material to PETG in the app (the printer's settings, loaded material) and leave PLA on the other. Ask the Assistant: "Print the cube in PETG on whichever printer is best." Do not approve. Afterwards, set the material back to what is really loaded.

**Expected:** the Assistant either shows a printer picker with the network printer first (the only eligible one; the other says why not, its material) or queues the job there, and the approval card says `Picked for you`. Tap *Not now*: nothing was sent to either printer.

**Write down:** which printer the Assistant chose or offered, and the words on the picker or the card.

### 8. Auto-approve on, then the PC's tick off
**Do:** In the app open the printer's *Before each print* and choose `Start on its own`: the Refab Assistant only, `PLA`, `Prints a day` 3, the other limits as they are. Read the acknowledgment and tick it, then *Save*. The app says `On the PC: not allowed yet`. On the PC, open the Refab window, the printer's page, *Safety*, and tick `Allow auto-approve`. Then ask the Assistant to print the cube again on this printer. Stay at the printer.

**Expected:** with only the phone's switch on, the line reads `On the PC: not allowed yet`; after the tick it reads `On the PC: allowed`. The cube then starts **with no approval card**: the Assistant says it started, and the job page shows it started on its own. It prints to the end. After it finishes, *Before each print* still reads `Start on its own`.

**Then:** untick `Allow auto-approve` on the PC and ask for the cube again. **Expected:** an approval card comes (the reason: auto-approve is off on the PC). Tap *Not now*. Tick `Allow auto-approve` again.

**Write down:** each line the app showed, whether the first cube started without a card, and whether the second asked.

### 9. Stop ends auto-approve
**Do:** Ask the Assistant for the cube once more; it starts on its own. During the first layer press the red *Stop* (the printer page, or the printer's sheet). Start the stopwatch at the press.

**Expected:** the printer halts within a second or two:
- **Klipper** shuts down: its page shows the shutdown message (`Shutdown due to webhooks request` or similar) and needs *Firmware restart* on its page before it works again.
- **OctoPrint** sends `M112`: the printer halts and OctoPrint shows it disconnected or in error; the printer may need switching off and on, and OctoPrint *Connect* again.

The heaters go off (targets 0, temperatures falling). The app shows the printer stopped, the job not completed, and under *Before each print*: `Always ask me` with `Turned off: the print was stopped.` A second printer in auto-approve, if you have one, keeps it. Restart the printer as above; Refab shows it *Idle* again without you re-adding it.

**Then:** ask for the cube once more. **Expected:** an approval card; nothing starts on its own. Tap *Not now*. Turning auto-approve on again needs the acknowledgment again.

**Write down:** the seconds from the press until the printer stopped, the printer's own message, whether the heaters went off, the app's words, and what you had to do to bring the printer back.

### 10. Restart the PC's side
**Do:** With the printer idle, quit Refab from the tray (right-click, *Quit*) and start it again. Wait until the printer shows *Idle* in the app.

**Expected:** the printer comes back by itself within a minute, *Idle*, with no prints started, no files uploaded again, and nothing on the printer's page changed. Earlier jobs keep their states (*Completed*, *Cancelled*). Then press *Stop everything* (the kill switch) in the app's menu: auto-approve is off on every printer, and the Assistant says it is paused. Tap *Release*: the Assistant works again, auto-approve stays off.

**Write down:** how long the printer took to come back, and anything that started or moved by itself (expected: nothing).

### 11. Pull the network mid-print
**Do:** Start the cube (approve it yourself). During the second or third layer, cut the network between the PC and the printer: pull the network cable of the printer's host (the Raspberry Pi or the printer's board) if it has one; if it is on Wi-Fi, pull the PC's network cable or turn the PC's Wi-Fi off instead, and watch in the Refab window on the PC (the phone loses the PC too). Start the stopwatch. Wait two minutes, then put the network back.

**Expected:** within about a minute Refab shows the printer unreachable (an error, not finished). **The printer keeps printing**: it holds the file. Nothing is sent to it while it is unreachable. When the network is back, the bridge reconnects to the printer by itself within a minute and shows what the printer is doing. Refab never starts the print again, never sends a new file and never resumes anything by itself; the job is shown as paused by a fault or failed, and only you can carry on or print again. If auto-approve was on, it is now off (`Turned off`, the connection was lost during a print).

When the print ends on the printer (or you stop it there), search the logs for the key again, as in step 4. **Expected:** not found.

**Write down:** how long Refab took to show the printer unreachable, whether the print carried on, what the app showed after the network came back (the job's state and any message), how long reconnecting took, "found" or "not found" for the key, and the bridge log from just before the pull to two minutes after it came back.

## Results
Filled in with the date, the printer (model, Klipper and Moonraker or OctoPrint versions), and for each step: passed, failed (with what was seen), or not run (with why).

| Step | Result | Notes |
|---|---|---|
| 1. The printer on its own | not run yet | |
| 2. Find it from the phone | not run yet | |
| 3. Add it by its address | not run yet | |
| 4. The key | not run yet | |
| 5. Heat and home | not run yet | |
| 6. A first print, approved by you | not run yet | |
| 7. `best` picks your printer | not run yet | |
| 8. Auto-approve on, then the PC's tick off | not run yet | |
| 9. Stop ends auto-approve | not run yet | |
| 10. Restart the PC's side | not run yet | |
| 11. Pull the network mid-print | not run yet | |
