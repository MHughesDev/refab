# MCP tools (draft v0)

Hosted at `https://<api>/mcp` (Streamable HTTP), OAuth 2.1 (ADR-0008). Every tool calls the same application services as the app (ADR-0012) and goes through the safety policy.

## Scopes (granted per agent connection by the user)
`view` · `design` · `prepare` · `print` · `control` · `raw_gcode` (off by default) — plus a printer allow-list.

## Tools
| Tool | Scope | Purpose |
|---|---|---|
| `list_printers` | view | Printers with status, capabilities, loaded material, location |
| `get_printer_status` | view | Detailed state, temperatures, current job, camera snapshot URL |
| `get_fleet_status` | view | Summary across all printers |
| `list_jobs` / `get_job` | view | Print jobs and their states |
| `create_design` | design | Start a design from a description, photos (capture session) or an uploaded model |
| `get_design` | design | Status, intake questions, renders, dimensions |
| `answer_intake` | design | Submit the user's answers to intake questions |
| `update_design` | design | Change parameters or request a revision |
| `upload_model` | design | Add an existing STL/STEP/3MF |
| `measure_model` | design | Dimensions, distances, wall thickness on a mesh or CAD |
| `slice` | prepare | Slice a design version for a printer profile; returns time, filament, cost |
| `pick_best_printer` | prepare | Routing suggestion for a design (fits, material, availability) |
| `queue_job` | prepare | Create a print job (may wait for approval) |
| `request_print` | print | Ask to start a job; returns `awaiting_approval` or `started` per policy |
| `pause_job` / `resume_job` / `cancel_job` | control | Job control |
| `set_temperature` / `home` | control | Within caps; printer idle/paused |
| `send_gcode` | raw_gcode | Only if the user enabled it for that printer |
| `get_activity_log` | view | Recent actions on the account |

## Behavior
- Tools return structured results plus a short human-readable summary.
- Long operations return immediately with an ID and status; the agent polls `get_design` / `get_job`.
- When approval is needed, the tool says so plainly ("Waiting for approval on the account owner's phone") instead of failing.
- Tools never expose secrets (access codes, API keys).
