# Product overview

## Vision
Anyone with a 3D printer can fix, replace, upgrade or copy things they own, from anywhere, by taking photos and describing what they want. An AI agent does the modeling, slicing and printing; the user approves.

## Who it's for
- **Home makers** with one to a few printers who want replacement parts, mounts and add-ons without learning CAD.
- **Tinkerers and small shops** with several printers who want to queue and monitor jobs remotely and let agents run routine work.
- **AI-agent users** (Claude, ChatGPT, others) who want their agent to be able to print.

## Agent-first (ADR-0021)
The app is a chat with the **Refab Assistant**, Refab's own agent, plus rich cards (camera capture, 3D preview, printer picker, approval, progress, secure input) rendered with A2UI (ADR-0022). The user never navigates menus to scan, design, slice or print. The Assistant does it and asks when something is missing: dimensions, material, which printer, which side faces out. Outside agents (Claude, ChatGPT, any MCP client) are the second way in, with the same tools, account and rules.

Plain UI, never through any agent: Approve/Deny, Cancel, Stop Printer and the kill switch (as cards whose taps go straight to the API), safety and permission settings including the approval mode, printer access codes, pairing and other secrets (secure input card or refab.ai), account and subscription, and a glanceable printer status strip.

**Approval mode (ADR-0023):** per printer, `Always ask` (default) or `Auto-approve` for chosen agents within user-set limits (materials, temperatures, duration, hours). Auto-approve needs the user's standing "I'm responsible for keeping the bed clear" and a matching tick in the bridge on the PC. Resuming after a fault always asks a human.

## Core user journeys
1. **Onboard:** install the Android app → create an account → the Assistant guides installing the Windows bridge on the PC next to the printers (paired with a code) → printers are detected (USB and Wi-Fi) → the user confirms each printer's profile and safety limits in a settings card.
2. **Photos → part:** tell the Assistant what's needed → it opens the camera card and guides the scan with a scale card → the cloud builds a measured 3D model → the Assistant asks what it needs (e.g. a caliper measurement) → it produces editable CAD and a 3D preview card → the user asks for changes in chat → it slices and picks a printer → an approval card (or auto-approve, if on) → it prints, with a progress card → the user reports the fit, and the Assistant saves the clearance for that printer.
3. **Agent-driven printing:** from Claude/ChatGPT/any MCP client, the agent designs or modifies a model, picks a printer, and requests a print; the user approves on their phone.
4. **Remote fleet control:** see every printer's status and camera, pause/cancel, queue jobs, get notified.

## v1 scope
- Android app (Google Play): the Assistant chat with A2UI cards. Windows bridge.
- USB printers running Marlin; Wi-Fi printers via Klipper/Moonraker and OctoPrint (then PrusaLink and Bambu Developer Mode).
- Multi-printer fleets, multiple bridges per account.
- Photo → mesh (KIRI Engine API first), mesh → CAD (agent + build123d), cloud slicing (OrcaSlicer CLI).
- Hosted MCP server with OAuth.
- Layered configuration, approval policy, activity log.

## Out of scope for v1
iOS, macOS, web dashboard, team sharing, on-printer plugins, ESP32 Wi-Fi kit, self-hosted GPU photogrammetry, marketplace features.

## Accuracy target
Printed fit within about **±0.1–0.2 mm** on critical features. Achieved by combining the photo scan (overall shape) with caliper measurements for fits, plus per-printer calibration (clearance test print).

## Business model (to validate)
Free tier for one printer; paid tiers by number of printers and processing credits. Every Assistant conversation is model usage on our bill, so Assistant usage is metered against credits with a monthly cap.
