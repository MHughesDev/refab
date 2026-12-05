# Roadmap

Build vertical slices: each milestone ends with something that works end to end.

Refab is local only (ADR-0028): one install on the control PC, no cloud, no accounts. The phone works on the same local network as the PC.

## M0 — Foundations
- Monorepo scaffolding (`apps/mobile`, `apps/bridge`, `services/api`, `services/workers`, `packages/protocol`, `packages/config-schema`): a Cargo workspace (Rust), a pnpm workspace (TypeScript/React) and a uv workspace (Python).
- CI: lint, tests and licence checks (`docs/licensing.md`).
- `packages/protocol` v0 message types in Rust from `docs/specs/bridge-hub-protocol.md`, exported to JSON Schema and TypeScript.
- `packages/config-schema`: fields, owners, defaults and the resolver.

## M1 — Vertical slice: phone → PC → Ender 3 (USB)
- **One install.** The tray app (Tauri) hosts the bridge core and supervises the `refab-api` server. The bridge pairs with the server over 127.0.0.1. Data lives in SQLite and a files folder on the PC, and secrets are held with DPAPI.
- **Pairing, not accounts.** The tray shows a QR code. The phone scans it, pins the server's certificate and is paired. The tray lists paired phones and can remove them.
- **Agent-first (ADR-0021).** The tool layer and a minimal Refab Assistant, using the user's own model API key, with the tools the slice needs: `list_printers`, `get_printer_status`, `upload_file`, `queue_job`, `request_print`, `get_job`, `cancel_job`, `get_settings`, `request_settings_change`.
- **Android.** Pairing by QR; the Assistant chat with the A2UI React Native renderer and the Refab cards (printer picker, approval, bed-clear, progress with Cancel, secure input, settings); a printer status strip; Stop Printer and the kill switch.
- **Bridge.** The `marlin_usb` driver with its simulator, keep-awake, and the local safety gate.
- **Server.** Printers, the hub, shadow state, jobs, approvals and tokens, and the policy engine.
- **The slice:** ask the Assistant to print a ready G-code file → approval card (with the bed-clear check) → print on the Ender 3 → progress card → done notification (in the app, and on Windows).
- **Exit criteria:**
  - A 20 mm cube prints from a paired phone on the same Wi-Fi.
  - Pulling the PC's internet mid-print does not stop the print.
  - An expired start is rejected.
  - An unpaired phone can do nothing.
  - Nothing listens on a public interface.
  - The Assistant cannot approve, change a safety setting or see a secret.

**Status (2 December 2026): code-complete.** Every exit criterion above runs as an end-to-end test in CI (`tests/e2e`, M1-12) against the real server, hub, bridge core and Marlin driver on a fake printer, and passes. M1 is done when the owner has run the hardware checklist (`docs/plan/hardware-checklist-ender3.md`) on the real Ender 3 with a paired phone.

**Added (2 December 2026, ADR-0029):** the app becomes the chat inside a minimal frame (`docs/specs/app-ui.md`), and the chat gains the printer tools the frame has (`scan_for_printers`, `add_printer`). Work packages M1-20 and M1-21. The hardware test can start on the current build; the guide is updated when the new screens land.

**Added (3 December 2026, ADR-0033):** each printer's profile is detected from the printer (`M115`, `M503`), stored on the server with each value's source, and confirmed or changed by the person in a short form while adding the printer and later in its settings (M1-22, M1-23). The printer sheet lists the printer's running and queued jobs (M1-21).

**Added (3 December 2026, ADR-0037):** the Assistant sets up printers with the person: it changes set-up facts directly (logged, undoable) and prepares safety changes as a filled-in card only the person's tap saves; each printer keeps a logbook of hand work (from the person, the Assistant and detection); the Assistant reads a library of set-up guides (M1-25 to M1-28).

**Added (3 December 2026, ADR-0038):** the person chooses the Assistant's model in Settings: Anthropic (the default), any OpenAI-compatible endpoint (a cloud such as OpenAI or OpenRouter, or a local server such as Ollama or LM Studio, with an optional key bound to that address), or none, with Claude Desktop, Claude Code or another MCP client on the PC connected through a grant. No accounts and no server. Packages M1-29 (specs), M1-30 (server) and M1-31 (phone); the Windows app's Settings and agent set-up text join W-04; an optional Claude Desktop extension is W-07.

Auto-approve (ADR-0023) is designed now and built in M2, with the tray's "Allow auto-approve" tick. Until then every printer is `always_ask`.

