# Photos → CAD (draft v0)

How a person goes from an object, a description or a model file to a printable part, on the PC (ADR-0031, ADR-0032): capture with the printed scale card, the compute tiers, reconstruction per tier, mesh cleanup and scaling, intake, modeling, review, approval of a design version, and the hand-off to slicing and printing. Everything runs on the user's PC; photos and models never leave it.

The other P1 specs:
- `design-document.md`: the JSON feature tree the Assistant writes and the CAD worker builds.
- `worker-protocol.md`: how the server runs the Python workers.
- `job-lifecycle.md`, "Design states": the design state machine, with actors.
- `mcp-tools.md`, "Design tools": the agent tools; `app-socket.md`, "Cards": the capture card, the 3D preview card and the human-only design approval; `jobs-api.md`, "Designs": the HTTP routes for the app and the tray.
- `safety-policy.md`, "Designs (P1)": the `design` scope, the human-only approval, and that no model-written code runs.

| Package | Builds |
|---|---|
| P1-03 | The worker messages and the design document as types in `packages/protocol` |
| P1-04 | The worker host and the compute tiers in the server |
| P1-05 | The Python worker runtime and its packaging |
| P1-06 | The photogrammetry worker (AliceVision) |
| P1-07 | The mesh worker: cleanup, repair, scale, measure; the scale card's PDF |
| P1-08 | The CAD worker: the design document on build123d |
| P1-09 | Designs in the server: state machine, versions, routes, design tools |
| P1-10 | Slicing with the user's installed slicer, `slice` and `get_slice` |
| P1-11 | The app's capture card, 3D preview card and design approval button |
| P1-12 | End-to-end tests and the owner's hardware checklist |

## The flow
A design starts in the chat, by a design tool (`create_design`), from one of three sources:

```
photos       capturing → reconstructing → cleaning ┐
model file   ─────────────────────────── cleaning ┤
description  ─────────────────────────────────────┴→ intake → modeling ⇄ review → approved
                                                                 (a revision is a new version)
approved version → slice (the user's slicer) → print job → the existing approval path → printer
```

1. **Photos.** The Assistant explains the scan for the PC's tier (see "What the Assistant says"), then places the capture card. The person prints the scale card once, puts the object on it and takes the photos in the card; they go to the PC over the paired connection.
2. **Reconstruction.** The photogrammetry worker turns the photos into a mesh with AliceVision, by the pipeline of the PC's compute tier.
3. **Cleanup and scaling.** The mesh worker scales the mesh from the scale card, removes the ground, repairs it and measures it. A model file the person uploaded is repaired and measured the same way, without scaling.
4. **Intake.** The Assistant asks what it needs in one round: what the part is for, whether to print the scan as it is or model a new part, the material, the dimensions that must be exact.
5. **Modeling.** The Assistant writes a design document; the CAD worker builds it into a version: STEP, STL, 3MF, a 3D preview and renders, with key dimensions.
6. **Review.** The app shows the version in 3D with its key dimensions. The person asks for changes in the chat; each change is a new version.
7. **Approval.** The person approves a version for printing with a human-only tap.
8. **Print.** The Assistant slices the approved version for a printer with the user's slicer; the print job then follows the existing path: the approval policy, the G-code scan and the bridge's gate.

A design from a **description and measurements** goes straight to intake: it needs no GPU and no engine pack, on any PC. A design from an **uploaded model** (STL, 3MF, OBJ or PLY, or STEP) skips capture and reconstruction.

## Capture
### The scale card
A printed card with ArUco markers of known size and position. It gives the reconstruction its scale in millimetres and the ground plane. ArUco detection is OpenCV's (`cv::aruco`, Apache-2.0 from OpenCV 4.5); which OpenCV build the workers ship, and that it carries no LGPL video libraries (the PyPI wheels bundle FFmpeg), is to confirm in P1-02.

**Layout, version 1.** All sizes in mm, in the card's own coordinates: origin at the outer bottom-left corner of marker 0, X to the right along the bottom row, Y up the page. 18 markers from OpenCV's `DICT_4X4_50`, IDs 0–17, each a 20 × 20 mm square (the outer edge of its black border), printed upright (its top edge towards +Y), in a frame 180 × 240 mm with a free area of 140 × 200 mm in the middle for the object.

