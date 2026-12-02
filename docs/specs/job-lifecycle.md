# Job lifecycle (draft v0)

A **design** turns inputs into a printable model; a **print job** puts a sliced model on a printer. Both are explicit state machines stored in Postgres (ADR-0007). Every transition is logged with actor and timestamp.

## Design states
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
  → slicing              (per target printer profile, worker)
  → ready
  → awaiting_approval    (if policy requires; a user or an auto-approve rule approves)
  → queued               (waiting for the printer to be free)
  → delivering           (job.prepare: bridge downloads/uploads the file and checks its hash)
  → awaiting_bed_clear   (only if the printer requires bed-clear: the user confirms in the app; never by a rule)
  → starting             (approval token minted (ADR-0015); job.start sent; waiting for ack)
  → printing ⇄ paused     (pause_reason: user | agent | fault{runout, thermal, error, failed_print, interrupted, panel})
  → completed | failed | cancelled | not_delivered
  → feedback             (optional: user reports fit; lessons saved to printer calibration)
```

## Rules
- Each worker step is idempotent and retryable with backoff; after N failures the step moves to `failed` with a reason the user can read.
- Artifacts (photos, mesh, cleaned mesh, CAD script, STEP, STL, G-code, renders) are stored in object storage, referenced by version; a design keeps its history.
- A print job references an exact design version and an exact G-code hash.
- `not_delivered`: the start command expired without an ack. Never retried automatically.
- **Retry with a fresh command.** If the bridge rejects a start with a retryable reason (`printer_not_idle`, `clock_skew`, `settings_not_synced`), the job returns to `queued`. When the printer is idle again it is re-checked against the policy as it stands then, and sent as a new command with a new ID, expiry and token. The rejected command is never re-sent. A final reason (`gcode_scan`, `token_invalid`, `auto_approve_not_allowed_locally`, `not_allowed`, `over_cap`) moves the job to `failed`, and the agent and the user are told why.
- **Resume after a fault** (`pause_reason: fault`) needs a human tap in every approval mode, and the bridge requires a human token for it (safety policy, gate rule 8).
- **Pause on server disconnect** is not a fault: a pause the bridge makes because of `bridge.on_server_disconnect: pause` is reported with the bridge pause reason `command` (the user chose the setting and nothing happened at the printer), so resuming it needs no human token.
- **After a bridge reconnect**, jobs still `queued` get fresh commands, and are re-checked against the current policy. A USB print interrupted by a bridge restart or sleep is reported as a fault pause, or failed if it cannot resume.
- **Kill switch:** every running job → `cancelled`; every `queued` job is held (`held: true`) until the user releases the queue.
- **One job per printer at a time**, in queue order, whichever agent queued it. Each job carries its actor.