## P1 — Photos → CAD (in parallel with M1; ADR-0031, ADR-0032)
Core to v1. Built alongside M1 in separate paths (`services/workers`, the design module of the server, the design cards in the app).
- **Workers on the PC.** The Python workers ship with an embedded Python runtime. The server starts, limits and supervises them through the worker protocol in `packages/protocol`; the tray shows their state.
- **Compute tiers.** The server detects the PC's graphics and records the tier (CUDA, other GPU, CPU only), shown in the tray and the app. A person can pin a lower tier.
- **Capture.** A capture card in the app guides the photos around the object with the printed scale card in view; the photos go to the PC.
- **Reconstruction.** The photogrammetry worker runs AliceVision for the tier, from our own engine pack built in CI (optional, ADR-0034); AMD and Intel GPUs run the CPU tier until an allowed GPU engine exists; the mesh worker removes the ground, repairs and scales the mesh from the scale card.
- **Design.** The Assistant's design tools (`create_design`, `get_design`, `answer_intake`, `update_design`, `measure_model`, `render_preview`) work on a design document (a JSON feature tree); the CAD worker builds it with build123d on Open CASCADE. The model never writes code that runs.
- **Review.** Renders and a 3D preview with key dimensions in the chat; the person approves a design version.
- **Saved projects (ADR-0033).** Each design lives in a project folder with its photos, scans, CAD versions, STL/3MF, G-code, renders, other files and notes (the project's memories), exported as one `.refab` file; the app's menu lists projects (P1-13, P1-14). A part too big for the target printer is split into pieces that fit, with joints.
- **Slicing (moved from M2).** The user's installed slicer (OrcaSlicer or PrusaSlicer), through its command line, so an approved design prints through the existing approval path, using the printer's effective profile (ADR-0033).
- **Exit criteria:**
  - A bracket designed from a description and measurements prints on the Ender 3 from the phone.
  - A scanned object, with the scale card, reconstructs within 1 mm on a 50 mm feature on the CUDA tier; the CPU tier produces a draft and says so.
  - The CAD worker refuses any design document outside the schema; no model-written code runs.
  - Workers have no network access and are stopped by their time and memory limits.
  - Every shipped component passes the licence check, with Open CASCADE as the one named LGPL exception.

**Status (3 December 2026): end-to-end tests written (P1-12).** Each exit criterion has an end-to-end test in `tests/e2e/tests/photos_cad.rs` against the real server, worker host, design service and Python workers (the CAD worker on build123d), with a fake AliceVision engine pack, a fake slicer and the fake Marlin printer; they pass where the workers' Python environment exists (`uv sync`; CI's Rust job has none, so they skip there). The licence criterion is `just licenses`. Known gaps, as ignored tests: slicing one piece of a split version answers `unavailable`; the server stores a document with a division by zero that only the CAD worker refuses; a failed build's version loses the worker's error details. P1 is done when the gaps are fixed and the owner has run the hardware checklist (`docs/plan/hardware-checklist-photos-to-cad.md`) on their PC's tier and the Ender 3: a description-and-measurements bracket and a scanned object.

## W — The Windows app and releases (in parallel; ADR-0035, ADR-0036)
- **The full Windows app.** The tray app's window becomes the control centre (`docs/specs/desktop-app.md`): Home, Printers with each printer's page, Jobs (with `Print a file`), Projects, the Assistant, Phones & agents, Activity and Settings, with `Stop everything` always in reach. The server, bridge and workers keep running in the background while the window is closed. The phone stays minimal and gains a Printers page and a full printer page (`app-ui.md`).
- **Shared client code.** `packages/client`: the typed API client, the status words and the design tokens, used by the phone and the window.
- **Releases with no servers.** A tag builds a draft GitHub release (installer, APK, signed update manifest, checksums, provenance) and uploads the Android build to Play's internal testing; the Windows app updates itself from GitHub's latest release, signed, and never while a printer is busy (`docs/specs/releases.md`).
- **Closed until green.** Nothing is published until the release checklist passes (`docs/release-checklist.md`).
- **Exit criteria:** from a clean PC, the README's four install steps work from a draft release; an update from the previous draft installs only when idle; everything in the phone's frame can be done in the window; the window's human-only controls refuse calls without a click.

## M2 — Wi-Fi printers, multi-printer, auto-approve
- The `moonraker` and `octoprint` drivers, and network discovery on the local network.
- Network printers found by Add printer (phone and PC), per-printer settings, the layered configuration resolver, and a queue with routing ("best available printer").
- Auto-approve, with its limits, the standing bed-clear acknowledgment and the tray tick.

The contract is written first (M2-01): ADR-0045 (network printers on the private local network, one-shot mDNS, keys held by the bridge), ADR-0046 (routing at queue time, approvals bound to a printer) and ADR-0047 (standing tokens, the 7-day acknowledgment and what ends it, the bridge's own checks), with the specs' M2 sections. Then, in parallel: M2-02 and M2-03 (the drivers), M2-04 (adding a network printer), M2-05 (the queue and routing) and M2-06 (auto-approve).

## M3 — Agents on the PC (MCP)
_Brought forward (3 December 2026): the MCP server itself is package M3-01, built now alongside M1, so Claude Code, Claude Desktop and other agents on the PC can connect (ADR-0038)._
- The MCP adapter over the same tool layer (ADR-0024).
- Agents on the PC (Claude Desktop, Claude Code and others) connect through stdio or HTTP on loopback.
- Each connection is an agent grant created in the tray, with scopes, a printer allow-list, a token shown once, the activity log and the kill switch.

## R — The remote link (ADR-0055)
Paired phones reach the PC from any network, directly and encrypted, with no relay: a stealth UDP port that answers only a paired phone's knock, QUIC with raw keys, addresses found by STUN, IPv6 and router port mapping, and exchanged through the Mainline DHT (`specs/remote-link.md`).
- R-01: `packages/link` and the server's `remote` module.
- R-02: the phone's native link and path choice.
- R-03: the Windows app's **Reach from anywhere** switch and firewall rule.

## M4 — Launch readiness
- Code signing for the Windows installer (the auto-update and the release pipeline are built in W).
- The Play Store listing and promotion to production.
- A privacy policy: the data stays on the PC, and the conversation goes to the model API.
- Third-party notices, data export and backup, support diagnostics, and a legal review of licensing.

## Later
- **A Refab cloud server, as a later build.** The local install stays complete on its own and keeps working with no internet; a cloud server would be optional and come with its own ADR (ADR-0028 keeps v1 local only).
- PrusaLink and Bambu drivers; Elegoo, Flashforge, Anycubic and Creality.
- iOS and macOS; a browser UI served by the PC on the local network (the Windows app covers the PC itself, ADR-0035); an on-printer Klipper plugin; phone-signed approvals.
