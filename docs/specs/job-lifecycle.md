# Job lifecycle (draft v0)

A **design** turns inputs into a printable model; a **print job** puts a sliced model on a printer. Both are explicit state machines stored in the server's SQLite database on the PC (ADR-0007, ADR-0028). Every transition is logged with actor and timestamp.

## Design states
In v1, milestone P1 (ADR-0031). The flow, the workers and the errors are in `photos-to-cad.md`; the document a version holds is in `design-document.md`. A design (`dsn_…`) has a source (`photos`, `model` or `description`), a state, and versions, and always belongs to one project (`prj_…`, `projects.md`): the one `create_design` named, or a new one made with it. Its photos, scan, versions' files and the print jobs made from it are in that project, and stay with it when the design is final.
```
created
  → capturing            (source photos: the person takes photos in the capture card)
  → reconstructing       (photos → mesh: photogrammetry worker)
  → cleaning             (scale, ground, repair, measure: mesh worker; also an uploaded model)
  → intake               (the Assistant asks one round of questions; waits for the answers)
  → modeling             (a version is being built from its design document: CAD worker)
  → review               (the latest built version is shown; revisions go back to modeling)
  → approved             (a person approved the latest built version for printing)
  failed | abandoned     (final)
```
A design from a description goes from `created` to `intake`; one from an uploaded model skips `capturing` and `reconstructing`.

**Transitions.** Every transition is stored with its actor and time and written to the activity log (`design.state_changed`). "Agent" means a design tool called under an agent grant; the server checks the grant (`mcp-tools.md`). "Person" means the tray or a paired phone, through the HTTP API.

