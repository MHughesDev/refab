# Product overview

## Vision
Anyone with a 3D printer can fix, replace, upgrade or copy things they own, from anywhere, by taking photos and describing what they want. An AI agent does the modeling, slicing and printing; the user approves.

## Who it's for
- **Home makers** with one to a few printers who want replacement parts, mounts and add-ons without learning CAD.
- **Tinkerers and small shops** with several printers who want to queue and monitor jobs remotely and let agents run routine work.
- **AI-agent users** (Claude, ChatGPT, others) who want their agent to be able to print.

## Core user journeys
1. **Onboard:** install the Android app → create an account → install the Windows bridge on the PC next to the printers (guided from the app, paired with a code) → printers are detected (USB and Wi-Fi) → confirm each printer's profile.
2. **Photos → part:** take guided photos with a scale card → the cloud builds a measured 3D model → the agent asks one round of design questions → the agent produces editable CAD and a preview → the user approves → the part is sliced and queued → the user confirms the bed is clear → it prints → the user reports the fit, and the system learns.
3. **Agent-driven printing:** from Claude/ChatGPT/any MCP client, the agent designs or modifies a model, picks a printer, and requests a print; the user approves on their phone.
4. **Remote fleet control:** see every printer's status and camera, pause/cancel, queue jobs, get notified.

## v1 scope
- Android app (Google Play). Windows bridge.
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
Free tier for one printer; paid tiers by number of printers and photo-processing credits.
