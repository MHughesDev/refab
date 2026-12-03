# M1-24 · App design pass: minimal and intuitive

**Milestone:** M1 · **Status:** planned · **Depends on:** [M1-21](m1-21-the-app-s-frame-around-the.md)

## Goal
Give the whole app the design of `app-ui.md` "Design" and the reference screens in `docs/design/app-screens/` (the owner: "minimalistic, where users don't have to read a whole lot to get around; everything intuitive"): one theme module with the colour, type and size tokens, light and dark; a small set of line icons; bottom sheets; the empty chat's heading and suggestions; the pinned approval card; chips with a mark and one word; Printers (a list with one status word each) and the full printer page that replaces the sheet (status, big temperatures, controls by state, Up next, This printer, Approvals, Recent prints, Ask about this printer; app-ui.md "Printers and the printer page"); Add printer step 1 that scans on open; the menu rows with counts and Stop everything at the bottom; plain words everywhere; immediate tap feedback. The pairing screen, Settings, Jobs, Notices and every Refab card the Assistant places get the same tokens and shapes.

## Owns (may create and change)
- apps/mobile/src/ui/**
- apps/mobile/src/status/**
- apps/mobile/src/a2ui/native/** (look only: the views, never what a card sends)
- apps/mobile/src/theme/** (new)
- apps/mobile/package.json (`react-native-svg`, MIT, if needed for the icons)
- apps/mobile/test/**, apps/mobile/src/a2ui/tests/** (look and wording tests)
- docs/specs/app-ui.md (only where the build shows the text needs it)
- docs/plan/hardware-test-install.md (labels on the new screens)

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- services/**
- apps/bridge/**
- packages/**
- apps/mobile/src/a2ui/catalogs/** and the human-only gate (no change to what any card or button sends)
- apps/mobile/src/assistant/**

## Implements
- [app-ui](../specs/app-ui.md)
- [app-socket › Cards](../specs/app-socket.md)
- [safety-policy › Human-only actions](../specs/safety-policy.md)

## Decisions it follows
- [ADR-0022](../decisions/0022-a2ui-for-agent-rendered-cards.md)
- [ADR-0029](../decisions/0029-chat-first-app-with-a-minimal-ui.md)
- [ADR-0033](../decisions/0033-saved-projects-and-detected-printer-profiles.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] `theme_is_the_only_source_of_colours` (a scan of src for colour literals outside the theme)
- [ ] `frame_renders_in_light_and_dark`
- [ ] `every_pressable_is_at_least_44`
- [ ] `no_raw_state_names_or_ids_in_frame_text` (each screen in each state)
- [ ] `empty_chat_suggestions_follow_what_exists`
- [ ] `approval_card_pinned_above_composer_while_one_waits`
- [ ] `approval_card_plus_n_opens_waiting_jobs`
- [ ] `chip_shows_mark_and_one_word`
- [ ] `stop_confirms_what_stopped`
- [ ] every existing app test still passes; what each button and card sends is unchanged (the human-only tests untouched and green)
- [ ] `just check` and `just licenses`
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- app-ui.md
- hardware-test-install.md
- docs/architecture/page/arch.json: the parts it builds move to `p` or `b`; rebuild the page

## Architecture parts it builds
`app-printers`

## Notes
- Read `docs/design/app-screens/*.dc.html` as text: they are plain HTML with inline styles giving the exact words, sizes and colours. Build them in React Native with the app's own primitives; do not embed HTML.
- Do not build Projects or the printer-profile form (P1-14, M1-23): leave the Projects menu row out until P1-14 adds it.
- Safety first: Stop, Stop everything, Approve, Not now, Cancel and the settings saves keep their requests and their user-activation gate exactly. A test that changes how they are sent is a failed review.
