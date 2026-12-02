# Job lifecycle (draft v0)

A **design** turns inputs into a printable model; a **print job** puts a sliced model on a printer. Both are explicit state machines stored in the server's SQLite database on the PC (ADR-0007, ADR-0028). Every transition is logged with actor and timestamp.

## Design states
Not in v1. ADR-0028 removed Photos → CAD and the Python workers from v1, so in v1 a print job starts from a file the user or an agent uploads: ready G-code, or a model (STL, 3MF) that the server slices. The design state machine below is kept for when Photos → CAD returns (roadmap, "Later").
```
created
  → capturing            (photos being uploaded; optional for text-only designs)
  → reconstructing       (photos → mesh, worker)
  → cleaning             (mesh cleanup + scaling, worker)
  → intake               (agent asks one round of questions; waits for user answers)
  → modeling             (CAD agent writes build123d code, worker)
  → review               (renders + key dimensions shown to the user)
  → approved | changes_requested (→ modeling) | abandoned
```
Text-only designs and "modify an existing STL/STEP" skip `capturing`/`reconstructing`.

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
