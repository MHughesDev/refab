# Work plan: M0 and M1

M0 (foundations) and M1 (the vertical slice, agent-first: phone → Assistant → PC → Ender 3) as work packages. Each package is one file here and one entry in `packages.json`, which the architecture page reads: every part on the page names the package that builds it, and the title bar counts packages done.

A package is the unit one agent builds on its own branch. It states its goal, what it owns and must not touch, the spec sections and decisions it implements, what it depends on, and the exact tests that prove it is done.

## Order

A package starts when every package it depends on is merged. Packages in the same wave run in parallel.

| Wave | Packages |
|---|---|
| 1 | [M0-01](m0-01-monorepo-scaffolding.md) Monorepo scaffolding (done) |
| 2 | [M0-02](m0-02-ci-lint-tests-licences-drift-checks.md) CI: lint, tests, licences, drift checks (done), [M0-03](m0-03-packages-protocol-v0-types-token-schema.md) packages/protocol v0: types, token, schema, TypeScript, Python (done), [M0-05](m0-05-managed-services-and-dev-environment-superseded.md) Managed services and dev environment (superseded by ADR-0028), [M1-02](m1-02-printerdriver-interface-transports-conformance-kit.md) PrinterDriver interface, transports, conformance kit (done), [M1-15](m1-15-a2ui-react-native-renderer-and-refab.md) A2UI React Native renderer and Refab catalog (done) |
| 3 | [M0-04](m0-04-packages-config-schema-v0-fields-owners.md) packages/config-schema v0: fields, owners, resolver (done), [M1-03](m1-03-marlin-usb-driver-and-fake-marlin.md) marlin_usb driver and fake Marlin serial device (done), [M1-04](m1-04-bridge-cloud-link.md) Bridge cloud link (done) |
| 4 | [M1-01](m1-01-bridge-local-safety-gate-layer-2.md) Bridge local safety gate (layer 2) (done), [M1-07](m1-07-server-foundation-sqlite-printers-settings-files.md) Server foundation: SQLite, printers, settings, files, activity log (done), [M1-09](m1-09-cloud-policy-engine-layer-1.md) Cloud policy engine (layer 1) (done) |
| 5 | [M1-05](m1-05-bridge-core-printers-jobs-cache-settings.md) Bridge core: printers, jobs, cache, settings, secrets, keep-awake (done), [M1-08](m1-08-device-hub.md) Device Hub (done), [M1-16](m1-16-phone-pairing-lan-listener-and-agent.md) Phone pairing, LAN listener and agent credentials (done), [M1-17](m1-17-single-install-adapt-config-and-policy.md) Single install: adapt config and policy (no accounts) (done) |
| 6 | [M1-06](m1-06-tray-app-tauri-bridge-host-server.md) Tray app (Tauri): bridge host, server supervisor, pairing (done), [M1-10](m1-10-print-jobs-approvals-and-tokens-notifications.md) Print jobs, approvals and tokens, notifications, [M1-11](m1-11-android-app-pairing-assistant-chat-human.md) Android app: pairing, Assistant chat, human-only cards, status strip (done) |
| 7 | [M1-13](m1-13-tool-layer-one-set-of-agent.md) Tool layer: one set of agent tools (done) |
| 8 | [M1-14](m1-14-refab-assistant-minimal-claude-api.md) Refab Assistant (minimal, Claude API) (done) |
| 9 | [M1-12](m1-12-end-to-end-slice-and-exit.md) End-to-end slice and exit criteria |

Dependency order inside the bridge: protocol → config schema → gate, driver interface → marlin_usb, server link → bridge core → tray app (which also supervises the server). In the server: protocol → config schema → server foundation (SQLite), policy → phone pairing, Device Hub, single-install adaptation → jobs and approvals → tool layer → Assistant. Everything runs on the one PC (ADR-0028). The app's A2UI renderer can start in wave 2 because it needs only the scaffolding.

