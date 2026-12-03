# W-05 · Windows app: signed updates, never mid-print

**Milestone:** W · **Status:** planned · **Depends on:** [W-01](w-01-release-pipeline-draft-github-releases-and.md), [W-03](w-03-windows-app-shell-home-printers-and.md)

## Goal
The updater of `docs/specs/releases.md` "Updates": `tauri-plugin-updater` reading `latest.json` from the latest GitHub release, the public key built in, a daily check (setting, on by default) and `Check now`; `Install` and `Install when idle`, refused while any printer is active; a clean server shutdown, the bridge stopped, the installer run passively; the PC panel and Settings → Updates show the state.

## Owns (may create and change)
- apps/bridge/src-tauri/src/updater/** (new) and its command registration
- apps/bridge/src-tauri/Cargo.toml (tauri-plugin-updater, MIT/Apache)
- apps/bridge/ui/** (Settings → Updates and the PC panel's update line only)
- docs/specs/releases.md (as built)

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- Safety settings, approval or permission code paths in the server or the bridge gate (CLAUDE.md rules 1-6)
- services/** (use the supervision channel's shutdown as specced; if missing, stop and ask)
- apps/bridge/crates/**
- apps/mobile/**

## Implements
- [releases › Updates (the Windows app)](../specs/releases.md)
- [supervision-channel](../specs/supervision-channel.md)
- [desktop-app](../specs/desktop-app.md)

## Decisions it follows
- [ADR-0028](../decisions/0028-local-only-single-install-no-accounts.md)
- [ADR-0036](../decisions/0036-releases-from-github-with-no-servers.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] `bad_signature_manifest_ignored`
- [ ] `update_refused_while_printer_active`
- [ ] `install_when_idle_waits_then_runs_once`
- [ ] `no_check_when_daily_check_off`
- [ ] `server_stopped_cleanly_before_install`
- [ ] `just check`
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- releases.md
- docs/architecture/page/arch.json: the parts it builds move to `p` or `b`; rebuild the page

## Architecture parts it builds
`updater`
