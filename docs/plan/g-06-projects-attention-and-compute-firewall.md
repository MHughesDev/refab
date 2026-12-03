# G-06 · Projects that need attention, and the firewall in the compute status

**Milestone:** M1 gaps · **Status:** planned · **Depends on:** P1-14, P1-24, G-03

## Goal
1. **Needs attention in the list.** A project changed outside Refab is marked `needs_attention` only in `POST /v1/projects/rebuild`'s answer, and opening it gives `409 project_needs_attention`; `GET /v1/projects`, the phone's Projects screen and the window's Projects page show nothing. Add `needs_attention` (with the short reason) to each project in `GET /v1/projects` and the project read, show a plain "Needs attention" mark on the phone and in the window, and on it tell the person what to do (re-read, per `projects.md`). The Assistant's ProjectCard shows it too.
2. **Firewall in the compute status.** `GET /v1/compute` (`ComputeView`) does not say whether the inbound rule for phones is present; only the tray reads it, through `refab-api firewall status`. Add `firewall` (`ok` | `missing` | `unknown`; `unknown` on non-Windows and when the read fails) to the compute status, from the same reader (`firewall.rs`), and show it on ComputeTierCard and the window's This PC page. Read-only: nothing here changes the firewall.

## Owns (may create and change)
- services/api/src/workers/compute.rs (reading `firewall.rs`, not changing it), services/api/src/projects/** and their HTTP handlers
- apps/mobile/src/ui/Projects.ts, apps/mobile/src/a2ui/native/project-views.ts, apps/mobile/src/a2ui/core/project.ts, apps/mobile/test/** (projects tests)
- apps/bridge/ui/src/assistant/cards/projects.tsx, the window's Projects and This PC pages, apps/bridge/ui/test/** (those tests)
- packages/client/** only for the projects and compute readers
- docs/specs/projects.md (API table, attention), mcp-tools.md (ComputeStatus), jobs-api.md (compute table), app-socket.md (ComputeTierCard row only), desktop-app.md (This PC, Projects as built)

## Must not touch
- Safety, approval or permission code; the firewall rule itself
- Printer profile code (G-04), assistant types and SliceSummary (G-05)
- Accepted ADRs

## Done when (proof)
- [ ] `projects_list_marks_needs_attention`, `project_read_marks_needs_attention`
- [ ] `compute_status_reports_firewall` (unknown off Windows)
- [ ] Phone and window tests for the mark and the firewall line
- [ ] `just check` passes