## Rules for every package
- Specs first: if the work shows a spec is unclear or wrong, the spec is changed in the same branch, before the code, and the change is called out in the report.
- Small commits, one concern each, every commit building.
- The safety rules in `CLAUDE.md` hold in every line: authorization in the server and again in the bridge's gate; commands expire and run once; local limits at the bridge; the bridge only connects out to 127.0.0.1, the server listens only on loopback and the private local network, and an unpaired phone gets nothing; secrets encrypted and never logged; no agent changes a safety setting, the approval mode or a grant.
- Licences (`docs/licensing.md`): everything we ship is distributed (ADR-0028), so nothing GPL, LGPL or AGPL anywhere, server included; a slicer the user installed is only called through its command line, never bundled; no code copied from Kiln, Obico or OctoPrint. Every new dependency is checked against the allow-list for where it runs, and its version pinned.
- When a package is merged, the orchestrator marks it done in `packages.json`, moves its parts to `p` or `b` in `arch.json`, and rebuilds the architecture page.

## Brief template (what each agent receives)

> **Package** M_-__ · title. Branch `pkg/<id>` from `claude/nice-newton-38iv0y` at <commit>.
>
> **Goal.** (from the package file)
>
> **Read first.** `CLAUDE.md`, the package file, and every spec section and decision it lists.
>
> **Owns / must not touch.** (from the package file)
>
> **Safety and licensing.** (the rules above, restated in full)
>
> **Done when.** Every item under "Done when (proof)" passes, `just check` passes, and the docs listed are updated.
>
> **Report.** What is finished, what is stubbed, what failed, and what is unverified, with the commands you ran and their output. Name any spec change and any new dependency with its licence.

## Rulings during the build
Clarifications the orchestrator made while reviewing packages. They read accepted ADRs; they do not change them.
- **ADR-0018, `refab-bridge-core` "may depend on all bridge crates"** (M0-01 review): this includes `refab-protocol` and `refab-config`. The boundary that matters is that only bridge-core names driver crates and driver crates depend on `refab-driver` only. M0-02 encodes the table in a check that `just check` runs.
- **ADR-0018, `refab-gate` is pure**: the rules do no I/O and read no clock; the file-backed dedupe store behind its trait is the one exception, as the ADR's table says.
- **Licences, npm** (M0-02 review): the npm check covers dev dependencies too. Packages that end up in a shipped app (the Android bundle, the tray UI) must be on the permissive allow-list. A dev-only tool that is never shipped may also be 0BSD, BlueOak-1.0.0, Python-2.0 or CC-BY-4.0 (data, such as caniuse-lite); never GPL, LGPL or AGPL. The package that first needs this adds a dev-only allow-list to the checker and shows which packages use it.
- **The architecture page in CI** (M0-02): `just page-check` fails when `RefabArchitecture.html` is not the build of its sources, so every change to `arch.json` is committed with the rebuilt page.
- **M1-06** may add its `apps/bridge/src-tauri` member line to the root `Cargo.toml`.
- **Secrets and library logging** (M1-04 review): tungstenite logs whole frames and the upgrade request (with the session token) at TRACE, and `printer.add` frames carry access codes. The `log` crate is built with `max_level_debug`, which removes TRACE records at compile time for every binary in the workspace; keep it. Any log filter added later (tray app, cloud) must also keep network libraries (tungstenite, hyper, reqwest, rustls) at DEBUG or below, and every crate that handles a secret keeps a test that captures TRACE output and searches it for the secret.
- **Panel pauses** (M0-03, M1-03 reviews): a pause the printer starts itself is `PauseReason::Panel`, a fault. Only a pause the bridge core commanded is `command`; the core maps every other driver pause to a fault reason (M1-05).
- **The end-to-end test crate** (M1-12): `refab-e2e` at `tests/e2e` is a test-only workspace member (`publish = false`, no binary, never shipped or bundled). It may use every crate of ours, driver crates included, so one test can run the real server, SQLite, hub and bridge core against the fake Marlin device; no crate may use it. This sits outside ADR-0018's table because it is not part of the product; `tools/check_boundaries.py` encodes it. M1-12 may add its member line to the root `Cargo.toml`.
- **Cancel and Stop are human-only for the person, not forbidden to agents** (M1-15 review): see safety-policy.md "Human-only actions".

## Owner actions
What only the owner can do (money, hardware, and how Refab is sold) is in [owner-setup.md](owner-setup.md).
