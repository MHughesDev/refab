# W-08 · Claude on this PC connected at install

**Milestone:** W · **Status:** planned · **Depends on:** ADR-0057, W-04, W-07, M3-01

## Goal
After installing Refab, Claude Code and Claude Desktop on the same PC can use Refab's MCP server with nothing to set up (ADR-0057). Read CLAUDE.md, ADR-0057, ADR-0038, `docs/specs/desktop-app.md` ("Set-up for agents on the PC", W-07's extension), `docs/specs/mcp-tools.md` ("Transports"), `docs/specs/configuration.md` ("Agent grants"), the stdio launcher (`refab-api mcp`), the tray's first-start code and the NSIS installer hooks first. Spec first: write the contract into those specs, then the code.

1. **Installer:** a checkbox on the last page, on by default: "Let Claude on this PC use Refab (Claude Code and Claude Desktop)". Its value reaches the tray (a file in the install or data folder, or a registry value the tray reads once and deletes; say which).
2. **Server:** on the tray's request (tray only, human-only route, never a tool), create the grant "Claude on this PC" with scopes `view, design, prepare, print`, every printer, and store its token in DPAPI as the local grant's token (a distinct secret entry). Idempotent: one such grant at most. Revoking it deletes the stored token.
3. **Launcher:** `refab-api mcp --local-grant` reads that token from the DPAPI store (same Windows user only) and runs exactly as with `REFAB_AGENT_TOKEN`. No token: a clear error on stderr ("Refab: Claude on this PC is turned off in the Refab app") and exit code 2. The token never goes to stdout, logs or errors.
4. **Registration (tray, Rust):** at every start while the grant exists and the setting is on, merge `mcpServers.refab = {"type":"stdio","command":"<install>\\refab-api.exe","args":["mcp","--local-grant"]}` (plus `env.REFAB_LISTEN_ADDR` if the loopback port is not 47100) into `%USERPROFILE%\.claude.json` (Claude Code) and `%APPDATA%\Claude\claude_desktop_config.json` (Claude Desktop, only if its folder exists). Parse, change only `mcpServers.refab`, keep every other key and its order where serde allows (use `serde_json` with `preserve_order`), write `<file>.refab-backup` once, write through a temp file and rename. Leave an unparsable file untouched and report it. Never overwrite a `refab` entry that is not Refab's (a different command): report it instead.
5. **Windows app:** Phones & agents shows "Claude on this PC" with a switch **Let Claude on this PC use Refab** (human-only; on → create grant + register; off → revoke + remove both entries), and which Claude apps were found and connected. The existing manual set-up stays for other agents.
6. **Uninstall:** remove Refab's `refab` entries from both files (NSIS hook calling the tray or `refab-api`, not ad-hoc text edits).
7. **Tests:** grant created once with exactly those scopes; launcher with `--local-grant` reaches `/v1/mcp` with the stored token and fails cleanly without one; the merge keeps other servers and keys, refuses a foreign `refab` entry, leaves an unparsable file alone, writes the backup once, is atomic; switch off removes only Refab's entries; the switch and route are tray-only and human-only and never a tool (rule 6); no token in either file or any log (scan the written files and captured logs).

## Owns
- apps/bridge/** (tray, UI, installer hooks), services/api/** (grant creation route, launcher flag, DPAPI entry), packages/client/**
- docs/specs/desktop-app.md, docs/specs/mcp-tools.md, docs/specs/configuration.md, docs/plan/hardware-test-install.md (say Claude is connected automatically)

## Must not touch
- apps/mobile/**, packages/link/**, accepted ADRs, CLAUDE.md, approvals/gate/auto-approve code

## Done when (proof)
- [ ] The tests above pass (`cargo test -p refab-api`, the tray crate, `pnpm -C apps/bridge/ui test`)
- [ ] `just check` passes (or every part of it that fits in memory, named)
