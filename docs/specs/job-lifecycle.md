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
  → printing ⇄ paused
  → completed | failed | cancelled | not_delivered
  → feedback             (optional: user reports fit; lessons saved to printer calibration)
```

## Rules
- Each worker step is idempotent and retryable with backoff; after N failures the step moves to `failed` with a reason the user can read.
- Artifacts (photos, mesh, cleaned mesh, CAD script, STEP, STL, G-code, renders) are stored in object storage, referenced by version; a design keeps its history.
- A print job references an exact design version and an exact G-code hash.
- `not_delivered`: the start command expired without an ack. Never retried automatically.
