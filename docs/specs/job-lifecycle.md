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
| any but `failed`, `abandoned` | `abandoned` | agent or person | `abandon_design`, or the person's `POST /v1/designs/{design_id}/abandon`; its queued and running worker runs are cancelled |

`answer_intake` changes answers without changing the state. `update_design` is refused while the design is `created`, `capturing`, `reconstructing`, `cleaning` or `modeling` (`design_busy`), or final (`design_final`), and in `intake` until the required answers are in (`intake_incomplete`).

**Versions.** Each accepted `update_design` makes the next version (`dsv_…`, numbered from 1): an immutable, complete design document with its parent version, the change's kind (`document`, `parameters` or `patch`) and summary, and who made it. A version's own states:
```
building → built | build_failed
built → approved   (person, human-only; only the latest built version, while the design is in review)
```
A version records the target printer it was built against (the printer's effective profile, `photos-to-cad.md`, "The target printer"), whether it fits, and, with a `split`, its pieces (`design-document.md`, "Split"). The approval covers the version with all its pieces. A version imported or re-read from a project folder is never `approved` (`projects.md`).
An approved version stays approved when later versions are made, and can still be sliced. Only one version builds at a time per design.

**Hand-off to a print job.** `slice` (`mcp-tools.md`, scope `prepare`) with an approved version creates a print job in `draft` that references the design, the version, the piece (for a split version: one piece, or the plate) and the model it slices (the version's 3MF or STL, or the piece's STL) by hash, puts the job in the design's project, and moves it to `slicing`. The slicer gets the effective profile of the job's printer (`printers-api.md`); a model that does not fit that printer is refused (`model_too_large`) and no job is made. A split version prints as one job per piece, each with its own approval. From there it is an ordinary print job (below): `ready` with its G-code hash, then `request_print` and the approval policy. Slicing a version that is not approved is refused (`design_not_approved`), and so is slicing a file that is the output of an unapproved version. The design does not change state when it is sliced or printed.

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
- Each processing step (slicing in v1) is idempotent and retryable with backoff; after N failures the step moves to `failed` with a reason the user can read. If no slicer is installed, slicing fails at once and says so.
- Files (models, G-code, photos) are stored in the files folder on the PC, referenced by version; a design keeps its history.
- A print job references an exact source file (or design version) and an exact G-code hash.
- `not_delivered`: the start command expired without an ack. Never retried automatically.
- **Retry with a fresh command.** If the bridge rejects a start with a retryable reason (`printer_not_idle`, `clock_skew`, `settings_not_synced`), the job returns to `queued`. When the printer is idle again it is re-checked against the policy as it stands then, and sent as a new command with a new ID, expiry and token. The rejected command is never re-sent. A final reason (`gcode_scan`, `token_invalid`, `auto_approve_not_allowed_locally`, `not_allowed`, `over_cap`) moves the job to `failed`, and the agent and the user are told why.
- **Resume after a fault** (`pause_reason: fault`) needs a human tap in every approval mode, and the bridge requires a human token for it (safety policy, gate rule 8).
- **Pause on server disconnect** is not a fault: a pause the bridge makes because of `bridge.on_server_disconnect: pause` is reported with the bridge pause reason `command` (the user chose the setting and nothing happened at the printer), so resuming it needs no human token.
- **After a bridge reconnect**, jobs still `queued` get fresh commands, and are re-checked against the current policy. A USB print interrupted by a bridge restart or sleep is reported as a fault pause, or failed if it cannot resume.
- **Kill switch:** every running job → `cancelled`; every `queued` job is held (`held: true`) until the user releases the queue.
- **One job per printer at a time**, in queue order, whichever agent queued it. Each job carries its actor.
