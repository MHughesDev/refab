# M1-21 · The app's frame around the chat

**Milestone:** M1 · **Status:** planned · **Depends on:** [M1-11](m1-11-android-app-pairing-assistant-chat-human.md), [M1-18](m1-18-manual-controls-pause-heat-and-home.md), [M1-19](m1-19-add-a-usb-printer-from-the.md)

## Goal
Rebuild the paired phone's home screen to `docs/specs/app-ui.md` (ADR-0029): the chat is the home screen under a one-line header (menu, printer chips, Stop); an approvals banner and quick prompts above the composer; the Stop sheet; the printer sheet with the M1-18 controls; the menu with Kill switch, Printers (with Add printer), Jobs, Settings and Notices. Move today's stacked status strip, Stop buttons, kill switch and manual controls into that frame without changing what any of them sends. Add the `machine_profile` section to the human-only `SettingsCard`. Update the hardware-test install guide to the new screens.

## Owns (may create and change)
- apps/mobile/src/ui/**
- apps/mobile/src/status/**
- apps/mobile/src/api/** (only a `GET /v1/jobs` reader if one is missing)
- apps/mobile/src/a2ui/catalogs/refab-catalog.ts and apps/mobile/src/a2ui/native/refab-views.ts (the `machine_profile` section only)
- apps/mobile/src/a2ui/tests/**, apps/mobile/test/**
- docs/specs/app-ui.md
- docs/plan/hardware-test-install.md (steps 4 to 7: where things are on the new screens)

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- services/** (M1-20)
- apps/bridge/**
- packages/protocol/**
- apps/mobile/src/a2ui/** other than the two files named
- apps/mobile/src/assistant/** (the socket and the chat model do not change)

## Implements
- [app-ui](../specs/app-ui.md)
- [app-socket › Cards](../specs/app-socket.md)
- [app-socket › Degraded states](../specs/app-socket.md)
- [jobs-api](../specs/jobs-api.md)
- [printers-api › Machine profiles](../specs/printers-api.md)
- [safety-policy › Human-only actions](../specs/safety-policy.md)

## Decisions it follows
- [ADR-0021](../decisions/0021-agent-first-app-with-shared-tool-layer.md)
- [ADR-0022](../decisions/0022-a2ui-for-agent-rendered-cards.md)
- [ADR-0028](../decisions/0028-local-only-single-install-no-accounts.md)
- [ADR-0029](../decisions/0029-chat-first-app-with-a-minimal-ui.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] `header_and_banner_render_without_the_socket`
- [ ] `stop_one_active_printer_is_one_tap`
- [ ] `stop_several_printers_opens_the_sheet_without_a_request`
- [ ] `kill_switch_engaged_shows_in_header_and_menu`
- [ ] `quick_prompts_fill_the_composer_and_send_nothing`
- [ ] `ask_about_printer_fills_the_composer`
- [ ] `jobs_screen_has_no_create_action`
- [ ] `jobs_screen_cancel_and_approve_are_human_only_components`
- [ ] `printer_sheet_controls_follow_state`
- [ ] `no_key_notice_opens_settings`
- [ ] `frame_actions_all_have_a_chat_path` (the parity table)
- [ ] `machine_profile_card_saves_profile_as_the_person`
- [ ] `machine_profile_card_without_printer_id_not_placed`
- [ ] every existing app test still passes, moved where the component moved
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- app-ui.md in the same change when the work shows it needs it
- hardware-test-install.md matches the new screens
- (no architecture parts)

## Notes
- Do not change what any button sends: Stop, the kill switch, approvals, Cancel, pause, resume, heat, home and the settings saves keep their requests and their user-activation gate.
- Keep it plain and small: the app's own `kit.ts` primitives, no new UI library. A sheet can be a full-screen view with Back.
