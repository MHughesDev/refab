# Claude on this PC is connected at install, with no token to copy

## Status
Accepted (2026-12-05), by the owner's decision: "the MCP needs to be running and connectable from claude on download", "make this something the user need to do NOTHING for". Amends ADR-0038 and W-07 where they say Refab never writes Claude Desktop's or Claude Code's settings, and the agents' set-up in `desktop-app.md`. Rule 6 and the grant model (`configuration.md`, "Agent grants") are unchanged.

## Context and Problem Statement
Today an agent on the PC reaches Refab's MCP server only after a person, in the Windows app, creates an agent grant, copies its one-time token and pastes a `claude mcp add …` command or a JSON block into the agent's settings. The owner wants Claude Code and Claude Desktop to be able to use Refab straight after installing it, with nothing to set up.

Constraints: granting an agent access is a permission, and only a person grants permissions (CLAUDE.md rule 6). Secrets are never stored in plain files (rule 5). Every physical action still needs the person's approval on the phone or the PC (rules 1–3), whatever the grant.

## Decision Drivers
- Zero set-up for the common case: install Refab, open Claude, use it.
- The person still decides: installing is their act, and they can opt out or revoke.
- No token in any agent's config file.
- Nothing about approvals, the gate, auto-approve or safety settings changes.

## Considered Options
1. Keep the copy-and-paste set-up (status quo).
2. A **Connect** button on first start that does the set-up.
3. **The installer does it**: a checkbox, on by default, "Let Claude on this PC use Refab (Claude Code and Claude Desktop)". The install creates one grant and registers Refab's MCP server with every Claude app found, with no token in their files.

## Decision Outcome
Chosen: option 3.
- **The grant.** The installer's checkbox (on by default, shown on the installer's last page) makes the server create one grant at first start: `name` "Claude on this PC", scopes `view, design, prepare, print` (no `control`, no `raw_gcode`), every printer. Like every grant it is shown, edited and revoked only in the Windows app (Phones & agents), and the kill switch suspends it. `print` lets an agent ask for a print; the print still waits for the person's approval and bed-clear on the phone or PC, and auto-approve still needs the person's own per-printer opt-ins (`auto_approve.allowed_agents`, which stays empty by default).
- **No token in files.** The registered command is `"<install>\refab-api.exe" mcp --local-grant`. The stdio launcher, running as the same Windows user, reads that grant's token from the server's DPAPI store (a new entry made with the grant; readable only by this Windows user, the same boundary as every other Refab secret, see R4-9) and uses it as today. The agent's config holds only the command.
- **Registration.** At first start and at every start while the grant exists, the Windows app registers the server where the Claude apps read it:
  - Claude Code: the user-scope MCP server `refab` in `%USERPROFILE%\.claude.json` (`mcpServers.refab = {type: "stdio", command, args: ["mcp", "--local-grant"]}`), changed only through a careful JSON merge that keeps everything else in the file, and only if that entry is absent or already Refab's.
  - Claude Desktop: `mcpServers.refab` in `%APPDATA%\Claude\claude_desktop_config.json`, the same way.
  - A Claude app installed later is picked up at the next start. If a file cannot be parsed, it is left untouched and the Windows app says so with the set-up text to paste.
- **Turning it off.** Revoking the grant, or unticking **Let Claude on this PC use Refab** in Phones & agents, removes Refab's entries from both files (only Refab's) and stops re-registering. The uninstaller removes them too.
- **The MCP server is already running** whenever Refab is: the stdio launcher starts on demand when Claude calls it, and Streamable HTTP is served on 127.0.0.1. Nothing new listens.

### Consequences
- Good: Claude Code and Claude Desktop can use Refab right after install, with no step.
- Good: no secret in any file outside DPAPI.
- Bad: Refab now edits two files it does not own. Mitigated by touching only the `refab` entry, a parse-merge-write with a backup (`*.refab-backup`) and atomic rename, and tests on real-shaped files.
- Bad: the default grant gives Claude agents `print` (asking for prints) without a separate step; the person consented through the installer's default-on checkbox, approvals still gate every physical action, and the grant is visible and revocable in the Windows app.
- Neutral: any program running as the user could already read DPAPI secrets (R4-9); the local-grant token adds nothing beyond that boundary.

## More Information
- `docs/specs/desktop-app.md` ("Set-up for agents on the PC"), `docs/specs/mcp-tools.md` ("Transports": `--local-grant`), `docs/specs/configuration.md` ("Agent grants": the install's local grant).
- Work package W-08.
