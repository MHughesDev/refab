# M1-31 · App: Settings → Assistant with the provider choice

**Milestone:** M1 · **Status:** planned · **Depends on:** [M1-30](m1-30-server-model-providers-openai-compatible-none.md), [M1-24](m1-24-app-design-pass-minimal-and-intuitive.md), [W-02](w-02-packages-client-one-api-client-status.md)

## Goal
On the phone (ADR-0038): Settings → Assistant gains the provider choice (Anthropic, OpenAI-compatible, Off, as the spec words them), the address and model fields, the key in a secure input (optional for your own endpoint), `Check connection` with its result in plain words, and the chat's notice when the Assistant is off or cannot call tools. The platform-neutral reader and the settings shape go in packages/client.

## Owns (may create and change)
- apps/mobile/src/ui/** (Settings → Assistant; the chat's off notice)
- packages/client/** (the Assistant settings reader and types only)
- apps/mobile/test/**
- docs/specs/app-ui.md (as built)

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- services/**
- apps/bridge/**
- apps/mobile/src/a2ui/catalogs/** and the human-only gate

## Implements
- [app-ui](../specs/app-ui.md)
- [app-socket](../specs/app-socket.md)
- [configuration](../specs/configuration.md)

## Decisions it follows
- [ADR-0022](../decisions/0022-a2ui-for-agent-rendered-cards.md)
- [ADR-0029](../decisions/0029-chat-first-app-with-a-minimal-ui.md)
- [ADR-0038](../decisions/0038-choose-the-assistant-model-provider.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] `provider_change_saves_only_on_a_persons_tap`
- [ ] `key_field_is_a_secure_input_and_never_shown_again`
- [ ] `changing_the_address_asks_for_the_key_again`
- [ ] `check_connection_result_in_plain_words`
- [ ] `assistant_off_notice_points_to_the_windows_app`
- [ ] `just check`
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- app-ui.md
- (no architecture parts)
