# Bridge tray UI: Tauri 2 with React, hosting the bridge core in-process

## Status
Accepted (2026-12-02). Amended by ADR-0035 (the window becomes the full Windows app; the tray stays).

## Context and Problem Statement
The Windows bridge needs a small UI: type a pairing code, see printers, type a printer access code locally, read logs and diagnostics. README and ADR-0014 name Tauri, but no record compared it with the alternatives.

## Decision Drivers
- Licensing: the bridge is distributed, so permissive licences only (ADR-0013)
- Small installer and memory footprint on the user's PC
- Reuse TypeScript/React skills and the generated protocol types (ADR-0014)
- The Rust core must stay in Rust, in one process with the UI shell

## Considered Options
- Tauri 2 + React
- Electron + React
- Native Rust UI (egui or iced)
- Slint
- WinUI through windows-rs

## Decision Outcome
Chosen option: **Tauri 2 + React**, because it is MIT/Apache-2.0, uses the system WebView2 (small installer), runs the Rust core in the same process, and shares React and the generated types with the app. Electron ships a whole browser and a Node runtime. Native Rust UIs give no reuse of the app's components. Slint's free licence is GPL or a royalty-free licence with conditions, which we exclude. WinUI binds us to C++/C# patterns.

- The bridge core runs inside the Tauri process as a tray app that starts with Windows (configuration: `start_with_windows`). Closing the window keeps it in the tray.
- The UI talks to the core only through Tauri commands defined next to the core. It never talks to the cloud or a printer directly.
- Running as a Windows service (printing with nobody logged in) is a later option: the core is a library, so a service host can be added without changing it.

### Consequences
- Good: Small installer, permissive licences, one language for the core.
- Bad: Depends on WebView2 being present. It ships with Windows 10/11, and the installer bootstraps it if missing.
- Bad: The bridge stops if the user logs out until a service host exists. Documented in onboarding.
