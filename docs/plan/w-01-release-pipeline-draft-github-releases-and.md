# W-01 · Release pipeline: draft GitHub releases and Play internal testing

**Milestone:** W · **Status:** planned · **Depends on:** nothing

## Goal
Build the release pipeline of `docs/specs/releases.md` (ADR-0036): a `v*` tag runs the whole CI, then builds the Windows installer with updater artifacts, the signed APK and AAB, the notices, `latest.json`, `SHA256SUMS` and provenance attestations, and creates a DRAFT GitHub release; it uploads the AAB to Play internal testing only when the Play secret exists. `just release X.Y.Z` bumps every version file and tags. A dry run with throwaway keys proves it on every change to the workflow.

## Owns (may create and change)
- .github/workflows/release.yml (new)
- .github/workflows/ci.yml (only: add `workflow_call`; a dry-run job of release.yml on changes to it)
- tools/release/** (new: version bump and check, manifest and checksum scripts, changelog extraction, their tests)
- justfile (`release`, `release-check` recipes)
- apps/bridge/src-tauri/tauri.conf.json (version, `createUpdaterArtifacts`, the updater endpoint and public key placeholder)
- apps/mobile/app.json and the Android release signing config (from env; nothing secret in files)
- CHANGELOG.md
- docs/specs/releases.md (as built)
- docs/release-checklist.md
- docs/plan/hardware-test-install.md (where testers get builds)

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- Safety settings, approval or permission code paths in the server or the bridge gate (CLAUDE.md rules 1-6)
- services/**
- apps/bridge/src-tauri/src/** (the updater code is W-06)
- apps/mobile/src/**
- packages/**

## Implements
- [releases](../specs/releases.md)
- [licensing](../licensing.md)

## Decisions it follows
- [ADR-0017](../decisions/0017-monorepo-tooling.md)
- [ADR-0030](../decisions/0030-open-source-under-mit.md)
- [ADR-0036](../decisions/0036-releases-from-github-with-no-servers.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] `release.yml` dry run on `workflow_dispatch` with throwaway keys builds the installer and APK, writes `latest.json` and `SHA256SUMS`, creates no release
- [ ] `latest_json_matches_tauri_format_and_signature_verifies` (tools/release test)
- [ ] `version_files_agree` (`just release-check`)
- [ ] `release_refuses_tag_not_matching_versions`
- [ ] every action pinned to a full SHA; job permissions minimal (a test greps the workflow)
- [ ] no secret echoed (the workflow uses `::add-mask::` where needed; reviewed)
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- releases.md
- release-checklist.md
- CHANGELOG.md
- docs/architecture/page/arch.json: the parts it builds move to `p` or `b`; rebuild the page

## Architecture parts it builds
`releases`

## Notes
- The owner has not set the keys yet (owner-setup item 5). Everything must work in dry-run mode with keys generated inside the job, and skip signing/upload steps cleanly when a secret is absent, except the updater key, whose absence fails a real (tag) release.
- Use only allowed licences for any tool (fastlane is MIT; a Play upload action must be MIT/Apache and pinned).
