# One-screen first run: install, scan one code, print

## Status
Accepted (2026-12-05), by the owner's decision: "get rid of [setting up in the Refab Windows app] entirely, or at least as much as we can, so users can install and get going quickly." Amends ADR-0028 (the local-network listener is "off until the tray first pairs a phone"), ADR-0048 (the firewall rules the installer adds) and ADR-0055 (the remote link and each phone's remote access are off by default, turned on in Phones & agents). Rules 1–6 are unchanged: every physical action still needs a person's approval, and no agent can change any of this.

## Context and Problem Statement
After installing, a person today must, in the Windows app: open Phones & agents, pick a network address and turn on phone access; show a QR code; add each printer by hand (scan, pick, name); paste an API key in Settings; turn on Reach from anywhere (with an administrator prompt) and then Remote access for the phone. The owner wants install-and-go.

## Decision Outcome
**The first run is one screen** ("Welcome to Refab"), shown when the window first opens after install and reachable later from Home. Everything on it is done for the person or is one action:
1. **Phone: the QR code is already on screen.** Phone access turns on by itself at first start, on the private address of the PC's default route (the network the PC uses to reach the internet), with the others in a small "Wrong network?" menu. Showing the welcome screen is the person asking to pair (ADR-0028's trigger); an unpaired client still gets nothing (`401`). If the PC has no private address, the screen says so in plain words.
2. **Away from home: one checkbox under the QR, on by default**, "Also let this phone reach Refab away from home". When the phone pairs with it ticked, the server turns the remote link on and gives that phone remote access in the same step. Both stay human-only and tray-only (the tick is on the PC's own screen). The installer adds the link's UDP firewall rule with the others (it already elevates once for the phones' and workers' rules, ADR-0048), so no second administrator prompt; the rule lets nothing in while the link is off, because nothing answers on the port.
3. **Printers are added as they are found.** While the welcome screen is open, and afterwards whenever a new USB printer appears, the PC detects it read-only (the same idle rule and detection as `Add printer`) and adds it with the model it reports as its name ("Ender-3 V2 Neo"), with a note "Added Ender-3 V2 Neo. Rename". Adding a printer moves, heats or starts nothing. Network printers still need their access code typed by a person, so they are listed with "Add" (one click plus the code).
4. **Claude on this PC** is already connected (ADR-0057); the screen says which Claude apps were found.
5. **The Refab Assistant's API key is optional and on the same screen**: one secret field with "Skip". Without it, the Assistant says to use Claude on this PC or add a key later.
6. **Done** closes the screen. Nothing on it is required; everything can be changed later where it is today.

### Consequences
- Good: a new person installs, scans one QR code with the phone and can print; the printer is already there.
- Good: away-from-home works from the first pairing, without a second administrator prompt.
- Bad: phone access and, through the default-on tick, the remote link are on unless the person unticks. Mitigated: unpaired clients get nothing, the link answers only paired phones' knocks, the person sees and can untick it before pairing, and both are off-switchable in Phones & agents.
- Bad: printers are added without a click. Adding grants nothing physical; every action still needs approval and the bridge's gate.
- Neutral: the manual flows stay for the cases the welcome screen cannot do.

## More Information
- `docs/specs/desktop-app.md` ("First run"), `safety-policy.md` ("Two listeners", "Pairing a phone"), `remote-link.md` ("The Windows app"), `app-ui.md` (pairing: the phone shows "Away from home: on").
- Work package W-09.
