# Refab

**refab.ai** · Take photos of something you own, let an AI agent design the part, and print it on your own 3D printer from anywhere.

The product has four parts:

| Part | What it does | Platform (v1) |
|---|---|---|
| **Mobile app** | A chat with the Refab Assistant plus A2UI cards (capture, 3D preview, printer picker, approval, progress, secure input); plain UI for approvals, stop, settings and secrets | Android (Google Play), React Native / Expo (TypeScript) |
| **Bridge** | Runs on the user's PC next to the printers. Controls USB printers and Wi-Fi printers on the home network, and keeps an outbound connection to the cloud | Windows, Rust core + Tauri with a React (TypeScript) tray UI |
| **Cloud backend** | Accounts, fleets, settings, jobs, queue and routing, approvals, files, notifications, billing, and the photo → CAD → G-code pipeline | Rust API + Python workers |
| **Refab Assistant + hosted MCP server** | One tool layer, two ways in: the in-app Assistant, and Claude, ChatGPT or any MCP agent; same tools, same rules | Part of the cloud backend; Claude API; MCP over OAuth 2.1 |

## What makes it different
Existing tools already let agents control printers remotely. This product goes further: **photos → measured model → editable CAD → printed part**, with the user only taking photos, answering one round of design questions and approving the print.

## Documentation
- [Product overview](docs/product-overview.md): vision, users, v1 scope
- [Architecture](docs/architecture.md): drivers, components, flows, deployment
- [Architecture page](docs/architecture/page/): the interactive map of every part, its arrows, specs, decisions and walks (`RefabArchitecture.html`)
- [Decisions (ADRs)](docs/decisions/): one file per architectural decision
- Specs:
  - [Bridge ↔ Device Hub protocol](docs/specs/bridge-hub-protocol.md)
  - [Printer driver interface](docs/specs/printer-driver-interface.md)
  - [Configuration model](docs/specs/configuration.md)
  - [Safety and approval policy](docs/specs/safety-policy.md)
  - [Job lifecycle](docs/specs/job-lifecycle.md)
  - [MCP tools](docs/specs/mcp-tools.md)
- [Licensing and dependency policy](docs/licensing.md)
- [Roadmap](docs/roadmap.md)
- Research: [printer integrations](docs/research/printer-integrations.md), [landscape](docs/research/landscape.md)

## Planned repository layout
Crate names and the dependencies allowed between them are in [ADR-0018](docs/decisions/0018-crate-layout-and-module-boundaries.md); tooling is in [ADR-0017](docs/decisions/0017-monorepo-tooling.md). Every crate and package below except `apps/bridge/src-tauri/` exists as a skeleton with one smoke test; `just check` builds, lints and tests all of them.
```
apps/
  mobile/                  @refab/mobile: Android app (React Native / Expo)
  bridge/                  Windows bridge (Rust core + Tauri tray UI)
    crates/
      gate/                refab-gate: layer-2 local safety gate and G-code scanner (pure)
      driver/              refab-driver: PrinterDriver and Transport traits, conformance kit
      drivers/
        marlin_usb/        refab-driver-marlin-usb: Marlin over USB serial, with its simulator
      link/                refab-link: outbound cloud link (identity, socket, backoff, clock)
      core/                refab-bridge-core: printer manager, job runner, settings, secret store
    ui/                    @refab/bridge-ui: tray UI front end (React)
    src-tauri/             refab-bridge: Tauri tray app hosting the core (added in M1-06)
services/
  api/                     refab-api: cloud binary: REST/WebSocket API, MCP server, Device Hub
    crates/
      policy/              refab-policy: layer-1 cloud policy checks (pure)
  workers/                 refab-workers: Python workers: photogrammetry, mesh cleanup, CAD, slicing
packages/
  protocol/                refab-protocol: shared message types (Rust → JSON Schema → TypeScript)
    ts/                    @refab/protocol: generated TypeScript types
  config-schema/           refab-config: settings schema and resolver
docs/                      This documentation
Cargo.toml                 Cargo workspace (Rust toolchain pinned in rust-toolchain.toml)
package.json               pnpm workspace root (pnpm-workspace.yaml, Node pinned in .nvmrc)
pyproject.toml             uv workspace root (Python pinned in .python-version)
justfile                   Tasks: `just check`, `just fmt`, `just lint`, `just test`, `just schema`
```

## Status
Pre-development. Start with the [roadmap](docs/roadmap.md), milestone M1 (vertical slice).
