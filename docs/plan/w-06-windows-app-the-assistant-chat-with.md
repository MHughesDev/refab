# W-06 · Windows app: the Assistant chat with web cards

**Milestone:** W · **Status:** planned · **Depends on:** [W-03](w-03-windows-app-shell-home-printers-and.md)

## Goal
The Assistant page of `desktop-app.md`: the same conversation as the phone over the app socket (through a Rust command, the tray credential staying in Rust), with React DOM views of every Refab catalog card; human-only cards complete only with a click in the window. A parity test lists the catalog and fails if a card has no web view.

## Owns (may create and change)
- apps/bridge/ui/src/assistant/** (new)
- apps/bridge/src-tauri/src/** (the socket bridge command)
- packages/client/** (shared card data types, if any)

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- Safety settings, approval or permission code paths in the server or the bridge gate (CLAUDE.md rules 1-6)
- apps/mobile/**
- services/**
- apps/mobile/src/a2ui/catalogs/** (read only: the catalog is the contract)

## Implements
- [desktop-app](../specs/desktop-app.md)
- [app-socket](../specs/app-socket.md)
- [safety-policy › Human-only actions](../specs/safety-policy.md)

## Decisions it follows
- [ADR-0021](../decisions/0021-agent-first-app-with-shared-tool-layer.md)
- [ADR-0022](../decisions/0022-a2ui-for-agent-rendered-cards.md)
- [ADR-0035](../decisions/0035-windows-app-is-the-full-control-centre.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] `every_catalog_card_has_a_web_view`
- [ ] `human_only_cards_need_a_click`
- [ ] `no_key_shows_secret_field`
- [ ] `just check`
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- desktop-app.md
- docs/architecture/page/arch.json: the parts it builds move to `p` or `b`; rebuild the page

## Architecture parts it builds
`win-assistant`
