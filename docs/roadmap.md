# Roadmap

Build vertical slices: each milestone ends with something that works end to end.

## M0 — Foundations
- Monorepo scaffolding (`apps/mobile`, `apps/bridge`, `services/api`, `services/workers`, `packages/protocol`, `packages/config-schema`): Cargo workspace (Rust), pnpm workspace (TypeScript/React), uv workspace (Python).
- CI: lint, tests, license checks (`docs/licensing.md`).
- Pick and set up: identity provider (ADR-0008), Postgres, object storage, hosting.
- `packages/protocol` v0 message types in Rust from `docs/specs/bridge-hub-protocol.md`, exported to JSON Schema + TypeScript.

## M1 — Vertical slice: phone → PC → Ender 3 (USB)
- Android: sign up/in, "Add a PC" pairing code, printer list, printer detail with live temperatures.
- Bridge: pairing, outbound WebSocket, `marlin_usb` driver with simulator, keep-awake, local safety gate.
- API: accounts, devices, printers, Device Hub, shadow state.
- Upload a ready G-code file → approval in the app (with bed-clear check) → print on the Ender 3 → progress → done notification.
- **Exit criteria:** a 20 mm cube prints from the phone while away from the PC; pulling the network mid-print does not stop the print; an expired start is rejected.

## M2 — Wi-Fi printers + multi-printer
- `moonraker` and `octoprint` drivers, network discovery.
- Fleet dashboard, per-printer settings, layered configuration resolver.
- Queue + routing ("best available printer").

## M3 — Hosted MCP server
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
