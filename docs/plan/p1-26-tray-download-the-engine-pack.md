# P1-26 · Tray: add the scan engine from the release, checked against the app's built-in SHA-256

(ADR-0043 calls this package P1-24, the number it had when the record was written; P1-24 is the design-output approval package.)

**Milestone:** P1 · **Status:** done (merged d82a886; Windows-only parts verified by CI only) · **Depends on:** [P1-15](p1-15-build-the-engine-pack-and-the.md), [P1-18](p1-18-photos-cad-wiring-engine-json-the.md), P1-22 (the workers' firewall rules), P1-23 (the release side of ADR-0043: the pack as a release file, `REFAB_ENGINE_PACK_*` at the Windows build)

## Goal
A person scans without unzipping anything: Settings › Scanning shows `Add the scan engine` with its download size when no engine pack is installed. One click downloads `Refab_X.Y.Z_engine-pack.zip` for the tray's own version from the GitHub release of that version, checks its size and SHA-256 against the values built into the tray at compile time (`REFAB_ENGINE_PACK_FILE`, `REFAB_ENGINE_PACK_SIZE`, `REFAB_ENGINE_PACK_SHA256`, set by `release.yml` from the release's pack; unset in a development build, which then offers no download), unpacks it into a staging folder under `<install>\engines\`, checks `engine.json` (`build: refab`, the version) and that every `.exe` in its programs folder is a program the firewall rules cover (`tools/engine-pack/pack.toml`), then moves it into place as `<install>\engines\alicevision\` and tells the server to read the manifest again. No administrator prompt. Never while a scan runs. `Remove the scan engine` deletes the folder; after an update whose pack differs, `Update the scan engine`. Uninstall removes `<install>\engines\` (not during an update). The download is a person's click only, sends nothing about the person, and is the second contact with GitHub after the update check (ADR-0028).

## Owns (may create and change)
- apps/bridge/src-tauri/** (the download, the checks, the staging and move, the build-time values, a press-checked command per action, the uninstall hook's `engines\` removal)
- apps/bridge/ui/** (Settings › Scanning: `Add the scan engine`, progress, `Remove the scan engine`, `Update the scan engine`)
- services/api/src/workers/** (only: re-read the engine manifest on the tray's request, refuse while a scan runs)
- docs/specs/desktop-app.md (Settings › Scanning, as built), worker-protocol.md ("The engine pack and compute tier inputs", as built)

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- tools/release/** and .github/workflows/** (the release side is P1-23's; report a gap)
- The firewall rule list (services/api/src/workers/firewall.rs) and tools/engine-pack/pack.toml
- Safety settings, approval or permission code paths (CLAUDE.md rules 1-6)

## Implements
- [desktop-app › Settings › Scanning](../specs/desktop-app.md)
- [worker-protocol › The engine pack and compute tier inputs](../specs/worker-protocol.md)
- [releases › For the user, step 6](../specs/releases.md)

## Decisions it follows
- [ADR-0028](../decisions/0028-local-only-single-install-no-accounts.md)
- [ADR-0034](../decisions/0034-engine-pack-and-native-library-licences.md)
- [ADR-0036](../decisions/0036-releases-from-github-with-no-servers.md)
- [ADR-0043](../decisions/0043-engine-pack-and-occt-source-as-release-files.md)
- [ADR-0044](../decisions/0044-data-folder-beside-the-install-folder.md) (the pack is in the install folder, never the data folder)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] `engine_pack_download_checks_size_and_sha256_before_opening` (a wrong size, a wrong SHA-256 or a cut-off download leaves nothing in `engines\`)
- [ ] `engine_pack_url_is_this_versions_release_only` (the tray's version, this repository's release, nothing from the manifest or the server)
- [ ] `engine_pack_with_an_unlisted_program_is_refused` and `engine_pack_not_built_by_refab_is_refused`
- [ ] `engine_pack_moves_into_place_atomically` (staging, then one rename; a failure leaves the old pack or none)
- [ ] `engine_pack_never_changes_while_a_scan_runs`
- [ ] `add_remove_and_update_need_a_press` (each action's command checks its own press; no agent or window route reaches them)
- [ ] `development_build_offers_no_download` (no built-in values)
- [ ] `scanning_settings_show_add_with_its_size` (vitest)
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md), its version pinned; nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- desktop-app.md (Settings › Scanning, as built)
- worker-protocol.md (the engine pack, as built)
- docs/plan/hardware-checklist-photos-to-cad.md (the scan engine step)
- (no architecture parts)
