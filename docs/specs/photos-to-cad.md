# Photos → CAD (draft v0)

How a person goes from an object, a description or a model file to a printable part, on the PC (ADR-0031, ADR-0032, ADR-0033, ADR-0034): capture with the printed scale card, the compute tiers, reconstruction per tier, mesh cleanup and scaling, intake, the target printer, modeling (with a split when the part is too large), review, approval of a design version, and the hand-off to slicing and printing. Everything runs on the user's PC; photos and models never leave it. Every design lives in a project (`projects.md`).

The other P1 specs:
- `design-document.md`: the JSON feature tree the Assistant writes and the CAD worker builds, with its `split`.
- `worker-protocol.md`: how the server runs the Python workers and the engine pack's programs.
- `projects.md`: the project folder, its manifest and notes, export and import.
- `job-lifecycle.md`, "Design states": the design state machine, with actors.
- `mcp-tools.md`, "Design tools": the agent tools; `app-socket.md`, "Cards": the capture card, the 3D preview card and the human-only design approval; `jobs-api.md`, "Designs": the HTTP routes for the app and the tray.
- `safety-policy.md`, "Designs (P1)": the `design` scope, the human-only approval, and that no model-written code runs.
- `printers-api.md`: the printer's effective profile (M1-22), which the design and the slice use.

| Package | Builds |
|---|---|
| P1-03 | The worker messages and the design document as types in `packages/protocol` |
| P1-04 | The worker host and the compute tiers in the server |
| P1-05 | The Python worker runtime and its packaging |
| P1-06 | The photogrammetry worker: AliceVision's programs from the engine pack; the scale card's PDF |
| P1-07 | The mesh worker: cleanup, repair, the scale check, measure |
| P1-08 | The CAD worker: the design document on build123d, with the split |
| P1-09 | Designs in the server: state machine, versions, routes, design tools |
| P1-10 | Slicing with the user's installed slicer, `slice` and `get_slice` |
| P1-11 | The app's capture card, 3D preview card and design approval button |
| P1-12 | End-to-end tests and the owner's hardware checklist |
| P1-13 | Projects in the server (`projects.md`) |
| P1-14 | The app's Projects screens |
| P1-15 | The engine pack (our own CI build of AliceVision) and the CAD worker's OCP build (ADR-0034) |
| P1-18 | The wiring: the pack's `engine.json`, the scale card route, the shipped CAD worker (build123d with our OCP wheel, never PyPI's; `docs/licensing.md`), the design events and `design.progress` |

## The flow
A design starts in the chat, by a design tool (`create_design`), from one of three sources, in a project (a new one unless the Assistant names one):

```
photos       capturing → reconstructing → cleaning ┐
model file   ─────────────────────────── cleaning ┤
description  ─────────────────────────────────────┴→ intake → modeling ⇄ review → approved
                                                                 (a revision is a new version;
                                                                  a part too large is split)
approved version (or one piece of it) → slice (the user's slicer, the printer's effective profile)
  → print job → the existing approval path → printer
```

1. **Photos.** The Assistant explains the scan for the PC's tier (see "What the Assistant says"), then places the capture card. The person prints the scale card once, puts the object on it and takes the photos in the card; they go to the PC over the paired connection.
2. **Reconstruction.** The photogrammetry worker turns the photos into a mesh with AliceVision's programs from the engine pack, by the pipeline of the PC's compute tier. The engine pack finds the scale card's markers and scales the reconstruction to millimetres.
3. **Cleanup and scaling.** The mesh worker checks the scale against the card, removes the ground, repairs the mesh and measures it. A model file the person uploaded is repaired and measured the same way, without scaling.
4. **Intake.** The Assistant asks what it needs in one round: what the part is for, whether to print the scan as it is or model a new part, the material, the dimensions that must be exact, and the printer.
5. **Modeling.** The Assistant writes a design document for the target printer; the CAD worker builds it into a version: STEP, STL, 3MF, a 3D preview and renders, with key dimensions. A part larger than the target's build volume is split into pieces that fit, with joints.
6. **Review.** The app shows the version in 3D with its key dimensions, and its pieces if it is split. The person asks for changes in the chat; each change is a new version.
7. **Approval.** The person approves a version for printing with a human-only tap.
8. **Print.** The Assistant slices the approved version, or each piece, for a printer with the user's slicer and that printer's effective profile; the print job then follows the existing path: the approval policy, the G-code scan and the bridge's gate.

Along the way the Assistant keeps the project's notes (`projects.md`, "Notes"): it reads them before it starts, and records what it learns that lasts (a confirmed dimension, the material, how a print fitted).

A design from a **description and measurements** goes straight to intake: it needs no GPU and no engine pack, on any PC. A design from an **uploaded model** (STL, 3MF, OBJ or PLY, or STEP) skips capture and reconstruction.

## Capture
### The scale card
A printed card with **CCTag** markers (AliceVision's own circular markers, MPL-2.0; ADR-0034) of known size and position. It gives the reconstruction its scale in millimetres and the ground plane. The engine pack finds the markers itself, in its feature extraction, and scales the reconstruction to them (`sfmTransform` with the markers' positions); no OpenCV ships. The card is only for scans, so it matters only where the engine pack is installed: without it, scans are off and nothing asks for the card.