| Marker IDs | Lower-left corner of each (x, y) |
|---|---|
| 0, 1, 2, 3, 4 (bottom row) | (0, 0), (40, 0), (80, 0), (120, 0), (160, 0) |
| 5, 6, 7, 8, 9 (top row) | (0, 220), (40, 220), (80, 220), (120, 220), (160, 220) |
| 10, 11, 12, 13 (left column) | (0, 44), (0, 88), (0, 132), (0, 176) |
| 14, 15, 16, 17 (right column) | (160, 44), (160, 88), (160, 132), (160, 176) |

A marker at (x, y) has its corners, in OpenCV's order, at 0: (x, y + 20), 1: (x + 20, y + 20), 2: (x + 20, y), 3: (x, y). Below the frame the card prints a **100 mm check bar** and the words "Refab scale card v1. Print at 100 % (actual size). This bar must measure 100 mm." Nothing else on the page is black.

**The PDF.** One layout, two pages sizes: `a4` and `letter`, the frame centred, at least 10 mm from every edge. P1-07 generates both from the layout table with a script in `services/workers`, commits them, and checks in a test that the PDF's marker positions equal the table; the server embeds them and serves `GET /v1/scale-card.pdf?paper=a4|letter` (`jobs-api.md`, "Designs").

**How the person gets it.**
- Before the first scan, the Assistant says the scan needs the printed card and places the capture card, whose first step is "Print the scale card": `Open the scale card` (the app fetches the PDF over the paired connection and opens Android's print or share sheet), and `I have it`.
- The card asks the person to measure the check bar with a ruler and enter what it measures (default 100 mm, accepted 90–110 mm). A printer that scaled the page to fit is corrected this way: every card distance is multiplied by `scale_bar_mm / 100`.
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

**Photo rules.** JPEG; the long edge 1600–8192 px (the app scales a larger camera photo down to 4096 px); at most 20 MiB. The app keeps the EXIF camera fields (focal length helps the reconstruction) and removes location fields before upload. The server checks format, size and dimensions from the JPEG header on upload (`bad_photo`) and stores each photo as a file (`photo`) of the design. Photos go over HTTPS on the paired connection only (`POST /v1/designs/{design_id}/photos`, a person's route), never through the socket or the Assistant.

**Finishing.** `Done` in the capture card (`POST /v1/designs/{design_id}/capture/finish`, with the check bar's length) needs at least 20 photos (`not_enough_photos`) and the engine pack (`engine_missing`), and moves the design to `reconstructing`.

## Compute tiers
The PC's graphics decide how a scan is reconstructed. Nothing else depends on the tier: modeling, measuring, the measurements path and uploaded models run on the CPU everywhere.

| Tier | When | Scans |
|---|---|---|
| `cuda` | An NVIDIA GPU with at least the engine pack's minimum compute capability and driver CUDA version (`engine.json`), and at least 4 GiB of video memory (to confirm in P1-06) | The `full` pipeline, full quality |
| `other_gpu` | Any other hardware GPU: AMD, Intel, or an NVIDIA GPU below the minimum | The engine pack's `full` pipeline for `other_gpu` if it has one (an OpenCL path that passed ADR-0032's checks); none has yet, so the `draft` pipeline on the CPU |
| `cpu` | No hardware GPU (only Microsoft's Basic Render Driver), or detection failed | The `draft` pipeline: coarse |

Order: `cuda` > `other_gpu` > `cpu`.

### Detection
The worker host (P1-04) detects the tier when the server starts (in the background: until it finishes, `detecting` is true and scans wait), when a person asks (`POST /v1/compute/detect`), and when the engine pack changes.
- **Adapters:** DXGI (`CreateDXGIFactory1`, `EnumAdapters1`): vendor ID (`0x10DE` NVIDIA, `0x1002` AMD, `0x8086` Intel), name, dedicated video memory, LUID. Software adapters (`DXGI_ADAPTER_FLAG_SOFTWARE`, vendor `0x1414`) are skipped.
- **NVIDIA:** NVML from the installed NVIDIA driver (`nvml.dll`, loaded at run time; Refab never ships it): the driver's CUDA version and, per GPU, compute capability, memory and PCI bus ID, matched to the DXGI adapters. The GPU used is the qualifying one with the highest compute capability, then the most memory.
- **Result:** the `detected_tier` is the highest tier the hardware and the installed engine pack support together; without an engine pack it is still detected from the hardware alone (against defaults to confirm in P1-02), and scans are unavailable.
- Detection takes at most 5 s; a failure or a time-out gives `cpu` and records the error. It never stops the server from starting.
- The crates or APIs and their licences are P1-02's research (`docs/research/gpu-tiers.md`, to confirm); P1-04 tests detection from injected adapter lists (CUDA, AMD, Intel, none).

### A pinned lower tier
A person can pin a lower tier, for a bad driver or a GPU busy with something else: `pinned_tier` is `null` (no pin), `other_gpu` or `cpu`, and works as a ceiling: `effective_tier` is the lower of `detected_tier` and `pinned_tier`. A run takes the effective tier when it starts.

The pin is set in the tray, or in the app's Settings, or from a human-only card in the chat (`ComputeTierCard`, `app-socket.md`), all through `PUT /v1/compute/pin` (`jobs-api.md`, "Designs"), a person's route: an agent gets `403 human_only`. It is not a safety setting (it can only make scans slower and coarser), but keeping it out of agents' reach is simpler than reasoning about what an agent could do with it, and the person is the one who knows the GPU is busy. Agents read it (`get_compute_status`). The worker host stores it in SQLite, not yet as a `refab-config` layer (like the Assistant's settings, `configuration.md`, "Assistant"); each change is written to the activity log with the old and new values.

**Shown to people:** the tray shows the tier, the GPU's name, the pin, the engine pack (installed and its version, or `Add the scan engine`) and the workers (the running run's stage and progress, and how many wait). The app shows the tier and the pin in Settings, and the Assistant says what the tier means for a scan.

## Reconstruction
The photogrammetry worker (P1-06) runs AliceVision's command-line programs from the engine pack, one stage at a time, as `worker-protocol.md` describes (`photogrammetry.reconstruct`). The program names below are AliceVision's current ones, to confirm against the release the engine pack ships (P1-02).

| Stage | `full` (CUDA) | `draft` (CPU) |
|---|---|---|
| `preflight` | The worker finds the scale card's markers in each photo (OpenCV ArUco). Fewer than 8 photos, or fewer than 30 % of them, showing at least 2 markers is `scale_card_not_found`, before any long stage (thresholds to confirm in P1-06) | same |
| `camera_init` | `aliceVision_cameraInit` (camera intrinsics from EXIF) | same |
| `features` | `aliceVision_featureExtraction` (SIFT, on the GPU) | same, on the CPU |
| `image_matching`, `feature_matching` | `aliceVision_imageMatching`, `aliceVision_featureMatching` | same |
| `sfm` | `aliceVision_incrementalSfM`: camera poses and sparse points. Fewer than 60 % of the photos, or fewer than 15, placed is `too_few_photos_registered` | same |
| `scale_points` | The worker exports the cameras (`aliceVision_convertSfMFormat`) and triangulates each marker corner seen in at least two placed photos | same |
| `dense_prep`, `depth_maps`, `depth_filter` | `aliceVision_prepareDenseScene`, `aliceVision_depthMapEstimation` (CUDA), `aliceVision_depthMapFiltering` | skipped |
| `meshing` | `aliceVision_meshing` from the depth maps | `aliceVision_meshing` from the sparse points only |
| `mesh_filter` | `aliceVision_meshFiltering` | same |
| `export` | The mesh as PLY; no texturing | same |

Photos are scaled down for the run to a long edge of 3200 px (`full`) or 2000 px (`draft`) (to confirm in P1-06). Expected times for 40 photos, to confirm in P1-06 on real PCs: about 10–20 minutes on `cuda`, 20–60 minutes on `draft`.

**GPU failure.** If a GPU stage fails (`gpu_failed`: a CUDA error, out of GPU memory, a driver fault), the run is done again once on the `draft` pipeline on the CPU (`worker-protocol.md`, "Retries and idempotency"). The design records it (`scan.fell_back`), and the Assistant says the scan was made on the processor and is coarser.

**No engine pack.** Scans are off: `create_design` with `source: photos` is refused (`engine_missing`) and the Assistant offers the other two sources and the tray's `Add the scan engine`.

## Mesh cleanup and scaling
The mesh worker (P1-07; `mesh.clean_scale`), with permissive libraries only (trimesh, manifold3d, NumPy, SciPy; ADR-0032).

### Scale
From the triangulated marker corners (`scale_points`), in the reconstruction's own units:
1. Card positions are the layout table's, multiplied by `scale_bar_mm / 100`.
2. For every pair of corners on different markers at least 40 mm apart on the card, the ratio of their card distance to their reconstructed distance. `mm_per_unit` is the median ratio.
3. At least 4 markers, spanning at least 100 mm, are needed (`scale_card_not_found`).

### Checking the scale
- `pair_spread_pct`: the median absolute deviation of the ratios, as a percentage of the median.
- `plane_rms_mm`: the scaled corners' RMS distance from their best-fit plane (the card should be flat).
- **Confidence** (thresholds to confirm in P1-07 on test scans):

| Confidence | Markers used | Spread | Plane RMS |
|---|---|---|---|
| `high` | ≥ 8 | ≤ 0.5 % | ≤ 0.3 mm |
| `medium` | ≥ 4 | ≤ 1.5 % | ≤ 1 mm |
| `low` (warning `low_scale_confidence`) | ≥ 4 | ≤ 3 % | ≤ 2 mm |
| refused (`scale_inconsistent`) | | > 3 % | > 2 mm |

The target is the P1 exit criterion: within 1 mm on a 50 mm feature on the `cuda` tier with `high` confidence. The Assistant reports the confidence, and before designing a part that must fit, asks the person to measure one dimension with calipers and compares it with `measure_model`; the person's measurements go into intake as `key_dimensions` and are the ones the design uses.

### Ground, repair and outputs
1. **Frame:** the mesh is moved into the card's coordinates, in mm: origin at the card's origin, X along its bottom row, Z up (the plane's normal on the cameras' side), the card's plane at Z = 0.
2. **Ground:** faces lying entirely at or below Z = 0.6 mm are removed (the card, the table and the noise on them; to confirm in P1-07); the largest connected part is kept, and pieces under 1 % of its area are dropped. No surface above the card's plane: `ground_not_found`; nothing left: `mesh_empty`.
3. **Repair:** small holes are filled, the open bottom is closed with a flat cap at Z = 0, and the mesh is made watertight and manifold (`repair_failed` if it cannot be).
4. **Outputs:** `clean` (STL, at most 500 000 triangles), `cad_mesh` (at most 20 000 triangles, for `import` in a CAD build), `preview` (GLB, at most 100 000 triangles, for the 3D preview) and the four renders, with the bounding box, volume and scale report. The design's **scan** is these files and numbers.

An **uploaded model** (`mesh.prepare`, or `cad.inspect` for STEP) is repaired and measured the same way, with no scaling and no ground removal; a model that looks like it is in inches or metres (`units_suspect`) makes the Assistant ask the person.

## Intake
Once the design has a scan or a model, or straight away for a description, it waits in `intake` for the answers the Assistant needs. The server holds a fixed list of questions per source; `get_design` shows them with what has been answered:

| `key` | Question | Sources | Required |
|---|---|---|---|
| `purpose` | What is the part for, and what does it attach to or hold? | all | yes |
| `mode` | Print it as it is (`replicate`), model a clean new part from it (`remodel`), or change it (`modify`)? | photos, model | yes |
| `material` | Which material? (`PLA`, `PETG`, `ABS`, `ASA`, `TPU`, another name, or `unknown`) | all | yes |
| `key_dimensions` | Which dimensions must be exact, and their values? | all | yes for a description (at least one); otherwise no |
| `printer_id` | Which printer will print it? | all | no |
| `notes` | Anything else? | all | no |

The Assistant asks in one round where it can, offers sensible defaults, and records only what the person said or confirmed (`answer_intake`). Each `key_dimensions` entry is `{name, value_mm, tolerance_mm?, source: "person" | "measured"}`. The first revision is refused until every required answer is in (`intake_incomplete`).

## Modeling
The Assistant (or an agent on the PC) writes a design document (`design-document.md`) and submits it with `update_design`; the server checks it, stores it as the next version and starts a `cad.build` run (`worker-protocol.md`). The model never writes code that runs (`safety-policy.md`, "Designs (P1)").
- `replicate`: a mesh-only document, one `import` of `design_scan` (or `design_model`). It is built on the mesh path, without the CAD kernel, and has no STEP.
- `remodel`: a parametric document from intake's dimensions and `measure_model`'s sections (holes, outlines); the scan is only a reference.
- `modify`: an `import` of the scan or the model plus features (a hole, a boss, a cut). A scan imported into the CAD kernel is the 20 000-triangle `cad_mesh`, so fine detail is lost; the Assistant says so.

**Design guidance** for the Assistant, given with the schema (`get_design_schema`): for FDM, holes 0.2–0.4 mm larger than the pin or screw (or the printer's saved hole clearance, `save_calibration`), walls at least 1.2 mm, overhangs within 45° or chamfered, a flat face on the bed, and key dimensions as parameters with `key: true`.

A build that succeeds makes the version `built`, with its files (STEP unless mesh-only, STL, 3MF, GLB, renders), key dimensions, bounding box, volume and `fits_printer` (whether the bounding box fits the build volume of the intake's printer, in some orientation; `null` with no printer or no known volume). A build that fails makes it `build_failed`, with the errors; the Assistant reads them (`get_design`) and submits a corrected revision.

## Review
- The Assistant calls `render_preview`; the app shows the **3D preview card** (`DesignPreview`): the version's GLB in 3D (three.js, MIT), its key dimensions and bounding box, its renders, and whether it fits the printer. The app pins the human-only `Approve for printing` button to it for the latest built version.
- The person asks for changes in the chat ("deeper grip grooves", "add a gusset"); the Assistant revises with `update_design` (new parameter values, a patch, or a new document), and each revision is a new version with its own preview. The preview always says which version it shows.
- `measure_model` measures the scan, the uploaded model or a built version (bounding box, volume, sections with holes, thickness along a line), so the Assistant can check a dimension before the person approves.

## Approval of a design version
- **Human-only** (`safety-policy.md`, "Designs (P1)"): the person taps `Approve for printing` (`ApproveDesignButton`, `app-socket.md`), which calls `POST /v1/design-versions/{version_id}/approve` with the phone's credential (the route takes the tray's too). No tool approves a design version, and the route answers an agent `403 human_only`.
- Only the design's latest version, `built`, while the design is in `review` (`version_not_latest`, `version_not_built`, `design_not_in_review`). The approval records the person, the time and the hashes of the version's STL and 3MF.
- An approval stays with its version. A later revision is a new version and needs its own approval; the earlier approved version can still be sliced. An approval is not withdrawn in v1; the person abandons the design instead.
- **What it means:** the person accepts this shape for printing. It is not an approval to print: the print job made from it still needs its own approval under the printer's approval mode, the G-code scan and the bridge's gate, like any print.

## Slicing and printing
- `slice` (`mcp-tools.md`, scope `prepare`) with a `printer_id` and an approved design version, or an uploaded model file, creates a print job and slices it with the slicer the user installed (OrcaSlicer or PrusaSlicer), unmodified, through its command line (P1-10; ADR-0028). Refab never bundles or downloads a slicer; with none installed, `slice` answers `slicer_missing` at once and says so.
- A design version must be approved (`design_not_approved`). A file that is a design version's output is refused the same way unless that version is approved, so the design's own files cannot skip the person's approval. (A model an agent uploads itself is sliced as in M1: the print approval is what protects the printer.)
- The job goes `draft → slicing → ready` (`job-lifecycle.md`) and references the design version and the G-code's hash. `get_slice` gives time, filament and the temperatures the G-code sets; the Assistant shows the slice summary.
- Then `request_print`, exactly as for any job: the server's policy, the approval card (or auto-approve within its limits), bed-clear, the approval token, and the bridge's gate with its G-code scan.

## Errors and retries
Workers retry what can succeed by itself (`worker-protocol.md`, "Retries and idempotency"). What is left reaches the design:

| Error | The design | What the Assistant tells the person |
|---|---|---|
| `engine_missing` | `create_design` refused | Scans need the scan engine; add it from the tray on the PC. Meanwhile it can design from measurements or a model file. |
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
| `busy` | unchanged | The PC is busy with other work; it will try again shortly. |
| `slicer_missing` | none | Install OrcaSlicer or PrusaSlicer on the PC. |

A `failed` design is final; nothing retries it. The person starts a new one.

## Limits
| What | Limit |
|---|---|
| Designs not yet final, on the install | ≤ 20 (`too_many_designs`) |
| Photos per design | 20–200; each a JPEG of ≤ 20 MiB, long edge 1600–8192 px |
| Versions per design | ≤ 200 (`too_many_versions`) |
| An uploaded model for a design | the files limit (256 MiB); a mesh ≤ 2 000 000 triangles (`model_too_large`) |
| `description` | ≤ 4000 characters |
| Reconstructions at once on the PC | 1 (the heavy lane, `worker-protocol.md`) |
| A design document | `design-document.md`, "Limits" |
| Worker time, memory and disk | `worker-protocol.md`, "Tasks" and "Limits" |
| Files of a final design | photos and intermediate meshes are deleted 30 days after it ended; versions and their files are kept |

## What the Assistant says
Before a scan, the Assistant says what the PC's tier means, in words like these (from `get_compute_status`'s `scan_quality` and `message`), and never promises more:

| Situation | `scan_quality` | What it says |
|---|---|---|
| `cuda` | `full` | "Your PC has an NVIDIA graphics card Refab can use, so the scan will be full quality. With about 40 photos it takes 10–20 minutes." |
| `other_gpu` (no `other_gpu` pipeline yet) | `draft` | "Your PC's graphics card (AMD or Intel) can't be used for scans yet, so the scan runs on the processor: a coarse draft, fine for overall size and shape but not fine detail, and slower (often 20–60 minutes). For a part that must fit precisely, measuring it with calipers is usually better. Scan anyway, or design from measurements?" |
| `cpu` | `draft` | As above, beginning "Your PC has no graphics card Refab can use for scans". |
| A tier pinned below the detected one | as the pinned tier | Adds: "Scans are limited to the processor in Settings." |
| No engine pack | `unavailable` | "Scanning needs the optional scan engine, which isn't installed on this PC; you can add it from the Refab tray on the PC. Meanwhile I can design from a description and measurements, or from an STL or STEP file." |
| A scan that fell back to the CPU | | "Your graphics card had a problem, so I made the scan on the processor; it is coarser than usual." |
| A scan with `low` confidence | | "The scale is less certain than usual (the card was hard to see). Please measure one dimension with calipers so I can check." |

## Privacy
Photos, meshes, models, renders and the files of every version stay in the files folder on the PC. The conversation still goes to the model API (ADR-0028), and with it what the Assistant writes and reads: the design document, intake answers, measurements and dimensions. Tool results carry file IDs and numbers, never images, so in v1 no photo, render or mesh is sent to the model. Whether the Assistant may look at renders, which would help it check a design, is the owner's decision (to confirm).

## Tests
P1-12 runs the P1 exit criteria end to end against the real server and workers with fake engines: a bracket from a description and measurements, sliced and approved; a scan of a known box with the scale card (fake AliceVision outputs) that comes out within the tolerance; a design document outside the schema refused; a worker that tries the network or runs past its limits; and the owner's hardware checklist on their PC's tier. The other packages' tests are listed in `design-document.md` and `worker-protocol.md`.
