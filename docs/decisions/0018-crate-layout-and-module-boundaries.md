# Crate layout and module boundaries

## Status
Accepted (2026-12-02)

## Context and Problem Statement
ADR-0001 relies on module boundaries "enforced by convention and code review". The safety rules (ADR-0005), the driver interface (ADR-0011) and the thin MCP layer (ADR-0012) all need boundaries the compiler can enforce. Several agents will also build packages in parallel, and two of them must never edit the same crate at once.

## Decision Drivers
- D1 safety: the policy engine and the bridge gate are pure and exhaustively unit-tested
- D4 modifiability: a printer brand is one crate behind one trait
- Parallel work: one work package owns one crate

## Considered Options
- One crate per deployable, modules inside
- Crates along the safety and driver boundaries, modules elsewhere
- A crate for every module

## Decision Outcome
Chosen option: **crates along the safety and driver boundaries, modules elsewhere**.

| Path | Crate | Holds | May depend on |
|---|---|---|---|
| `packages/protocol` | `refab-protocol` | Wire types, envelope, approval-token claims, canonical encoding, sign and verify; schema export | serde, schemars, ed25519 |
| `packages/config-schema` | `refab-config` | Settings fields, owners, defaults, the resolver | `refab-protocol` |
| `services/api/crates/policy` | `refab-policy` | Layer-1 policy checks. Pure: no I/O, no clock reads (time is passed in) | `refab-protocol`, `refab-config` |
| `services/api` | `refab-api` | The cloud binary. Modules: `http`, `mcp` (later), `hub`, `accounts`, `fleet`, `jobs`, `approvals`, `files`, `notifications`, `activity`, `config` | everything under `packages/`, `refab-policy` |
| `apps/bridge/crates/gate` | `refab-gate` | Layer-2 rules and the G-code scanner. Pure; the dedupe store is a trait with a file-backed implementation | `refab-protocol`, `refab-config` |
| `apps/bridge/crates/driver` | `refab-driver` | The `PrinterDriver` trait, normalized types, the `Transport` trait, the conformance test kit | nothing of ours |
| `apps/bridge/crates/drivers/<name>` | `refab-driver-<name>` | One brand, with its simulator | `refab-driver` only |
| `apps/bridge/crates/link` | `refab-link` | Cloud link: identity, socket, backoff, clock, buffer | `refab-protocol` |
| `apps/bridge/crates/core` | `refab-bridge-core` | Printer manager, job runner and cache, local settings, secret store, keep-awake; the only crate that names driver crates | all bridge crates |
| `apps/bridge/src-tauri` | `refab-bridge` | The Tauri tray app hosting the core | `refab-bridge-core` |

Rules, checked in CI (`cargo deny` bans plus a dependency check in `just check`):
- `refab-policy` and `refab-gate` do no I/O and read no clock; the caller passes `now`.
- A driver crate depends on `refab-driver` and nothing else of ours. Only `refab-bridge-core` depends on driver crates.
- No crate under `apps/` depends on a crate under `services/`, and the reverse.
- MCP handlers in `refab-api::mcp` may call application services only; they may not touch storage or other modules' internals (ADR-0012).

### Consequences
- Good: The safety rules can be tested exhaustively with no fixtures; the compiler stops brand code leaking out.
- Good: One work package maps onto one crate, so parallel agents never collide.
- Bad: More `Cargo.toml` files; cross-crate refactors touch several manifests.
