# G-05 · Assistant surfaces: the slice summary card, the provider, and one set of types

**Milestone:** M1 gaps · **Status:** planned · **Depends on:** M1-30, M1-31, P1-10, W-04, W-06

## Goal
Close three gaps between `app-socket.md` and what is built:
1. **SliceSummary.** `cards.rs` maps the card to `slice`, but `slice` returns only `{job}`, so the card never appears. Per `app-socket.md` (Cards) and `mcp-tools.md` (`get_slice`), place `SliceSummary` from `get_slice` when the slice is `done` (print time, filament, the printer, the material), and not from `slice`. Tests in `assistant/tests/a2ui.rs`.
2. **The provider and the reasons on the phone.** `apps/mobile/src/assistant/link.ts` drops `provider`, and the pending/turn reason types (`packages/client/src/api/pending.ts`, `link.ts`) lack `turned_off` and `tools_unsupported`, which `app-socket.md` lists. Carry `provider` through and widen the reason types; the phone shows each reason's plain sentence.
3. **One set of Assistant types.** The window (`apps/bridge/ui/src/server.ts`) defines its own Assistant types, with the provider `"off"` where the spec and `packages/client` say `none`. Use `packages/client`'s types and readers in the window and remove the local copies; fix any `"off"`.

## Owns (may create and change)
- services/api/src/assistant/cards.rs, services/api/src/assistant/tests/**
- apps/mobile/src/assistant/**, apps/mobile/test/** (assistant tests)
- packages/client/src/api/pending.ts, packages/client/src/assistant/** (+ tests)
- apps/bridge/ui/src/server.ts (Assistant types only), apps/bridge/ui/src/assistant/**, apps/bridge/ui/test/** (assistant tests)
- docs/specs/app-socket.md only if a wording is unclear (not the ComputeTierCard row: G-06)

## Must not touch
- Safety, approval or permission code; human-only lists unless a card or function is added (then all three stay in sync)
- Printer profile code (G-04), projects and compute code (G-06)
- Accepted ADRs

## Done when (proof)
- [ ] `slice_summary_card_from_get_slice_when_done`, `no_slice_summary_from_slice`
- [ ] Phone tests: `provider` reaches the chat; `turned_off` and `tools_unsupported` show their sentences
- [ ] Window tests pass with the shared types; no `"off"` provider left
- [ ] `just check` passes
