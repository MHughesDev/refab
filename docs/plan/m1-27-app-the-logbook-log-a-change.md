# M1-27 · App: the logbook, Log a change, Undo and proposals

**Milestone:** M1 · **Status:** planned · **Depends on:** [M1-26](m1-26-server-set-up-changes-by-the.md), [M1-24](m1-24-app-design-pass-minimal-and-intuitive.md), [M1-23](m1-23-app-the-printer-profile-form.md)

## Goal
On the phone (ADR-0037): the printer page's Logbook (latest entries, `Did you…?` Yes/No, `Log a change` with one-tap kinds), Undo on the Assistant's set-up changes, the source mark `Told the Assistant`, and the `SettingsCard` proposal view (now vs proposed, the reason, `Not now` and `Save`).

## Owns (may create and change)
- apps/mobile/src/ui/** (the printer page's logbook)
- apps/mobile/src/a2ui/** (the `SettingsCard` proposal view only)
- apps/mobile/src/api/** or packages/client (the logbook reader)
- apps/mobile/test/**
- docs/specs/app-ui.md (as built)

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- services/**
- apps/bridge/**

## Implements
- [printer-logbook](../specs/printer-logbook.md)
- [app-ui](../specs/app-ui.md)
- [app-socket](../specs/app-socket.md)

## Decisions it follows
- [ADR-0022](../decisions/0022-a2ui-for-agent-rendered-cards.md)
- [ADR-0029](../decisions/0029-chat-first-app-with-a-minimal-ui.md)
- [ADR-0037](../decisions/0037-assistant-sets-up-printers-and-keeps-a-logbook.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] `log_a_change_writes_one_entry_as_the_person`
- [ ] `did_you_yes_no_answers_the_detected_entry`
- [ ] `undo_reverts_the_assistant_change`
- [ ] `proposal_card_shows_now_and_proposed_and_saves_only_on_tap`
- [ ] `just check`
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- app-ui.md
- docs/architecture/page/arch.json: the parts it builds move to `p` or `b`; rebuild the page

## Architecture parts it builds
`app-logbook`
