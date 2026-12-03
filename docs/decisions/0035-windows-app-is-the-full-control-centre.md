# The Windows app is the full control centre; the phone stays minimal

## Status
Accepted (2026-12-03). The owner's product decision. Amends ADR-0019 (what the Windows UI holds) and ADR-0029 (the minimal UI is the phone's). Builds on ADR-0028 (one install on the PC).

## Context and Problem Statement
The owner: "Make the Windows app more elaborate. I mean the mobile app when I say minimalism. The Windows app should have more features and more visibility. The computer also runs the server; the Windows app just needs to run the server in the background."

Today the Windows app is a tray app with one small window: the pairing QR code, paired phones, printers and their status, the access-code entry, the auto-approve tick, Stop, the kill switch and logs (M1-06). Everything else (jobs, projects, approvals, printer details, settings) is on the phone. At the PC, a person has a big screen, a mouse and a keyboard, and the server is on the same machine. What should the Windows app be?

## Decision Drivers
- The owner's direction: the phone is minimal and chat-first, and the PC shows everything.
- Safety rules 1–6 unchanged: every physical action passes the server's policy and the bridge's gate; human-only actions need a person's own click; agents never reach the window's controls; no secret in the web view.
- One install (ADR-0028): no second program, no web server for the window, nothing new listening on the network.
- Reuse: the server's API, the plain words and the design tokens of `app-ui.md`, and the phone's status logic.

## Considered Options
1. **The Tauri app's window becomes a full desktop app; the server and bridge keep running in the background while the window is closed** (chosen).
2. A web UI served by the server on the local network, opened in a browser. A second listener, and browser sessions to protect. The roadmap keeps it for later.
3. Keep the tray small and do everything on the phone. Against the owner's direction.

## Decision Outcome
Chosen: option 1.

**What runs.**
- The installed app starts with Windows (at sign-in) and lives in the tray.
- It hosts the bridge core and supervises the `refab-api` server, exactly as now (ADR-0028, `supervision-channel.md`).
- Closing the window only hides it: the server, the bridge and the workers keep running.
- `Quit Refab` in the tray menu stops them. It asks first when a printer is active.
- Running with nobody signed in (a Windows service) stays a later option (ADR-0019).

**What the window shows.** A full desktop app with a sidebar (`desktop-app.md`):
- **Home:** what needs the person, every printer at a glance, today's activity and the PC's health.
- **Printers:** the list, each printer's full page (live status, the temperature chart, the queue, recent prints, the printer profile with each value's source, safety, connection, remove) and Add printer.
- **Jobs:** every job, with filters, search and a detail panel (file, project, timeline, who approved). A person at the PC may also start one: `Print a file` or `Print again` creates the job and asks for approval, and the approval is a separate tap with the bed-clear tick, as on the phone.
- **Projects:** the files, photos, renders, design versions with a 3D view, notes and prints; import and export.
- **Assistant:** the same chat as the phone. Its cards are web components of the same catalog.
- **Phones & agents:** the pairing QR code, paired phones, and agent grants with their tokens and the MCP set-up text.
- **Activity:** the activity log, with filters.
- **Settings:** start-up, the model API key, per-printer approval and limits, the "Allow auto-approve" tick, the slicer, the scan tier, network, updates, data and back-up, diagnostics and the licences.
- `Stop everything` stays in reach on every page.

**How the window reaches the server.**
- The window is a web view. It calls only Tauri commands defined in the app's Rust code (ADR-0019).
- Those commands call the server's API on 127.0.0.1 with the **tray credential** (`supervision-channel.md`). The credential never enters the web view.
- The server treats these calls as a person at the PC, as it treats the tray today. Tray-only actions (pairing, phones, grants, the auto-approve tick) remain the window's alone.
- Human-only commands carry the click's user activation, which the Rust side checks, as the phone's gate does.
- The web view loads only the app's own bundled files: a strict content security policy, no remote scripts, fonts or images, and no navigation away.
- Nothing new listens. No agent, MCP client or Assistant tool can call a window command.

**Design.**
- The same plain words, status marks, colours and red-only-for-Stop rule as the phone (`app-ui.md`, "Design").
- It is denser and shows more: numbers, tables, charts and every source of a value. `desktop-app.md` has the desktop's type sizes and layout.
- The reference screens are in `docs/design/app-screens/` (`Desktop*.dc.html`).

**Shared code.**
- A new TypeScript package, `packages/client`, holds:
  - the typed API client;
  - status and wording logic (`Ready`, `Needs your OK`, active printers, what Stop does);
  - the design tokens.
- The phone (React Native) and the window (React DOM) both use it. UI components are not shared, because the two platforms render differently.

**The phone.** It stays minimal and chat-first (ADR-0029, `app-ui.md`). The owner added a Printers page that lists each printer's status, and a full printer page with everything the person and the agent need. These replace the printer sheet.

### Consequences
- **Good:** At the PC, a person sees and controls everything without the phone; the phone stays light.
- **Good:** The server and bridge are unchanged, and nothing new listens. Safety stays in the server and the bridge, not in either UI.
- **Bad:** Two UIs to keep in step. The parity rules (`app-ui.md`, `desktop-app.md`) and the shared package limit the drift.
- **Bad:** The desktop chat needs web views of the Refab card catalog (the phone's are React Native).
- **Changed rule:** ADR-0029's "the UI never starts a print" now applies to the phone only. The Windows window may create a job and ask for approval for a person at the PC; it never approves without the separate approval tap.

## More Information
- `docs/specs/desktop-app.md` (new), `docs/specs/app-ui.md` (Printers and the printer page), `supervision-channel.md` (the tray credential).
- The work packages are in `docs/plan` (milestone W).
