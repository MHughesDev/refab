# R-03 · The Windows app's "Reach from anywhere" switch

**Milestone:** R · **Status:** planned · **Depends on:** ADR-0055, `docs/specs/remote-link.md` ("The Windows app"), R-01's routes

## Goal
Read CLAUDE.md, ADR-0055, `remote-link.md`, `docs/specs/desktop-app.md`, ADR-0042/ADR-0048 (one administrator prompt for firewall rules), `apps/bridge/src-tauri/src/firewall.rs` and the Phones & agents page in `apps/bridge/ui` first.

1. **Phones & agents page** (Windows app UI, `apps/bridge/ui`): a **Reach from anywhere** switch, off by default, with the spec's explanation, and the status line from `GET /v1/remote-link` in the spec's plain words (IPv6 / through your router / hole punching / may be blocked). Turning it on or off calls `POST /v1/remote-link {enabled}` with the tray's credential (human-only UI: never exposed to the Assistant or any tool; the chat cannot render it). Each phone row shows "Remote access" (paired with a link key) and "Connected remotely" now. Use `packages/client` for the calls (add the two routes there with types; R-01 defines the server side by the spec).
2. **Firewall rule** (`firewall.rs`): when the person turns the link on, add an inbound rule for `refab-api.exe`, UDP `remote_link.port` (47102), all profiles, with one administrator prompt, the same way as the existing rules (ADR-0042/0048); remove it when they turn it off. If the person declines the prompt, the switch stays off and says why. Tests in the style of the existing firewall tests (the command lines built, no real netsh).
3. The installer (NSIS hooks) removes the rule on uninstall, as it does the others.
4. Update `docs/specs/desktop-app.md` (the switch and status) and `docs/plan/hardware-test-install.md` (a short optional step: turn on Reach from anywhere, then test from mobile data).

## Owns
- apps/bridge/ui/**, apps/bridge/src-tauri/** (firewall, commands for the switch), apps/bridge installer hooks
- packages/client/** (the two routes and types)
- docs/specs/desktop-app.md, docs/plan/hardware-test-install.md

## Must not touch
- services/**, packages/link, apps/mobile/** (R-01, R-02 in flight), accepted ADRs, CLAUDE.md

## Done when (proof)
- [ ] UI tests for the switch (on, off, declined prompt, each status wording) and the phone rows pass (`pnpm -C apps/bridge/ui test`)
- [ ] `cargo test -p refab-bridge-tray` (or the tray crate's name) firewall tests pass
- [ ] `just check` passes
