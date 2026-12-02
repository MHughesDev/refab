# Roadmap

Build vertical slices: each milestone ends with something that works end to end.

## M0 — Foundations
- Monorepo scaffolding (`apps/mobile`, `apps/bridge`, `services/api`, `services/workers`, `packages/protocol`, `packages/config-schema`): Cargo workspace (Rust), pnpm workspace (TypeScript/React), uv workspace (Python).
- CI: lint, tests, license checks (`docs/licensing.md`).
- Pick and set up: identity provider (ADR-0008), Postgres, object storage, hosting.
- `packages/protocol` v0 message types in Rust from `docs/specs/bridge-hub-protocol.md`, exported to JSON Schema + TypeScript.

## M1 — Vertical slice: phone → PC → Ender 3 (USB)
- Agent-first from the start (ADR-0021): the tool layer, a minimal Refab Assistant (Claude API) with the tools the slice needs (`list_printers`, `get_printer_status`, `upload_file`, `queue_job`, `request_print`, `get_job`, `cancel_job`, `get_settings`, `request_settings_change`).
- Android: sign up/in, the Assistant chat with an A2UI React Native renderer and the first Refab cards (printer picker, approval, bed-clear, progress with Cancel, secure input, settings), a printer status strip, Stop Printer and the kill switch.
- Bridge: pairing, outbound WebSocket, `marlin_usb` driver with simulator, keep-awake, local safety gate.
- API: accounts, devices, printers, Device Hub, shadow state.
- Ask the Assistant to print a ready G-code file → approval card (with bed-clear check) → print on the Ender 3 → progress card → done notification.
- **Exit criteria:** a 20 mm cube prints from the phone while away from the PC; pulling the network mid-print does not stop the print; an expired start is rejected; the Assistant cannot approve, change a safety setting or see a secret.

Auto-approve (ADR-0023) is designed now and built in M2, with its bridge opt-in; until then every printer is `always_ask`.

## ML — Local server mode (ADR-0027)
Right after M1, because it reuses everything M1 builds.
- The bridge supervises the `refab-api` server and a bundled PostgreSQL 16 on the PC; DPAPI secret store; the tray's server-mode switch (human-only).
- Local identity: the server issues its own tokens; the phone joins by QR code on the LAN and pins the server's certificate.
- The app connects to either the cloud or a local server.
- Slicing through the slicer the user already installed.
- **Exit criteria:**
  - With every Refab cloud host blocked, the M1 cube prints from the phone on the same Wi-Fi, through the Assistant and the approval card. Only the model API is reachable.
  - With no internet at all, a queued print is approved from its card and runs, and Cancel, Stop and the kill switch work.
  - The bridge gate still rejects an expired start and a standing token without the local opt-in.
  - Nothing listens on a public interface.
  - The Assistant still cannot approve, change a safety setting or see a secret.

## M2 — Wi-Fi printers + multi-printer
- `moonraker` and `octoprint` drivers, network discovery.
- Fleet dashboard, per-printer settings, layered configuration resolver.
- Queue + routing ("best available printer").

## M3 — Hosted MCP server (second adapter over the tool layer)
- OAuth connector flow, scopes, printer allow-list, activity log, kill switch.
- Tools: status, upload model, slice (cloud OrcaSlicer), queue, request print, control.
- Test from Claude Code, then Claude connector; ChatGPT where available.

## M4 — Photos → CAD
- In-app guided capture with scale card; upload; KIRI Engine API reconstruction.
- Mesh cleanup/scaling worker; intake questions; CAD agent (build123d) with renders and dimensions; user review; per-printer calibration (clearance test print) and fit feedback.

## M5 — Launch readiness
- Billing (subscriptions + processing credits), Play Store listing, privacy policy, data-safety form, third-party notices, signed Windows installer, auto-update, support diagnostics, legal review of licensing.

## Later
PrusaLink and Bambu drivers; Elegoo/Flashforge/Anycubic/Creality; iOS and macOS; web dashboard; team sharing; on-printer Klipper plugin; self-hosted GPU photogrammetry; phone-signed approvals.
