# Product overview

## Vision
Anyone with a 3D printer can print, watch and control it by talking to an AI agent on their phone. The agent finds the printer, prepares the file and starts the print; the user approves. The user can also take photos of something they own and get a part that fits, designed and printed from the same chat (ADR-0031).

Refab is local only (ADR-0028). The user installs it on the Windows PC next to the printers and uses it straight away: no sign-up, no account, and their data stays on that PC. The phone works on the same local network as the PC.

## Who it's for
- **Home makers** with one to a few printers who want to print and check on prints from their phone without fiddling with each printer.
- **Tinkerers and small shops** with several printers who want to queue and monitor jobs and let agents run routine work.
- **AI-agent users** who want their agent on the PC (Claude Desktop, Claude Code, others) to be able to print.

## Agent-first (ADR-0021)
The app is a chat with the **Refab Assistant**, Refab's own agent, plus rich cards (printer picker, approval, bed-clear, progress, secure input, settings) rendered with A2UI (ADR-0022). The user never navigates menus to slice or print. The Assistant does it and asks when something is missing: material, which printer, which file. It runs on the PC and uses the user's own model API key. Outside agents on the PC (Claude Desktop, Claude Code, any MCP client) are the second way in, with the same tools and rules.

Plain UI, never through any agent:
- in the app and the tray: Approve/Deny, Cancel, Stop Printer and the kill switch (in the app, cards whose taps go straight to the server), safety and permission settings including the approval mode, printer access codes, the model API key and other secrets (secure input), and a glanceable printer status strip;
- in the tray on the PC only: pairing and removing phones, creating and revoking agent grants, and the "Allow auto-approve" tick.

**Approval mode (ADR-0023):** per printer, `Always ask` (default) or `Auto-approve` for chosen agents within user-set limits (materials, temperatures, duration, hours). Auto-approve needs the user's standing "I'm responsible for keeping the bed clear" and a matching "Allow auto-approve" tick in the tray on the PC. Resuming after a fault always asks a human.

## Core user journeys
1. **Install and pair:** install Refab on the Windows PC next to the printers → printers are detected (USB and Wi-Fi) → install the Android app and scan the QR code the tray shows → the user confirms each printer's profile and safety limits in a settings card → the user enters their model API key once, in a secure input, to use the Assistant.
2. **Print a file:** tell the Assistant what to print (ready G-code, or an STL/3MF that Refab slices with the slicer the user installed) → it picks a printer → an approval card (or auto-approve, if on) → it prints, with a progress card → done, in the app and as a Windows notification.
3. **Agent-driven printing:** from an agent on the PC (Claude Desktop, Claude Code, any MCP client) with a grant created in the tray, the agent picks a printer and requests a print; the user approves on their phone or in the tray.
4. **Fleet control at home:** on the same network, see every printer's status and camera, pause/cancel, queue jobs, get notified while the app is open.
5. **Photos → part (ADR-0031):** photograph a broken or missing part with the printed scale card in view, or describe it with a few measurements → the PC reconstructs and measures it → the Assistant asks what it needs → it designs the part in CAD → the user reviews renders, a 3D preview and the key dimensions, and approves → it is sliced and printed through the usual approval.

## v1 scope
- Android app (Google Play): the Assistant chat with A2UI cards, paired with the PC by QR.
- One Windows install: the tray app with the bridge, and the server, on the PC.
- USB printers running Marlin; Wi-Fi printers via Klipper/Moonraker and OctoPrint (then PrusaLink and Bambu Developer Mode).
- Multi-printer fleets on one PC.
- Slicing with the slicer the user installed (OrcaSlicer or PrusaSlicer), through its command line.
- Photos → CAD on the PC (ADR-0031): capture, reconstruction for the PC's graphics (CUDA, other GPU, CPU only), CAD design from a checked design document, review and print.
- A local MCP server for agents on the PC.
- Layered configuration, approval policy, activity log.

## Out of scope for v1
Accounts and sign-up, access from away from home (beyond the user's own VPN), push notifications, remote MCP connectors (claude.ai, ChatGPT), iOS, macOS, a web dashboard, team sharing, on-printer plugins, ESP32 Wi-Fi kit, marketplace features.

## Accuracy target
For fitted parts, printed fit within about **±0.1–0.2 mm** on critical features. In v1 this comes from per-printer calibration (a clearance test print, saved with `save_calibration`). Photos → CAD (P1) adds the photo scan for overall shape and caliper measurements for fits.

## Business model (to validate)
How Refab is sold without accounts is an open owner decision, for example a one-time licence or free (ADR-0028). There is no billing and there are no credits in v1. Model usage runs on the user's own API key, so it is not on Refab's bill.
