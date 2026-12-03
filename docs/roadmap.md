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

Auto-approve (ADR-0023) is designed now and built in M2, with the tray's "Allow auto-approve" tick. Until then every printer is `always_ask`.

## M2 — Wi-Fi printers, multi-printer, auto-approve
- The `moonraker` and `octoprint` drivers, and network discovery on the local network.
- A fleet view, per-printer settings, the layered configuration resolver, and a queue with routing ("best available printer").
- Auto-approve, with its limits, the standing bed-clear acknowledgment and the tray tick.
- Slicing with the slicer the user installed (OrcaSlicer or PrusaSlicer), through its command line.

## M3 — Agents on the PC (MCP)
- The MCP adapter over the same tool layer (ADR-0024).
- Agents on the PC (Claude Desktop, Claude Code and others) connect through stdio or HTTP on loopback.
- Each connection is an agent grant created in the tray, with scopes, a printer allow-list, a token shown once, the activity log and the kill switch.

## M4 — Launch readiness
- A signed Windows installer with auto-update, never applied mid-print.
- The Play Store listing.
- A privacy policy: the data stays on the PC, and the conversation goes to the model API.
- Third-party notices, data export and backup, support diagnostics, and a legal review of licensing.

## Later
- **A Refab cloud server, as a later build.** The local install stays complete on its own and keeps working with no internet; a cloud server would be optional and come with its own ADR (ADR-0028 keeps v1 local only).
- PrusaLink and Bambu drivers; Elegoo, Flashforge, Anycubic and Creality.
- Photos → CAD (needs a capture and reconstruction service; ADR-0028 removed it from v1).
- Access from away from home (guidance for the user's own VPN).
- iOS and macOS; a web UI served by the PC on the local network; an on-printer Klipper plugin; phone-signed approvals.