**Layout, version 1.** All sizes in mm, in the card's own coordinates: origin at the frame's outer bottom-left corner, X to the right along the bottom row, Y up the page. 12 markers from CCTag's three-ring bank (`cctag3`), IDs 0–11, each a circle 30 mm across (its outer ring), in a frame 180 × 240 mm with a free area of 120 × 180 mm in the middle for the object. **Marker size (P1-06).** 30 mm stays: it is the largest that fits 12 markers round the free area within the frame, which fits A4 and Letter with 10 mm margins. From about 50 cm, with a typical phone's main camera (about 70° across the long side), a 4000 px photo gives about 5.5 px per mm: a marker is about 165 px across and its thinnest ring (5 % of its radius, 0.75 mm) about 4 px; at the `draft` working size (2000 px) these halve. Detection on real photos is to confirm on the first real run with the P1-15 engine pack (P1-06 could not run one); if markers are missed at 2000 px, `draft` keeps its features at full size.

| Marker IDs | Centre of each (x, y) |
|---|---|
| 0, 1, 2, 3 (bottom row) | (15, 15), (65, 15), (115, 15), (165, 15) |
| 4, 5, 6, 7 (top row) | (15, 225), (65, 225), (115, 225), (165, 225) |
| 8, 9 (left column) | (15, 85), (15, 155) |
| 10, 11 (right column) | (165, 85), (165, 155) |

Each marker gives one point, its centre, at Z = 0. Below the frame the card prints a **100 mm check bar** and the words "Refab scale card v1. Print at 100 % (actual size). This bar must measure 100 mm." Nothing else on the page is black.

**The PDF.** One layout, two pages sizes: `a4` and `letter`, the frame centred, at least 10 mm from every edge. Each marker is drawn as CCTag's own generator draws it: a black disc of the outer radius, then five discs, white and black in turn, of the radii CCTag's `cctag3.txt` gives its ID (out of 100). The check bar (100 × 4 mm, black) starts at the frame's left edge, 4 mm below the frame, with the words to its right; above the frame a grey line credits the markers ("Markers: CCTag cctag3, MPL-2.0"); a light grey dashed outline marks the free area. P1-06 generates both with `python -m refab_workers.photogrammetry.scale_card` (no dependency: the PDF is written directly, with vector circles and the standard Helvetica font), from the layout table and CCTag's `cctag3.txt` (MPL-2.0, kept with its licence beside the PDFs in `services/workers/src/refab_workers/photogrammetry/scale_card/`), commits them, and checks in a test that the PDF's marker centres, radii and check bar equal the table; the server embeds them (`include_bytes!`, P1-18) and serves `GET /v1/scale-card.pdf?paper=a4|letter` (`jobs-api.md`, "Designs"), the same bytes as the committed files.

