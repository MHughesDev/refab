# Photos → CAD is a core v1 feature, on the PC

## Status
Accepted (2026-12-03). Owner's product decision. Amends ADR-0028 (which removed Photos → CAD and the Python workers from v1) and ADR-0014 (the Python workers ship in v1). The engines are chosen in ADR-0032.

## Context and Problem Statement
ADR-0028 made Refab local only and moved Photos → CAD to "Later", because its planned pieces needed a cloud service or carried licences that cannot ship. The owner has decided that scanning an object from photos and designing a printable part with CAD are **core features of v1**, built now in parallel with M1. Refab stays local only (ADR-0028): no Refab cloud. How do Photos → CAD run on the user's PC, on whatever GPU it has, safely?

## Decision Drivers
- The owner's direction: core, in v1, processed on the PC, working across different GPU configurations, started now.
- Local only and private: photos and models never leave the PC (the conversation still goes to the model API, as today).
- Safety: nothing the model writes runs as code on the PC; a designed part prints only through the existing slice → approval path.
- Licences: everything Refab ships is distributed (ADR-0028, ADR-0030).

## Considered Options
1. **Python workers on the PC, supervised by the server; photogrammetry and CAD engines run as local processes; the model describes parts as data, never as code** (chosen).
2. An online photogrammetry service (declined by the owner: photos would leave the PC, per-scan cost).
3. The model writes CAD scripts (build123d Python) that the PC runs: flexible, but arbitrary code from a model would run on the user's machine, and sandboxing Python on Windows is not reliable.

## Decision Outcome
Chosen: option 1.

**The flow** (`docs/specs/job-lifecycle.md`, design state machine): the person photographs the object in the app's capture card, with the printed **scale card** in view → the photos go to the PC over the paired connection → the **photogrammetry worker** reconstructs a mesh → the **mesh worker** removes the ground, repairs and scales it from the scale card → the Assistant asks what it needs (intake) → the **CAD worker** builds the part → the app shows renders and a 3D preview with key dimensions for review → the person approves the design → it is sliced (with the user's slicer) and printed through the existing approval path. A design can also start from a description and measurements, or from an uploaded STL/STEP, skipping capture and reconstruction.

**Workers.** The Python workers (`services/workers`) ship in v1 with their own embedded Python runtime in the Windows install. The server starts and supervises them as separate processes, gives each job a folder under the files folder, and talks to them through the worker protocol in `packages/protocol`. They have no network access of their own, read only their job folder, and are killed on time or memory limits. The tray shows their state.

**GPU tiers.** At start the server detects the PC's graphics and records a **compute tier**, shown in the tray and the app:
- **CUDA** (an NVIDIA GPU the engine supports): full-quality reconstruction.
- **Other GPU** (AMD, Intel): an OpenCL or CPU dense path if one passes the licence and quality checks of ADR-0032; otherwise the CPU tier.
- **CPU only:** a draft reconstruction, slower and coarser. The Assistant says so before a scan, asks for more photos, and offers to design from measurements instead.

The tier never blocks the measurements path or the CAD worker, which run on the CPU everywhere.

**The model describes, the worker builds.** The Assistant never writes code that runs. Its design tools take a **design document**: a JSON feature tree (sketches, extrudes, revolves, holes, fillets, chamfers, shells, patterns, booleans, references to the scanned mesh) checked against a schema in `packages/protocol`. The CAD worker interprets it with the CAD engine. Anything outside the schema is refused.

**Safety stays where it is.** A design never reaches a printer except as a print job: sliced, scanned by the G-code scan, approved by a person (or under auto-approve), and checked again by the bridge's gate. The design tools are `design` scope; approving a design for printing is the person's.

**Milestone.** Photos → CAD is a new milestone, **P1**, built in parallel with M1. Slicing with the user's installed slicer moves from M2 into P1, because a designed part must be sliced to print.

## Consequences
- Good: the owner's core feature is in v1, private and with no per-scan cost.
- Good: no model-written code runs on the PC; the design document is auditable and replayable.
- Bad: the Windows install grows (Python runtime, CAD engine), and the photogrammetry engine is large. ADR-0032 decides how it reaches the PC.
- Bad: scan quality depends on the PC's GPU. Mitigated by the tiers and the measurements path.
- Bad: the design document limits what can be modelled to its features. It grows by schema versions, never by running code.
- Bad: more work in v1, in parallel with M1. Mitigated by keeping P1's packages in separate paths from M1's.
