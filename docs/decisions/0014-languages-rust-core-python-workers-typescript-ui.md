# Languages: Rust core, Python where needed, TypeScript + React for UIs

## Status
Accepted (2026-12-02). Amended by ADR-0031 (the Python workers ship in v1, for Photos → CAD).

## Context and Problem Statement
The system spans a cloud backend (API, MCP server, Device Hub), a Windows bridge, geometry/photogrammetry workers and user interfaces. We need a language split a solo developer can sustain.

## Decision Drivers
- Developer's existing strength in Rust
- D1 safety and D2 reliability: strong typing and one implementation of protocol and safety logic
- Access to mature geometry libraries (build123d, Open3D, PyMeshLab) that only exist in Python
- Best tooling for mobile and desktop UIs

## Considered Options
- TypeScript backend, Rust bridge, Python workers, TypeScript/React UIs
- **Rust core (backend + bridge), Python workers only where required, TypeScript/React UIs**
- Python backend

## Decision Outcome
Chosen option: **Rust core, Python where needed, TypeScript + React for UIs**, because the cloud and bridge share protocol types, safety checks and the configuration resolver in one language, and the developer already works in Rust.

- **Rust:** `services/api` (HTTP/WebSocket API, MCP server, Device Hub, job orchestration; e.g. axum + tokio + sqlx), `apps/bridge` core and drivers, `packages/protocol`, `packages/config-schema` resolver.
- **Python:** `services/workers` for mesh cleanup, CAD generation (build123d) and photogrammetry integration; invoked through the job queue.
- **TypeScript + React:** `apps/mobile` (React Native / Expo), the bridge tray UI (Tauri front end), any future web dashboard.
- **Shared types:** Rust is the source of truth; export JSON Schema (e.g. schemars) and generate TypeScript for UIs and pydantic models for workers.

### Consequences
- Good: one implementation of the protocol, safety gate rules and settings resolver shared by cloud and bridge.
- Good: performance and reliability for long-lived WebSocket connections.
- Bad: the Rust MCP SDK is less mature than the TypeScript one; verify feature coverage (Streamable HTTP, OAuth) before building M3.
- Bad: three toolchains in CI (Cargo, pnpm, uv).