| From | To | Actor | When |
|---|---|---|---|
| — | `created` | agent | `create_design`, in the project it names or in a new one |
| `created` | `capturing` | system | Source `photos` (refused at `create_design` without an engine pack: `engine_missing`) |
| `created` | `cleaning` | system | Source `model`: `mesh.prepare` or `cad.inspect` starts |
| `created` | `intake` | system | Source `description` |
| `capturing` | `reconstructing` | person | Capture finished (`POST /v1/designs/{design_id}/capture/finish`) with 20–200 photos; `photogrammetry.reconstruct` starts |
| `reconstructing` | `cleaning` | system | The reconstruction succeeded; `mesh.clean_scale` starts |
| `reconstructing`, `cleaning` | `capturing` | system | `scale_card_not_found`, `too_few_photos_registered`, `scale_inconsistent`, `mesh_empty` or `ground_not_found`: `state_reason: more_photos_needed`; the photos stay and more can be added |
| `reconstructing`, `cleaning` | `failed` | system | Any other worker failure, after the worker's retries |
| `cleaning` | `intake` | system | The scan or model is clean, scaled and measured |
| `intake` | `modeling` | agent | The first `update_design` accepted (every required intake answer given) |
| `review`, `approved` | `modeling` | agent | `update_design` accepted: a new version |
| `modeling` | `review` | system | The build succeeded: the new version is `built` |
| `modeling` | `intake`, `review` or `approved` | system | The build failed: the version is `build_failed`, and the design goes back to where it was before the revision |
| `review` | `approved` | person (human-only) | The latest built version approved (`POST /v1/design-versions/{version_id}/approve`) |
| `approved` | `review` | system | Only migration `0012_design_outputs` (an approval made before every design output's hash was recorded could not be carried over) and a re-read of the project's folder that withdrew an approval (a design output changed there, `projects.md`), when no approved version is left (`photos-to-cad.md`, "Approval of a design version"); `state_reason: reapproval_needed`; the person approves the latest version again |
| any but `failed`, `abandoned` | `abandoned` | agent or person | `abandon_design`, or the person's `POST /v1/designs/{design_id}/abandon`; its queued and running worker runs are cancelled |

`answer_intake` changes answers without changing the state. `update_design` is refused while the design is `created`, `capturing`, `reconstructing`, `cleaning` or `modeling` (`design_busy`), or final (`design_final`), and in `intake` until the required answers are in (`intake_incomplete`).

**Versions.** Each accepted `update_design` makes the next version (`dsv_…`, numbered from 1): an immutable, complete design document with its parent version, the change's kind (`document`, `parameters` or `patch`) and summary, and who made it. A version's own states:
```
building → built | build_failed
built → approved   (person, human-only; only the latest built version, while the design is in review)
approved → built   (system; only migration 0012_design_outputs, for an approval it could not carry over, and a project folder re-read that withdrew it)
```
A version records the target printer it was built against (the printer's effective profile, `photos-to-cad.md`, "The target printer"), whether it fits, and, with a `split`, its pieces (`design-document.md`, "Split"). The approval covers the version with all its pieces. A version imported or re-read from a project folder is never `approved` (`projects.md`).
An approved version stays approved when later versions are made, and can still be sliced. Only one version builds at a time per design.

**Hand-off to a print job.** `slice` (`mcp-tools.md`, scope `prepare`) with an approved version creates a print job in `draft` that references the design, the version, the piece (for a split version: one piece, or the plate) and the model it slices (the version's 3MF or STL, or the piece's STL) by hash, puts the job in the design's project, and moves it to `slicing`. The slicer gets the effective profile of the job's printer (`printers-api.md`); a model that does not fit that printer is refused (`model_too_large`) and no job is made; a split version's plate that does not fit is refused with `plate_too_large`, which tells the caller to slice each piece instead. A split version prints as one job per piece, each with its own approval. From there it is an ordinary print job (below): `ready` with its G-code hash, then `request_print` and the approval policy. Slicing a version that is not approved is refused (`design_not_approved`), and so is slicing any design output (the version's STEP, STL, 3MF, a piece's STL or the plate, reached by design or by `file_id`) unless its version is approved and the file still has the SHA-256 the approval recorded for it (`photos-to-cad.md`, "Approval of a design version"). The design does not change state when it is sliced or printed.

## Print job states
```
draft
  → slicing              (per target printer profile: the server runs the slicer the user installed, through its command line; skipped for ready G-code)
  → ready
  → awaiting_approval    (if policy requires; a person or an auto-approve rule approves)
  → queued               (waiting for the printer to be free)
  → delivering           (job.prepare: the bridge reads the file from the server over 127.0.0.1, checks its hash, and uploads it to a Wi-Fi printer if needed)
  → awaiting_bed_clear   (only if the printer requires bed-clear: a person confirms in the app or the tray; never by a rule)
  → starting             (approval token minted (ADR-0015); job.start sent; waiting for ack)
  → printing ⇄ paused     (pause_reason: user | agent | fault{runout, thermal, error, failed_print, interrupted, panel})
  → completed | failed | cancelled | not_delivered
  → feedback             (optional: the user reports the fit; lessons saved to printer calibration)
```

## Rules
- Each processing step (slicing in v1) is idempotent and retryable with backoff; after N failures the step moves to `failed` with a reason the user can read. If no slicer is installed, slicing fails at once and says so: the call that would make the job is refused (`slicer_missing`) and no job is made. The slicing step's own rules are in "Slicing" below.
- Files (models, G-code, photos) are stored in the files folder on the PC, referenced by version; a design keeps its history.
- A print job references an exact source file (or design version) and an exact G-code hash.
- `not_delivered`: the start command expired without an ack. Never retried automatically.
- **Retry with a fresh command.** If the bridge rejects a start with a retryable reason (`printer_not_idle`, `clock_skew`, `settings_not_synced`), the job returns to `queued`. When the printer is idle again it is re-checked against the policy as it stands then, and sent as a new command with a new ID, expiry and token. The rejected command is never re-sent. A final reason (`gcode_scan`, `token_invalid`, `auto_approve_not_allowed_locally`, `not_allowed`, `over_cap`) moves the job to `failed`, and the agent and the user are told why.
- **Resume after a fault** (`pause_reason: fault`) needs a human tap in every approval mode, and the bridge requires a human token for it (safety policy, gate rule 8).
- **Pause on server disconnect** is not a fault: a pause the bridge makes because of `bridge.on_server_disconnect: pause` is reported with the bridge pause reason `command` (the user chose the setting and nothing happened at the printer), so resuming it needs no human token.
- **After a bridge reconnect**, jobs still `queued` get fresh commands, and are re-checked against the current policy. A USB print interrupted by a bridge restart or sleep is reported as a fault pause, or failed if it cannot resume.
- **Kill switch:** every running job → `cancelled`; every `queued` job is held (`held: true`) until the user releases the queue.
- **One job per printer at a time**, in queue order, whichever agent queued it. Each job carries its actor. From M2 a job may ask for the best printer ("Routing (M2)").

## Routing (M2)
ADR-0046; the router's constraints and order are in `configuration.md`, "Routing rules"; M2-05 builds it. A job carries `routing`: `fixed` (it named its printer) or `best` (it asked for the best one). `printer_id` is always the printer it is assigned to now.

**Approval is bound to a printer.** An approval, a person's or the standing decision, names the job's printer and G-code SHA-256 at that moment. The approval token is minted only when the job's `printer_id` and G-code hash are the approval's; otherwise no token is minted and the job goes back to `awaiting_approval` with a new approval request naming the printer it is on now (`approval.code` `approval_printer_changed`). Routing never mints, carries or reuses an approval.

**Transitions it adds** (each stored with its actor and time, and written to the activity log as `job.routed`, with the old and new printer and the reason):

| From | To | Actor | When |
|---|---|---|---|
| — | `draft` or `ready` | agent or person | Made with `printer: "best"`: the router picked the printer (for a model, before slicing) |
| `ready` | `awaiting_approval` or `queued` | agent or person | `request_print` with `printer: "best"`: the router may first move the job to a printer with the same slicing profile and fewer jobs ahead; then the policy decides for the printer it is on |
| `awaiting_approval` | `awaiting_approval` | system | Re-routed: the pending approval request is `expired` (reason `rerouted`) and a new one names the new printer |
| `queued` | `awaiting_approval` | system | Re-routed under `always_ask`, or under `auto_approve` when the standing decision for the new printer is `needs_human` |
| `queued` | `queued` | system | Re-routed under `auto_approve` when the standing decision for the new printer is `allow` (it joins that printer's queue at its end) |
| `queued` | `awaiting_approval` | system | At mint time the policy, checked again, no longer allows the standing start (a limit tightened, the daily count reached, the acknowledgment ended, the tick off, an agent's unconfirmed set-up value): the job asks a person instead (`jobs-api.md`, "Auto-approve (M2)") |

**Re-routing.** Only a job with `routing: best`, not held, while `awaiting_approval` or `queued`, and only when its printer can no longer run it: removed, disabled, its bridge or the printer offline for 5 minutes, in `error`, held for a person (a fault pause, an identity check), or no longer accepting it (`queue.accept`). The router then picks among printers with the same slicing profile (`configuration.md`, constraint 8), excluding the old one. With none, the job stays and waits (`waiting_for: printer`) and is re-routed when one qualifies, or goes on when its own printer can run it again. A job is never moved once it is `delivering` or later, never re-sliced by a re-route, and never moved because another printer became free earlier. The app and the PC are told (`job.rerouted`), and the agent sees it in `get_job`.

**When the server checks.** The re-route check runs every 30 s and after every queue pass of a printer, on the printers' last reported state. "Offline for 5 minutes" counts from the moment the server last saw the bridge (its disconnect) or from the printer's last reported `offline` state, whichever is earlier, read on the server's clock. A job moved to `awaiting_approval` by a re-route carries `approval.code` `approval_printer_changed`, with the old and new printer and, under auto-approve, the rule that failed in its message. An identity check (M2-04) counts as held for a person once M2-04 reports it; until then only a fault pause does.

**Queue order** per printer: the time the job entered that printer's `queued` (ties by job ID). `job.priority` is not used in M2.

## Slicing
P1-10. How a job made from a model reaches `ready`. The services are `slice` (`mcp-tools.md`) and the job service's `queue` given a `mesh` or `cad` file (`POST /v1/jobs`, `queue_job`), which slices with the printer's loaded material (else the install's `default_material`) and the install's `default_quality`; P1-09's design service calls the same slicing service for an approved version.
- **Before a job is made**, the service checks, in this order, and refuses without making a job: the policy's Prepare check for the printer (as for any job); the file is a `mesh` (STL or 3MF) or `cad` (STEP) file (`model_not_sliceable`), and not a design output, unless its version is approved and the file still has the SHA-256 the approval recorded for it (`design_not_approved`; `photos-to-cad.md`, "Approval of a design version"); the material and quality are ones Refab has presets for (`bad_request`, `bad_input` for an agent); a slicer is found (`slicer_missing`); the printer's effective profile (`printers-api.md`) knows its build volume and nozzle diameter (`profile_incomplete`); the model's bounding box fits the build volume as it is or turned by multiples of 90° (`model_too_large`, or `plate_too_large` for the plate of a split version sliced by design and version, whose refusal tells the caller to slice each piece instead, `mcp-tools.md`, `slice`; a STEP file is measured by the slicer, not before, and the G-code check below still applies).
- **Finding the slicer.** The program the person chose (the window's Settings › Slicer, `PUT /v1/slicer`; kept in the install's `slicer.json`, `configuration.md`, not a setting an agent can propose), else OrcaSlicer, then PrusaSlicer, where their Windows installers put them, then on the `PATH`. The program is identified by its own `--help` banner (name and version). Refab never bundles, downloads or changes a slicer (`licensing.md`).
- **Running it.** The job is created in `draft` with the model as its file and moves to `slicing` at once. The server runs the slicer as a separate process, unmodified, through its command line, at most one slice at a time on the PC, in a run folder of its own that holds a copy of the model and the slicer profile Refab made from the printer's effective profile (build volume, nozzle, levelling, speed and acceleration limits, start and end G-code) and the material and quality presets. The slicer's `--datadir` is the run folder, so the user's own slicer settings are never read or changed. Its environment carries only what a program needs to run (no Refab secret is ever in the server's environment or the run folder). The run folder is removed afterwards.
- **Done.** The G-code the slicer wrote is stored as a new `gcode` file. If its absolute moves leave the build volume, the job fails (`model_too_large`). Otherwise the job's `file_id` and G-code hash become the G-code file's, its facts are read from the G-code (`jobs-api.md`, "Approval request"), and it moves to `ready` (event `prepared`). From there it is an ordinary print job: the policy decides on the G-code's facts, a person or a rule approves, the bridge fetches the file by its hash, and the bridge's gate scans it before the start (gate rule 10). `get_slice` reads the result.
- **Retries.** A slicer that crashes (ends by a signal) or exits without writing G-code is run again, at most 3 attempts in all, after 5 s and 30 s. The slicer's own error (a non-zero exit), the time limit (10 minutes per attempt; the process and its children are killed) and G-code outside the build volume fail the job at once. A failed slice moves the job to `failed` (event `slice_failed`) with a reason people can read, and the app is told (`job.failed`).
- **Cancel.** A job cancelled while `slicing` stops its slicer; G-code it wrote is not used.
- **Restart.** A job still `slicing` when the server restarted is sliced again from the start when it is next read (`get_job`, `get_slice`, `GET /v1/jobs`).