**How the person gets it.**
- Before the first scan, the Assistant says the scan needs the printed card and places the capture card, whose first step is "Print the scale card": `Open the scale card` (the app fetches the PDF over the paired connection and opens Android's print or share sheet), and `I have it`.
- The card asks the person to measure the check bar with a ruler and enter what it measures (default 100 mm, accepted 90–110 mm). A printer that scaled the page to fit is corrected this way: every card position is multiplied by `scale_bar_mm / 100` before the reconstruction is scaled to it.
- The tray offers `Print the scale card` too, which opens the same PDF on the PC.
- The card is reused for every scan; the capture card skips the print step after the first scan but keeps the check bar question.

### Taking the photos
Guidance the capture card shows (P1-11), and the Assistant repeats when asked:
- Lay the card flat on a table and put the object on its free middle area; if it does not fit, right beside the card. Nothing moves during the capture: move the phone round the object, never the object or the card.
- Even, bright light without hard shadows; no flash. Matte, opaque objects with some texture work best. Shiny, transparent, very dark or plain objects reconstruct badly.
- Walk round the object in a ring about 30° above the table, one photo every 15° or so (about 24), then a second ring about 60° above (about 24), then a few from straight above: **40–60 photos** are recommended, 20 at least, 200 at most.
- Keep the object about half the frame, the card in view in most photos, the photo sharp, and the zoom the same throughout.
- The underside is not captured; it is closed flat where the object stands on the card.

The card shows the photo count and two rings of 24 segments (the 30° and 60° rings), filled from the phone's compass heading and tilt at each photo, so the person sees what is missing. Photos may be removed before finishing.

**Photo rules.** JPEG; the long edge 1600–8192 px (the app takes each photo at the camera's largest picture size whose long edge is 1600–4096 px, so it never scales or re-encodes a photo; a camera that offers no such size takes its default, and the server checks it); at most 20 MiB. The app keeps the EXIF camera fields (focal length helps the reconstruction) and removes location fields before upload: it empties the Exif GPS directory in place and drops any XMP segment. The server checks format, size and dimensions from the JPEG header on upload (`bad_photo`) and stores each photo as a file (role `photo`) in the design's project folder (`projects.md`). Photos go over HTTPS on the paired connection only (`POST /v1/designs/{design_id}/photos`, a person's route), never through the socket or the Assistant.

**Finishing.** `Done` in the capture card (`POST /v1/designs/{design_id}/capture/finish`, with the check bar's length) needs at least 20 photos (`not_enough_photos`) and the engine pack (`engine_missing`), and moves the design to `reconstructing`.

## Compute tiers
The PC's graphics decide how a scan is reconstructed. Nothing else depends on the tier: modeling, measuring, the measurements path and uploaded models run on the CPU everywhere.

| Tier | When | Scans |
|---|---|---|
| `cuda` | An NVIDIA GPU with at least the engine pack's minimum compute capability and driver CUDA version (`engine.json`), and at least 4 GiB of video memory (to confirm in P1-06) | The `full` pipeline, full quality |
| `other_gpu` | Any other hardware GPU: AMD, Intel, or an NVIDIA GPU below the minimum | **Today the CPU tier's `draft` pipeline.** No allowed engine computes depth maps on AMD or Intel GPUs on Windows (ADR-0034). Detection still reports the card, so the tier rises when an engine pack lists a `full` pipeline for `other_gpu` |
| `cpu` | No hardware GPU (only Microsoft's Basic Render Driver), or detection failed | The `draft` pipeline: coarse |

Order: `cuda` > `other_gpu` > `cpu`. The three tiers stay in the API so that the person sees what their PC has and so that a later engine can raise `other_gpu` without a change to the API.

### Detection
The worker host (P1-04) detects the tier when the server starts (in the background: until it finishes, `detecting` is true and scans wait), when a person asks (`POST /v1/compute/detect`), and when the engine pack changes.
- **Adapters:** DXGI (`CreateDXGIFactory1`, `EnumAdapters1`): vendor ID (`0x10DE` NVIDIA, `0x1002` AMD, `0x8086` Intel), name, dedicated video memory, LUID. Software adapters (`DXGI_ADAPTER_FLAG_SOFTWARE`, vendor `0x1414`) are skipped.
- **NVIDIA:** NVML from the installed NVIDIA driver (`nvml.dll`, loaded at run time; Refab never ships it): the driver's CUDA version and, per GPU, compute capability, memory and PCI bus ID, matched to the DXGI adapters. The GPU used is the qualifying one with the highest compute capability, then the most memory.
- **Result:** the `detected_tier` is the highest tier the hardware supports; the pipeline a scan runs is then the engine pack's for that tier (`worker-protocol.md`, "The engine pack and compute tier inputs"), which today is `draft` on the CPU for `other_gpu`. Without an engine pack the tier is still detected from the hardware alone (against the defaults in `docs/research/gpu-tiers.md`), and scans are unavailable.
- Detection takes at most 5 s; a failure or a time-out gives `cpu` and records the error. It never stops the server from starting.
- P1-04 tests detection from injected adapter lists (CUDA, AMD, Intel, none).

### A pinned lower tier
A person can pin a lower tier, for a bad driver or a GPU busy with something else: `pinned_tier` is `null` (no pin), `other_gpu` or `cpu`, and works as a ceiling: `effective_tier` is the lower of `detected_tier` and `pinned_tier`. A run takes the effective tier when it starts.

The pin is set in the tray, or in the app's Settings, or from a human-only card in the chat (`ComputeTierCard`, `app-socket.md`), all through `PUT /v1/compute/pin` (`jobs-api.md`, "Designs"), a person's route: an agent gets `403 human_only`. It is not a safety setting (it can only make scans slower and coarser), but keeping it out of agents' reach is simpler than reasoning about what an agent could do with it, and the person is the one who knows the GPU is busy. Agents read it (`get_compute_status`). The worker host stores it in SQLite, not yet as a `refab-config` layer (like the Assistant's settings, `configuration.md`, "Assistant"); each change is written to the activity log with the old and new values.

**Shown to people:** the tray shows the tier, the GPU's name, the pin, the engine pack (installed and its version, or `Add the scan engine`) and the workers (the running run's stage and progress, and how many wait). The app shows the tier and the pin in Settings, and the Assistant says what the tier means for a scan.

## Reconstruction
The photogrammetry worker (P1-06) runs AliceVision's command-line programs from the engine pack, one stage at a time, as `worker-protocol.md` describes (`photogrammetry.reconstruct`). The engine pack is our own CI build of AliceVision 3.3.x (P1-15, ADR-0034): optional, without SuiteSparse, OpenCV, ONNX or FFmpeg, with CCTag and CUDA. The program names and options below are P1-06's, from AliceVision 3.3.7's command lines as Meshroom's node definitions give them; they are not yet run against the P1-15 pack (the first real run confirms them). Every program writes SfM data as JSON (`.sfm`), never Alembic, and its output goes to a log file in `tmp/`, never to the worker's standard output. The worker sets `ALICEVISION_ROOT` to the pack (for the colour configuration) and passes the pack's `share/aliceVision/cameraSensors.db`.

| Stage | `full` (CUDA) | `draft` (CPU) |
|---|---|---|
| `camera_init` | `aliceVision_cameraInit` (camera intrinsics from EXIF, the engine pack's `cameraSensors.db`) | same |
| `features` | `aliceVision_featureExtraction --describerTypes dspsift,cctag3`: DSP-SIFT (Meshroom's default SIFT; on the GPU with PopSift, `--forceCpuExtraction 0`) and the card's markers, in blocks of photos (`--rangeStart`, `--rangeSize`) for progress | same, on the CPU (`--forceCpuExtraction 1`) |
| `card_check` | The worker reads the `cctag3` descriptors (a marker's ID is the one byte of its descriptor that is 255, as AliceVision's `getCCTagId` reads it; IDs 0–11 are the card's): fewer than 8 photos, or fewer than 30 % of them, showing at least 2 markers is `scale_card_not_found`, before any long stage (thresholds as drafted; to confirm on real scans) | same |
| `image_matching`, `feature_matching` | `aliceVision_imageMatching --method Exhaustive` (the pack has no vocabulary tree), `aliceVision_featureMatching` | same |
| `sfm` | `aliceVision_incrementalSfM`: camera poses and sparse points, the markers' centres among them. Fewer than 60 % of the photos, or fewer than 15, placed is `too_few_photos_registered` | same |
| `scale` | `aliceVision_sfmTransform --method from_markers --markers <id>:<x>,<y>,0 …` with the markers' card positions (multiplied by `scale_bar_mm / 100`): the scene is scaled to mm and moved into the card's frame (origin at the card's origin, X along its bottom row, Z up from its plane). Fewer than 4 markers placed, or spanning less than 100 mm on the card, is `scale_card_not_found`, checked before `sfmTransform` runs. The worker writes the cameras and the placed markers from the scaled SfM file itself (the pack holds no `convertSfMFormat`), names each marker landmark by the ID of the descriptors its observations point at (the most observed landmark per ID), and takes `mm_per_unit` as the median ratio of the placed cameras' pairwise distances after and before | same |
| `dense_prep`, `depth_maps`, `depth_filter` | `aliceVision_prepareDenseScene`, `aliceVision_depthMapEstimation` (CUDA), `aliceVision_depthMapFiltering` | skipped |
| `meshing` | `aliceVision_meshing` from the depth maps, to OBJ | `aliceVision_meshing` from the sparse points only (no `--depthMapsFolder`), to OBJ |
| `mesh_filter` | `aliceVision_meshFiltering` | same |
| `export` | The worker converts the filtered OBJ to a binary PLY of triangles (polygons fanned), in mm in the card's frame; no texturing | same |

Photos are worked on at a long edge of at most 3200 px (`full`) or 2000 px (`draft`), or `max_image_px` when it is lower. The files are not resized (no image library ships in the worker, and the pack has no image-processing program): the worker reads each photo's size from its JPEG header and takes the smallest power of two `f` that brings the largest long edge within the limit; features are extracted at `--describerQuality` `normal` (`f` = 1), `medium` (2) or `low` (4 or more), which start SIFT's pyramid at full, half or a quarter size, and depth maps at `--downscale` max(2, `f`). A photo that is not a JPEG with a readable size is `input_invalid`. Expected time for 40 photos on `cuda`: about 10–20 minutes (to confirm in P1-06). **The `draft` pipeline's time and accuracy are unmeasured** (bundle adjustment without SuiteSparse is slower, by how much is unknown): to measure (P1-06) on the test scans, and until then the Assistant gives no number.

**GPU failure.** If a GPU stage fails (`gpu_failed`: a CUDA error, out of GPU memory, a driver fault), the run is done again once on the `draft` pipeline on the CPU (`worker-protocol.md`, "Retries and idempotency"). The GPU stages are those of a `full` run: `features` (PopSift), `depth_maps` and `depth_filter`; any of them ending with a non-zero exit or a crash is `gpu_failed`, whatever it printed, since the CPU run is the one retry worth making. Any other stage, and every stage of a `draft` run, fails with `engine_failed`. The worker never retries by itself; the worker host starts the CPU run, at the `draft` size: it lowers `max_image_px` to 2000 when it was higher (P1-18). The design records it (`scan.fell_back`), and the Assistant says the scan was made on the processor and is coarser.

**No engine pack.** Scans are off: `create_design` with `source: photos` is refused (`engine_missing`), the scale card is not needed, and the Assistant offers the other two sources and the tray's `Add the scan engine`. The worker checks the pack again when a run starts (no `engine`, an unreadable `engine.json`, a `build` other than `refab`, a program the pipeline runs or the camera sensor database missing) and ends with `engine_missing` and the message "The scan engine is not installed on this PC. Add it from the Refab tray (Add the scan engine), or design from measurements or a model file.", which the Assistant can pass on as it is. From W-11 (ADR-0060 item 3) there is no `Add the scan engine` button: the refusal of `create_design` or `capture/finish` marks the engine wanted and the tray downloads it by itself (`desktop-app.md`, "Automatic upkeep"); the refusal's message says so, with the download's progress when known (`Refab is adding the scan engine now (a one-time download). Try again in a few minutes, or design from measurements or a model file.`), and the `ComputeTierCard` shows the progress.

## Mesh cleanup and scaling
The mesh worker (P1-07; `mesh.clean_scale`), with permissive libraries only (trimesh, manifold3d, NumPy, SciPy; ADR-0032, ADR-0034). The mesh comes from the engine pack already in mm in the card's frame; the mesh worker checks that scale, it does not make it.

### Checking the scale
From the placed markers (`markers`: each marker's card position and its reconstructed centre, both in mm after the `scale` stage, and the scale factor `sfmTransform` applied as `mm_per_unit`):
- `markers_used`: the markers placed (at least 4, spanning at least 100 mm; else `scale_card_not_found`).
- `pair_spread_pct`: for every pair of markers at least 40 mm apart on the card, the ratio of their card distance to their reconstructed distance; the median absolute deviation of the ratios, as a percentage of the median.
- `scale_error_pct`: how far the median of those ratios is from 1, as a percentage. The engine pack fitted the scale to the same markers, so it is near 0; a larger value means the mesh is not in mm (a wrong `mm_per_unit`, a scaled card that was not corrected). It is not in the result's `data`, only in the refusal's `detail`.
- `plane_rms_mm`: the reconstructed centres' RMS distance from their best-fit plane (the card should be flat).
- **Confidence**: the best band whose every limit holds; the spread limit applies to both `pair_spread_pct` and `scale_error_pct` (thresholds to confirm on real test scans; P1-07 checked them only on synthetic markers):

| Confidence | Markers used | Spread | Plane RMS |
|---|---|---|---|
| `high` | ≥ 8 | ≤ 0.5 % | ≤ 0.3 mm |
| `medium` | ≥ 4 | ≤ 1.5 % | ≤ 1 mm |
| `low` (warning `low_scale_confidence`) | ≥ 4 | ≤ 3 % | ≤ 2 mm |
| refused (`scale_inconsistent`) | | > 3 % | or > 2 mm |

A refusal's `detail` holds `markers_used`, `pair_spread_pct`, `scale_error_pct` and `plane_rms_mm` (`scale_inconsistent`), or `markers_used` and `span_mm` (`scale_card_not_found`).

The target is the P1 exit criterion: within 1 mm on a 50 mm feature on the `cuda` tier with `high` confidence; the card's actual accuracy is to confirm in P1-07, and the `draft` pipeline's is to measure (P1-06). The Assistant reports the confidence, and before designing a part that must fit, asks the person to measure one dimension with calipers and compares it with `measure_model`; the person's measurements go into intake as `key_dimensions` and are the ones the design uses.

### Ground, repair and outputs
1. **Frame:** the mesh is already in the card's coordinates, in mm, with the card's plane at Z = 0. If more of its surface lies below the plane (Z ≤ −0.6 mm) than above it (Z ≥ 0.6 mm), the plane's normal points away from the cameras and the worker turns the mesh over: 180° about the line Z = 0 through the middle of the placed markers' Y range, parallel to X (`y → 2·y_mid − y`, `z → −z`), so X still runs along the card's bottom row. (The markers carry no camera positions, so which side the object is on stands in for them.)
2. **Ground:** faces lying entirely at or below Z = 0.6 mm are removed (the card, the table and the noise on them; to confirm on real scans); then the pieces connected by edges are found, the largest by area is kept, and every piece under 1 % of its area is dropped (`components_removed` counts them). Nothing above the card's plane (no face reaches above 0.6 mm): `mesh_empty`. An object that does not stand on the card (what is left starts more than 5 mm above Z = 0, so the card's plane is not under it): `ground_not_found`.
3. **Repair:** coincident vertices are merged, faces on an edge shared by more than two faces are removed (they become holes), and the faces are wound consistently. A hole whose vertices lie mostly at or below 0.6 mm is the open bottom: it is walled straight down to Z = 0 and every such hole is closed by one flat cap at Z = 0, so a part with a hole through it (a tube) keeps it. Every other hole is filled flat across its best-fit plane (`holes_filled` counts them), and each closed piece is turned to face outward. The result must be a closed, oriented manifold (manifold3d's check), else `repair_failed`.
4. **Outputs:** `clean` (STL, at most `target_faces`, default 500 000 triangles), `cad_mesh` (at most `cad_faces`, default 20 000 triangles, for `import` in a CAD build), `preview` (GLB, at most 100 000 triangles, for the 3D preview) and the renders, with the bounding box, volume and scale report. Fewer triangles are reached by manifold3d's simplification, which keeps the mesh closed and moves no surface further than it must. The design's **scan** is these files and numbers, stored in the project's `scans/` and `renders/` folders.

An **uploaded model** (`mesh.prepare`, or `cad.inspect` for STEP) is repaired and measured the same way, with no scaling and no ground removal (every hole is filled flat, none is the bottom, and no piece is dropped); a model that looks like it is in inches or metres (`units_suspect`) makes the Assistant ask the person. A model that cannot be made watertight is not refused: its outputs are the model as it is (fewer triangles by merging nearby vertices instead), `watertight` is false, and the warning `not_watertight` says its volume is approximate.

## Intake
Once the design has a scan or a model, or straight away for a description, it waits in `intake` for the answers the Assistant needs. The server holds a fixed list of questions per source; `get_design` shows them with what has been answered:

| `key` | Question | Sources | Required |
|---|---|---|---|
| `purpose` | What is the part for, and what does it attach to or hold? | all | yes |
| `mode` | Print it as it is (`replicate`), model a clean new part from it (`remodel`), or change it (`modify`)? | photos, model | yes |
| `material` | Which material? (`PLA`, `PETG`, `ABS`, `ASA`, `TPU`, another name, or `unknown`) | all | yes |
| `key_dimensions` | Which dimensions must be exact, and their values? | all | yes for a description (at least one); otherwise no |
| `printer_id` | Which printer will print it? (the target printer, below) | all | no |
| `notes` | Anything else? | all | no |

The Assistant asks in one round where it can, offers sensible defaults (the project's notes often answer some questions already), and records only what the person said or confirmed (`answer_intake`). Each `key_dimensions` entry is `{name, value_mm, tolerance_mm?, source: "person" | "measured"}`. The first revision is refused until every required answer is in (`intake_incomplete`).

## The target printer
The design is made for one printer, its **target**, through that printer's effective profile (`printers-api.md`: each value is the person's, else what the printer reported, else the catalog profile's; M1-22).
- **Which printer.** The intake's `printer_id`, if the person chose one (`chosen: "intake"`). If not, the printer with the **largest build volume** among the install's printers (by volume, then by the largest footprint; `chosen: "largest"`), and the Assistant says so: "No printer chosen yet, so I'm designing for the largest one, the <name> (<x> × <y> × <z> mm)." With no printer whose build volume is known, there is no target: the design is built whole and nothing is split (`target: null`).
- **What it gives the build** (`worker-protocol.md`, `cad.build`, `target`): the build volume in mm, the nozzle diameter, and the hole clearance: the printer's saved value for the intake's material (`save_calibration`), else 0.2 mm.
- The server resolves the target when it starts each build, so a version records the profile it was built against (`target` on the version, `mcp-tools.md`). Changing the intake's `printer_id`, or the printer's profile, affects later versions only.

## Modeling
The Assistant (or an agent on the PC) writes a design document (`design-document.md`) and submits it with `update_design`; the server checks it, stores it as the next version and starts a `cad.build` run (`worker-protocol.md`) against the target. The model never writes code that runs (`safety-policy.md`, "Designs (P1)").
- `replicate`: a mesh-only document, one `import` of `design_scan` (or `design_model`). It is built on the mesh path, without the CAD kernel, and has no STEP.
- `remodel`: a parametric document from intake's dimensions and `measure_model`'s sections (holes, outlines); the scan is only a reference.
- `modify`: an `import` of the scan or the model plus features (a hole, a boss, a cut). A scan imported into the CAD kernel is the 20 000-triangle `cad_mesh`, so fine detail is lost; the Assistant says so.

**Design guidance** for the Assistant, given with the schema (`get_design_schema`): for FDM, holes larger than the pin or screw by the target's hole clearance (0.2–0.4 mm without one), walls at least 1.2 mm or three times the target's nozzle diameter, overhangs within 45° or chamfered, a flat face on the bed, and key dimensions as parameters with `key: true`.

**A part larger than the target.** When a built version does not fit the target's build volume in any orientation turned by multiples of 90° (`fits_target: false`), the Assistant explains it to the person and proposes a split: where to cut (`auto`, or planes it chooses, e.g. through a thin section away from the key dimensions), the joint (pins by default; dowels for a part that takes load across the cut; a dovetail for a flat panel), and the clearance. With the person's agreement it submits a revision with a `split` (`design-document.md`, "Split"). The worker cuts the finished part into at most 16 pieces that fit with a 5 mm margin, adds the joints with the clearance, and turns each piece to print. The Assistant never splits without telling the person, and says how many pieces there are and how they join.

A build that succeeds makes the version `built`, with its files in the project's `cad/`, `models/` and `renders/` folders (STEP unless mesh-only, STL, 3MF, GLB, renders; with a split, one STL per piece and a `plate` 3MF), key dimensions, bounding box, volume, `target`, `fits_target` and `pieces` (each with its size and whether it fits). A build that fails makes it `build_failed`, with the errors; the Assistant reads them (`get_design`) and submits a corrected revision. The errors are the CAD worker's `detail.errors` (`design-document.md`, "Checking and refusal": `code`, `path`, `feature_id`, `message`), so the Assistant knows which feature to fix. They are the worker's words, so the server treats them as untrusted text: at most 20; a `code` outside the design error codes, a `path` that is not a JSON Pointer of at most 256 characters into the document, or a `feature_id` that is not a valid name drops that field (an unknown code becomes the run's code, a bad path `""`, a bad feature none); a `message` is one line of at most 300 characters, with secrets masked and anything that looks like a file path replaced by `[path]`. A run that ends without `detail.errors` (a time limit, a crash) gives one error with the run's code and message, path `""`.

## Review
- The Assistant calls `render_preview`; the app shows the **3D preview card** (`DesignPreview`): the version's GLB in 3D (three.js, MIT), its key dimensions and bounding box, its renders, the target printer and whether it fits, and for a split each piece (shown apart, numbered, with its size and how it joins). The app pins the human-only `Approve for printing` button to it for the latest built version.
- The person asks for changes in the chat ("deeper grip grooves", "add a gusset", "cut it somewhere else"); the Assistant revises with `update_design` (new parameter values, a patch, or a new document), and each revision is a new version with its own preview. The preview always says which version it shows.
- **A split is reviewed before printing**: the person approves the version with its pieces, or asks for another split. A piece that does not fit (`piece_too_large`, from a `planes` split) is shown in red and the Assistant says so.
- `measure_model` measures the scan, the uploaded model or a built version (bounding box, volume, sections with holes, thickness along a line), so the Assistant can check a dimension before the person approves.

## Approval of a design version
- **Human-only** (`safety-policy.md`, "Designs (P1)"): the person taps `Approve for printing` (`ApproveDesignButton`, `app-socket.md`), which calls `POST /v1/design-versions/{version_id}/approve` with the phone's credential (the route takes the tray's too). No tool approves a design version, and the route answers an agent `403 human_only`.
- Only the design's latest version, `built`, while the design is in `review` (`version_not_latest`, `version_not_built`, `design_not_in_review`). The approval records the person, the time and the SHA-256 of every design output of the version (below), under its name: `step`, `stl`, `threemf`, `piece_<n>` for each piece's STL, and `plate`. Each is the hash the file's record has at the approval, recorded only if it is still the hash the build made; an output that is missing or changed since its build is not recorded, so it can never be sliced (the person asks for a new version).
- **Design outputs.** A version's model files, the ones a slicer could take (its STEP, STL, 3MF, each piece's STL and the plate), are its *design outputs*. The server links each one to its version by file ID when the version is stored (the `design_outputs` table, migration `0012_design_outputs`), with the hash the build made it with. A model file a project's manifest lists as made for a design version (`from.kind: design_version`, an imported project's for one) is linked to that version too, when the project is stored or read; a manifest can add a link but never an approval. The link is kept for good, even when the design is abandoned or its project deleted, and is never removed or changed by a file's name, path or role, so a design output can never pass for a plain uploaded file. A file whose SHA-256 equals an output's, as built or as approved, is treated as a design output too: uploading a copy of one does not make it plain.
- An approval stays with its version. A later revision is a new version and needs its own approval; the earlier approved version can still be sliced. An approval is not withdrawn in v1 (the person abandons the design instead), except by migration `0012_design_outputs` and by a re-read of its project's folder that finds one of its design outputs changed (both below). An approval never travels: a project imported or re-read from its folder comes back with its versions `built` (`projects.md`).
- **A design output changed in the project's folder** (by hand or by a program on the PC, with the manifest's hash changed to match, so the folder is re-read, `projects.md`, "The manifest") withdraws the approval of its version: the re-read keeps a version approved only if the index held it approved and **every** design output linked to it (its STEP, STL, 3MF, each piece's STL and the plate) is still in the folder with the hash the approval recorded, and no model file the manifest newly lists for that version has appeared. Otherwise the version **needs approval again**, everywhere at once, with the same reset as migration `0012_design_outputs` (below): it goes back to `built` and its approval is dropped, in the design service (the version, and the recorded hashes of its outputs), in the index and in the manifest; a design in `approved` with no approved version left goes back to `review` with `state_reason` `reapproval_needed` ("A model file of the approved version changed in its project folder: a person approves it again."), a `system` transition (`job-lifecycle.md`); each reset is in the activity log (`design.approval_reset` with the version, and `design.state_changed`). A version the index held approved but that the edited manifest no longer marks approved is reset the same way: a manifest can withdraw an approval, never bring one. Slicing was refused already (the file's hash is not the recorded one); the reset makes the design's state say so. The person checks the design and approves its latest version again with the human-only `Approve for printing`; an older version reset this way is printed only through a new version.
- **Approvals made before migration `0012_design_outputs`** recorded no hash for the plate or the STEP, nor for a file whose record was missing at the time. The migration records each output of an approved version whose file is still present and unchanged: its hash equals the one the approval recorded, or, where the approval recorded none, the one the build made (kept with the build's worker run). If any output of a version fails this, or its build's hash is no longer known, the version needs approval again: it goes back to `built` and its approval is dropped, in the database and, at the next start, in the project's manifest (the start re-reads that project's folder, `projects.md`); a design in `approved` that has no approved version left goes back to `review` (`job-lifecycle.md`), so the person can approve its latest version again; an older version reset this way is printed only through a new version. Each reset is in the activity log (`design.approval_reset`, with the version). Nothing is ever approved by the migration that the person had not approved.
- **The version JSON** (`DesignVersion`, `mcp-tools.md`) shows the approval as `approved: {by, at, hashes}`: `hashes` maps each recorded output's name (`step`, `stl`, `threemf`, `plate`, `piece_<n>`) to the SHA-256 the approval recorded for it, so the app and agents can see exactly which files the person approved; an output missing from it was not recorded and cannot be sliced. Hashes are not secrets.
- **What it means:** the person accepts this shape, and its pieces, for printing. It is not an approval to print: each print job made from it still needs its own approval under the printer's approval mode, the G-code scan and the bridge's gate, like any print.

## Slicing and printing
- `slice` (`mcp-tools.md`, scope `prepare`) with a `printer_id` and an approved design version (with a `piece` for one piece of a split, or the whole `plate`), or an uploaded model file, creates a print job and slices it with the slicer the user installed (OrcaSlicer or PrusaSlicer), unmodified, through its command line (P1-10; ADR-0028). Refab never bundles or downloads a slicer; with none installed, `slice` answers `slicer_missing` at once and says so.
- **The slicer gets the effective profile of the printer the job is for** (`printers-api.md`): build volume, nozzle diameter, and the material and quality presets (`configuration.md`, "Slicing presets"). A model, piece or plate that does not fit that printer's build volume is refused (`model_too_large`), before the slicer runs. **Slicing per piece:** a split version's plate can be larger than the printer even when every piece fits it. Its refusal says so with its own code, `plate_too_large`, naming the pieces; the Assistant then slices each piece on its own (`slice` with `piece`), one job per piece, rather than the plate, and tells the person it will print in n jobs. Each piece is still a design output the approval recorded, so nothing about approval changes. Slicing for a printer other than the target is allowed; the Assistant says when the target differs.
- A design version must be approved (`design_not_approved`). **Slicing any design output is refused with `design_not_approved` unless its version is `approved` and the file's current SHA-256 equals the one the approval recorded for it**, however the file is reached: by design, version and piece (`slice`), or by `file_id` (`slice`, `POST /v1/jobs`, `queue_job`). A copy (a file with an output's hash, above) is accepted only where an approved version recorded that hash for an output. So the design's own files, each piece and the plate included, never skip the person's approval, and a file changed after the approval is refused. A model that is not a design output (one a person or an agent uploaded) is sliced as in M1: the print approval is what protects the printer.
- The job goes `draft → slicing → ready` (`job-lifecycle.md`), belongs to the design's project, and references the design version, the piece and the G-code's hash; the G-code is stored in the project's `gcode/` folder. `get_slice` gives time, filament and the temperatures the G-code sets; the Assistant shows the slice summary.
- A split prints as one job per piece (or one for the plate where it fits); the Assistant offers to queue them, each its own job with its own approval.
- Then `request_print`, exactly as for any job: the server's policy, the approval card (or auto-approve within its limits), bed-clear, the approval token, and the bridge's gate with its G-code scan.
- After a print, the Assistant asks how it fitted and records the answer as a project note.

## Errors and retries
Workers retry what can succeed by itself (`worker-protocol.md`, "Retries and idempotency"). What is left reaches the design:

| Error | The design | What the Assistant tells the person |
|---|---|---|
| `engine_missing` | `create_design` refused | Scans need the optional scan engine; add it from the tray on the PC. Meanwhile it can design from measurements or a model file. |
| `not_enough_photos` | stays `capturing` | At least 20 photos; 40–60 is better. |
| `scale_card_not_found`, `mesh_empty`, `ground_not_found` | back to `capturing` (`more_photos_needed`) | The card or the object was not seen well enough: more photos with the card in view, the card flat, the object on it. |
| `too_few_photos_registered` | back to `capturing` (`more_photos_needed`) | Not enough overlap: more photos, closer together, in the two rings. |
| `scale_inconsistent` | back to `capturing` (`more_photos_needed`) | The card seems to have moved or bent: flatten it, keep it still, and add photos; or start a new design. |
| `gpu_failed` | none (retried on the CPU) | The scan was made on the processor and is coarser. |
| `engine_failed`, `crashed`, `stalled`, `interrupted` after the retries; `repair_failed` | `failed` | The scan failed on this PC; a new design, or the measurements path. |
| `timed_out`, `memory_exceeded` | `failed` | Too much for this PC: try about 40 photos, or the measurements path. |
| `disk_full` | `failed` | Free some space on the PC's disk and try again. |
| `design_invalid` (from `update_design`) | unchanged; nothing stored | Nothing to the person: the Assistant corrects the document. |
| `geometry_failed` and the other build errors | the version `build_failed`; the design back where it was | Only if it cannot fix it: what could not be built. |
| `split_impossible` | the version `build_failed` | Even 16 pieces would not fit this printer: a larger printer, or a smaller part. |
| `split_no_target` | the version `build_failed` | Choose a printer (or set its build volume in its profile) so it can be split. |
| `busy` | unchanged | The PC is busy with other work; it will try again shortly. |
| `slicer_missing` | none | Install OrcaSlicer or PrusaSlicer on the PC. |
| `model_too_large` (from `slice`) | none | It does not fit that printer: split it, or slice it for a larger printer. |
| `plate_too_large` (from `slice`) | none | Nothing to the person but the plan: the Assistant slices each piece as its own job instead of the plate. |

A `failed` design is final; nothing retries it. The person starts a new one.

## Limits
| What | Limit |
|---|---|
| Designs not yet final, on the install | ≤ 20 (`too_many_designs`) |
| Designs per project | ≤ 20 (`too_many_designs`) |
| Photos per design | 20–200; each a JPEG of ≤ 20 MiB, long edge 1600–8192 px |
| Versions per design | ≤ 200 (`too_many_versions`) |
| Pieces of a split | ≤ 16, the dowels counting as one (`design-document.md`, "Limits") |
| An uploaded model for a design | the files limit (256 MiB); a mesh ≤ 2 000 000 triangles (`model_too_large`) |
| `description` | ≤ 4000 characters |
| Reconstructions at once on the PC | 1 (the heavy lane, `worker-protocol.md`) |
| A design document | `design-document.md`, "Limits" |
| Worker time, memory and disk | `worker-protocol.md`, "Tasks" and "Limits" |
| Files of a design | kept in its project until the person deletes the project (`projects.md`); nothing is deleted on its own. A worker run's own folder is removed when the run ends (`worker-protocol.md`, "A run's life") |

## What the Assistant says
Before a scan, the Assistant says what the PC's tier means, in words like these (from `get_compute_status`'s `scan_quality` and `message`), and never promises more:

| Situation | `scan_quality` | What it says |
|---|---|---|
| `cuda` | `full` | "Your PC has an NVIDIA graphics card Refab can use, so the scan will be full quality. With about 40 photos it takes 10–20 minutes." (time to confirm in P1-06) |
| `other_gpu` | `draft` | "Your PC's graphics card (AMD or Intel) can't be used for scans yet, so the scan runs on the processor: a coarse draft, fine for overall size and shape but not fine detail, and slower. For a part that must fit precisely, measuring it with calipers is usually better. Scan anyway, or design from measurements?" (no time is given until it is measured, P1-06) |
| `cpu` | `draft` | As above, beginning "Your PC has no graphics card Refab can use for scans". |
| A tier pinned below the detected one | as the pinned tier | Adds: "Scans are limited to the processor in Settings." |
| No engine pack | `unavailable` | "Scanning needs the optional scan engine, which isn't installed on this PC; you can add it from the Refab tray on the PC. Meanwhile I can design from a description and measurements, or from an STL or STEP file." |
| A scan that fell back to the CPU | | "Your graphics card had a problem, so I made the scan on the processor; it is coarser than usual." |
| A scan with `low` confidence | | "The scale is less certain than usual (the card was hard to see). Please measure one dimension with calipers so I can check." |
| No printer chosen | | "No printer chosen yet, so I'm designing for the largest one, the <name> (<x> × <y> × <z> mm)." |
| A part too large for the target | | "It's <x> × <y> × <z> mm, larger than the <name>'s <bx> × <by> × <bz> mm. I can split it into <n> pieces joined with <joint>; you'll see the pieces before anything prints." |

## Privacy
Photos, meshes, models, renders and the files of every version stay in the project's folder on the PC (`projects.md`), and leave it only when the person exports the project. The conversation still goes to the model API (ADR-0028), and with it what the Assistant writes and reads: the design document, intake answers, measurements, dimensions and the project's notes. Tool results carry file IDs and numbers, never images, so in v1 no photo, render or mesh is sent to the model. Whether the Assistant may look at renders, which would help it check a design, is the owner's decision (to confirm).

## Tests
P1-12 runs the P1 exit criteria end to end against the real server and workers with fake engines: a bracket from a description and measurements, sliced and approved; a scan of a known box with the scale card (fake engine pack outputs: a mesh in the card's frame and the placed markers) that comes out within the tolerance; a design document outside the schema refused; a worker that tries the network or runs past its limits; a part larger than a 220 × 220 × 250 mm target, split into pieces that each fit, approved and sliced per piece; a design with no printer chosen, made for the largest; and the owner's hardware checklist on their PC's tier. The other packages' tests are listed in `design-document.md`, `worker-protocol.md` and `projects.md`.

P1-24 (server): each design output (STL, 3MF, STEP, each piece's STL, the plate), sliced by `file_id` before the approval, is `design_not_approved`, and after it is sliced; a copy of an unapproved output uploaded again is refused; an output whose file changed after the approval is refused, by `file_id` and by design and piece; a plain upload slices as before; the approval records every output's hash; migration `0012_design_outputs` carries over an approval whose files are unchanged and resets one whose plate changed (the version `built`, the design `review`, the manifest re-read at the next start).

P1-25 (server, app): a project folder re-read after the plate, a piece or the STEP of an approved version was changed there (bytes and the manifest's hash) drops the approval and resets the version (`built`) and the design (`review`, `reapproval_needed`), with the transition and the activity entries, in the design service, the index and the manifest; slicing that output is still refused; the version JSON carries the recorded hashes; the app's 3D preview card and approval button say the design needs approval again, with the human-only button.
