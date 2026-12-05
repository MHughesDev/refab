# Refab

Run your own 3D printers from your phone, with an AI agent doing the work and you deciding what starts.

Refab is local only (ADR-0028). It is one install on the Windows PC next to the printers: no Refab cloud, no accounts, no sign-up. The user's data stays on that PC. The phone pairs with the PC by a QR code and works on the same local network.

The product has three parts:

| Part | What it does | Platform (v1) |
|---|---|---|
| **Mobile app** | The minimal remote: a chat with the Refab Assistant plus A2UI cards, the printers and each printer's page, approvals, Stop, jobs and projects (ADR-0029). Paired with the PC by QR | Android (Google Play), React Native / Expo (TypeScript) |
| **Windows app** | The full control centre (ADR-0035): every printer, job, project, approval, phone, agent grant, setting and log, in one window. It lives in the tray, starts with Windows and keeps running in the background: it hosts the **bridge** (controls USB printers and Wi-Fi printers on the home network) and supervising the **server** (`refab-api`: settings, jobs, queue and routing, approvals, files, slicing with the user's own slicer, notifications). The bridge connects to the server over 127.0.0.1. Data in SQLite and a files folder; secrets with DPAPI | Windows, Rust core + Tauri with a React (TypeScript) window |
| **Refab Assistant + local MCP server** | One tool layer, two ways in: the Assistant in the app, on the user's own model API key, and agents on the PC (Claude Desktop, Claude Code, any MCP client) with a grant created in the tray; same tools, same rules | Part of the server |

## Install
No account, no server, nothing to sign up for (ADR-0036).
1. **Windows:** open this repository's [Releases](https://github.com/MHughesDev/refab/releases/latest), download `Refab_…_x64-setup.exe` and run it. Refab opens and stays in the tray.
2. **Phone:** install **Refab** from Google Play (once listed), or the `.apk` from the same release.
3. **Pair:** in Refab on the PC, choose **Phones & agents → Turn on phone access** and scan the QR code with the phone.
4. **Add a printer** on the phone or the PC, and start printing.

### Connect an agent on the PC
Claude Code, Claude Desktop or any MCP client on the same PC can use Refab's tools (ADR-0038; [MCP tools, "Transports"](docs/specs/mcp-tools.md)). Nothing listens beyond 127.0.0.1, so agents elsewhere cannot connect.
1. In Refab on the PC, choose **Phones & agents → Agents**, create a grant (a name, its scopes, its printers) and copy its token. It is shown once.
2. Give the agent the token. Claude Code, over stdio (Refab's own launcher):
   ```
   claude mcp add --scope user --transport stdio --env REFAB_AGENT_TOKEN=<token> refab -- "<install folder>\refab-api.exe" mcp
   ```
   or over HTTP: `claude mcp add --scope user --transport http refab http://127.0.0.1:47100/v1/mcp --header "Authorization: Bearer <token>"`. Other clients: the command `refab-api.exe mcp` with `REFAB_AGENT_TOKEN` in its environment, or the URL `http://127.0.0.1:47100/v1/mcp` with the token as a bearer token. Phones & agents shows this text filled in.
3. The agent can now list printers, upload, queue and ask to print. Approvals, bed-clear, Stop, the kill switch and every setting stay with you in the app or the tray. Revoking the grant there stops the agent at once.

Refab is in testing: there is no published release yet. Testers follow [the test install guide](docs/plan/hardware-test-install.md). How releases are built and updated: [docs/specs/releases.md](docs/specs/releases.md).

## What makes it different
Agents get real printers with safety built in: every physical action passes the server's policy, the bridge's own local gate and the printer's firmware, and the user stays in control of every approval. Nothing is reachable from the internet. And it goes from **photos → measured model → editable CAD → printed part**, on the PC (ADR-0031, roadmap P1).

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
  - [App socket and the Refab Assistant](docs/specs/app-socket.md): the chat, its cards, and the Assistant's model providers (Anthropic, OpenAI-compatible, or none)
  - [Printer logbook](docs/specs/printer-logbook.md)
  - [Set-up guide library](docs/specs/setup-guides.md)
  - [Photos → CAD](docs/specs/photos-to-cad.md)
  - [Design document](docs/specs/design-document.md)
  - [Worker protocol](docs/specs/worker-protocol.md)
  - [Projects](docs/specs/projects.md)
  - [Android app](docs/specs/app-ui.md) and [Windows app](docs/specs/desktop-app.md)
  - [Releases and updates](docs/specs/releases.md)
- [Licensing and dependency policy](docs/licensing.md) · [Privacy](docs/privacy.md) · [Changelog](CHANGELOG.md)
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
      link/                refab-link: outbound link to the server on 127.0.0.1 (identity, socket, backoff, clock)
      core/                refab-bridge-core: printer manager, job runner, settings, secret store
    ui/                    @refab/bridge-ui: tray UI front end (React)
    src-tauri/             refab-bridge: Tauri tray app hosting the core and supervising the server (added in M1-06)
services/
  api/                     refab-api: the server, run on the PC by the tray app: REST/WebSocket API, MCP server, Device Hub
    crates/
      policy/              refab-policy: layer-1 server policy checks (pure)
  workers/                 refab-workers: Python workers for Photos → CAD (ADR-0031)
packages/
  protocol/                refab-protocol: shared message types (Rust → JSON Schema → TypeScript)
    ts/                    @refab/protocol: generated TypeScript types
  config-schema/           refab-config: settings schema and resolver
  link/                    refab-remote-link: the remote link's formats, keys and knocks (pure; ADR-0055)
  client/                  @refab/client: what the phone and the Windows window share (ADR-0035): the typed API
                           client over an injected transport, status words, design tokens; no platform imports
docs/                      This documentation
Cargo.toml                 Cargo workspace (Rust toolchain pinned in rust-toolchain.toml)
package.json               pnpm workspace root (pnpm-workspace.yaml, Node pinned in .nvmrc)
pyproject.toml             uv workspace root (Python pinned in .python-version)
justfile                   Tasks: `just check`, `just fmt`, `just lint`, `just test`, `just schema`
```

## Licence
Open source under the [MIT licence](LICENSE) (ADR-0030). Third-party dependencies follow [docs/licensing.md](docs/licensing.md).

## Status
M1 (the vertical slice) is code-complete and waits on the hardware test. Start with the [roadmap](docs/roadmap.md).
