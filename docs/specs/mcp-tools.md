# MCP tools (draft v0)

This is the **one tool layer** (ADR-0021). Each tool is defined once in the application services (`services/api › tools`) and exposed through two thin adapters with identical powers:
- the **hosted MCP server** at `https://<api>/mcp` (Streamable HTTP, OAuth 2.1, rmcp; ADR-0008, ADR-0024), for Claude, ChatGPT and any MCP client;
- the **Refab Assistant** in the app, which gives the same definitions to the model through its API and runs them in-process under the account's Assistant grant.

Every tool calls the same application services as the app's human actions (ADR-0012) and goes through the safety policy. No tool can approve, confirm a bed is clear, read or write a secret, or change a safety or permission setting (safety policy, "Human-only actions").

## Scopes (granted per agent connection by the user)
`view` · `design` · `prepare` · `print` · `control` · `raw_gcode` (off by default) — plus a printer allow-list. The Assistant's grant defaults to `view, design, prepare, print, control`. The kill switch suspends every scope except `view` on every grant.

## Tools
| Tool | Scope | Purpose |
|---|---|---|
| `list_printers` | view | Printers with status, capabilities, loaded material, location |
| `get_printer_status` | view | Detailed state, temperatures, current job, camera snapshot URL |
| `get_fleet_status` | view | Summary across all printers |
| `list_jobs` / `get_job` | view | Print jobs and their states |
| `upload_file` | design | Get a presigned URL to upload photos, an STL/STEP/3MF or a G-code file; returns a file ID |
| `create_design` | design | Start a design from a description, photos (a scan job) or an uploaded model |
| `get_design` | design | Status, intake questions, renders, dimensions |
| `answer_intake` | design | Submit the user's answers to intake questions |
| `update_design` | design | Change parameters or request a revision |
| `upload_model` | design | Add an existing STL/STEP/3MF |
| `measure_model` | design | Dimensions, distances, wall thickness on a mesh or CAD |
| `render_preview` | design | Preview images and a refab.ai 3D viewer link for a design version |
| `slice` | prepare | Slice a design version for a printer profile; returns time, filament, cost |
| `pick_best_printer` | prepare | Routing suggestion for a design (fits, material, availability); can split a batch across printers |
| `queue_job` | prepare | Create a print job; returns its queue position and the approval it will need on that printer |
| `request_print` | print | Ask to start a job; returns `awaiting_approval` (with the reason, e.g. which auto-approve limit failed), `queued` or `started`, per policy |
| `save_calibration` | prepare | Save a printer-specific fit value (e.g. a 0.2 mm hole clearance for PLA) learned from a test print; `agent_bounded`, within the user's range |
| `scan_for_printers` | prepare | Ask a bridge to run discovery now; returns what it found |
| `add_printer` | prepare | Propose adding a discovered printer with default safety limits. The access code and the limits are completed by the user in a secure input card and a settings card; the printer starts in `always_ask` |
| `pause_job` / `resume_job` / `cancel_job` | control | Job control |
| `set_temperature` / `home` | control | Within caps; printer idle/paused |
| `send_gcode` | raw_gcode | Only if the user enabled it for that printer |
| `get_activity_log` | view | Recent actions on the account |
| `get_settings` | view | Read a printer's settings, including its approval mode, limits and both auto-approve switches |
| `request_settings_change` | view | Always answers `settings_change_refused` for user-owned fields (safety, approval mode and limits, grants, scopes), with a refab.ai link the user can open; nothing changes |

## Behavior
- Tools return structured results plus a short human-readable summary.
- Long operations return immediately with an ID and status; the agent polls `get_design` / `get_job`.
- When approval is needed, the tool says so plainly ("Waiting for approval on the account owner's phone", and why, e.g. "PETG needs an 80 °C bed, over the 70 °C auto-approve limit") instead of failing.
- Tools never expose secrets (access codes, API keys) and never accept one as an argument.
- `list_jobs` and `get_job` show every job on the account, including other agents' jobs, with who queued each, so agents working at once can see the shared queue.
- After the kill switch, write tools answer `suspended_by_kill_switch` until the user re-enables agents.
- For the Assistant only, the adapter may also emit A2UI cards from the Refab catalog (ADR-0022) to show a result; human-only cards are placed by ID and filled by the app from the API.
- The renderer never tells an agent what a person did on a human-only card. Agents learn the outcome (approved, denied, cancelled, stopped, kill switch, settings saved) only from the API, through `get_job`, `list_jobs` and `get_settings`. For the Assistant, the adapter also adds a short system note to the conversation from the same job and settings events, never from the renderer.
