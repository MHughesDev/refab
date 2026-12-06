# Worker protocol (draft v0)

How the server runs the Python workers of Photos → CAD on the PC (ADR-0031, ADR-0032, ADR-0034): starting a run, the messages on its pipes, cancel, time and memory limits, the job folder, no network, the engine pack and compute tier inputs, and retries. The flow they serve is in `photos-to-cad.md`; the design document the CAD worker builds is in `design-document.md`.

P1-03 types these messages in `packages/protocol` (`src/worker/`); P1-04 builds the server side (the worker host, `services/api › workers`); P1-05 the Python side (the protocol loop in `services/workers`); P1-06, P1-07 and P1-08 the tasks.

## The worker process
A **run** is one task on one set of inputs; an **attempt** is one process for it. The server starts each attempt as a separate process and nothing else: no worker is long-lived, and no worker talks to another.

| | |
|---|---|
| Program | `<install>\workers\python\python.exe`, the embeddable CPython shipped with the install (ADR-0032), with the arguments `-I -B -X utf8 -m refab_workers`. `-I` ignores every `PYTHON*` variable and the user's site folder. |
| Working folder | The attempt's run folder (see "Job folder"). |
| Environment | Built from nothing, never inherited: `SystemRoot`; `PATH` (the Python folder, the engine pack's programs folder for a photogrammetry run, `%SystemRoot%\System32`); `TEMP` and `TMP` set to the run's `tmp\`; `PYTHONUTF8=1`; `REFAB_WORKER_RUN` (the run ID); for a CUDA run, `CUDA_DEVICE_ORDER=PCI_BUS_ID` and `CUDA_VISIBLE_DEVICES` (the chosen GPU, as its index among the NVIDIA GPUs in PCI bus order: CUDA takes an index or a UUID there, not a bus ID). Never a proxy variable, a credential, a token, a key or any other `REFAB_*` value. |
| Pipes | Standard input and output carry the protocol (below). Standard error is the worker's log. |
| Priority | Below normal, so the bridge's USB streaming and the server stay responsive while a scan runs. |

**Windows job object.** The server creates the process suspended, puts it in a new job object, and only then lets it run, so neither it nor any program it starts (AliceVision's programs) can escape the job. The job has:
- `KILL_ON_JOB_CLOSE`: the server holds the only handle, so if the server stops or crashes, every worker dies with it;
- `JOB_MEMORY`: the run's memory limit, for the whole process tree;
- `ACTIVE_PROCESS`: at most 32 processes;
- `DIE_ON_UNHANDLED_EXCEPTION`, no breakaway, and the UI limits (no clipboard, desktop, global atoms, display or system settings, or exiting Windows);
- the below-normal priority class.

On Linux and macOS (development and CI only; the product ships on Windows) the worker runs in its own process group at a lower priority (`nice` 10); the host checks the group's resident memory every second (on Linux from `/proc`; a cgroup is not used yet, and macOS has no memory check) and kills the whole group on any limit, on cancel and when the host stops. P1-04 tests the Linux side in CI; P1-22 tests the job object's memory limit in CI's Windows job. The job's memory-limit message is read from its completion port when the host looks (every second, and when the worker's output ends), so a worker that dies of the limit is always `memory_exceeded`, never `crashed`.

**No network.** A worker never needs the network, and cannot use it:
- Windows Firewall rules block all outbound traffic for the workers' `python.exe` and for every program in the engine pack (below, "The firewall rules");
- the environment has no proxy and the worker holds no credential. Windows Firewall does not filter loopback traffic, so loopback is guarded by credentials: the server answers nothing without one (`safety-policy.md`, "Phone pairing and agent credentials"), and the bridge's hub needs a device credential;
- at start the worker installs a Python audit hook that refuses every `socket` connect, bind and `getaddrinfo`, every process it starts except the engine pack's programs, and every file it opens for writing outside its run folder. The hook is a second fence, not the sandbox.

A test (P1-04, P1-05) runs a worker that tries to reach 127.0.0.1 and a public address, and both fail.

**The firewall rules** (P1-22). One outbound rule per program, each `dir=out action=block enable=yes profile=any` (every protocol, every remote address, every profile), named `Refab worker network block: <path>` with `<path>` the program's path in the install folder (`workers\python\python.exe`). The names are fixed, so adding them again replaces them. The programs, all under `<install>` (`%LOCALAPPDATA%\Refab` for the per-user install, `releases.md`):
- `workers\python\python.exe` and `workers\python\pythonw.exe`;
- `engines\alicevision\bin\<program>.exe` for each program `tools/engine-pack/pack.toml` lists (`programs`), whether or not the engine pack is installed yet. Rules for a program that does not exist yet are allowed, so an engine pack added later from the tray, which runs without administrator rights, is already covered when it lands in that folder.

**The server's rule for phones** (G-03, ADR-0048). The same list holds one inbound rule for the server's local-network listener (`safety-policy.md`, "Two listeners"), named `Refab phone access: refab-api.exe`: `dir=in action=allow enable=yes profile=private protocol=TCP localport=47101 remoteip=localsubnet edge=no program="<install>\refab-api.exe"`. Port 47101 is the listener's port (the server's `listen::DEFAULT_LAN_PORT`, the tray's `lan::LAN_PORT`; a test holds them equal). **Private profile only, never Public or Domain; the local subnet only; no edge traversal** (CLAUDE.md rule 4). It allows nothing while phone access is off, since nothing listens on the port. In place means exactly that shape: a rule of that name that is also on Public or Domain, for another port or protocol, for every remote address, with edge traversal, disabled, blocking, or for another program is not in place, and `add` replaces it. The workers' check before runs (below) never reads it, so it never turns designs and scans off; and the workers' rules never turn phones off.

**The remote link's rule** (W-09, ADR-0058; `remote-link.md`). The list also holds `Refab remote link: refab-api.exe`: `dir=in action=allow enable=yes profile=any protocol=UDP localport=47102 program="<install>\refab-api.exe"` (the link's default port, `remote_link.port`; any remote address). It lets nothing in while the link is off. `check` and the installer's decision to ask for the prompt require only the workers' and the phones' rules, so a person who turned Reach from anywhere off (which removes this rule) is not asked again at an update; `add`, `remove`, `present` and `status` (group `remote`) cover it.

Adding or removing a rule needs an administrator, and the install is per user without one (`releases.md`). So the server's own program does it, asked for once by Windows' administrator prompt, for the whole list (the workers' rules and the server's rule):
- `refab-api firewall add` (as administrator): removes every rule of the list by name, then adds the list for the install folder the program runs from (never one it is given), with `%SystemRoot%\System32\netsh.exe advfirewall firewall …`. It then checks, and exits 0 only when every rule is in place.
- `refab-api firewall remove` (as administrator): removes every rule of the list by name.
- `refab-api firewall check` (no administrator needed): exits 0 when every workers' and phones' rule of the list is in place for this install folder, 1 otherwise, naming each missing rule on standard error.
- `refab-api firewall present` (no administrator needed): exits 0 when any rule of the list exists.
- `refab-api firewall status` (no administrator needed): prints one line of JSON, `{"rules": [{"name", "group": "workers" | "phones" | "remote", "state": "in_place" | "missing" | "wrong" | "unchecked", "problem": null | "<why>"}], "public_network": true | false}`, one entry per rule of the list in order, and exits 0. `public_network` is whether Windows has this PC on a Public network and on no Private or domain one (`INetFwPolicy2.CurrentProfileTypes`): the rule for phones is for the Private profile only, so phones can't connect even with every rule in place (test `a_public_network_is_reported`). It is `false` when it can't be read and off Windows; a tray that reads an older status without it takes `false`. `unchecked` is a rule that could not be read; on Linux and macOS every rule is `unchecked`. The tray reads it for Home › This PC (`desktop-app.md`).
- **Install and update** (the installer's post-install hook): `check`; only when it fails, `add` through the administrator prompt, then `check` again. If the prompt is declined or the rules are still missing, the installer finishes and says, in one message, that phones cannot connect and designs and scans stay off until the rules are added with `Fix` in the tray (Home › This PC) or the installer is run again, and the prompt allowed. An update into the same folder finds the rules in place and asks nothing; one into another folder replaces them, as the names do not change. The first update from a version without the server's rule finds it missing and asks once.
- **`Fix`** (the tray, Home › This PC; a person's press): `add` through the administrator prompt, then `status` again (`desktop-app.md`).
- **Uninstall** (the pre-uninstall hook, not during an update): `remove` through the administrator prompt, only when `present` finds any. A declined prompt leaves rules for programs that no longer exist, which is harmless.

**The check before runs.** Rules can be missing (a declined prompt, an administrator removed them, a program the list does not hold), so on Windows the host checks them, reading Windows Firewall's rules (`INetFwPolicy2`, which needs no administrator), when it starts (a warning in the log) and before each run is queued:
- every run: a rule of the list, in place, for the worker program;
- a photogrammetry run also: one for every `.exe` in the engine pack's programs folder (an `.exe` the list does not hold is never covered, so a pack with an unlisted program cannot scan until a Refab version that lists it is installed).

In place means: the rule of the program's name exists, is enabled, outbound, block, on every profile, for every protocol and every remote address, and names that program (case aside). Anything else, or rules that cannot be read, refuses the run before it is queued (`unavailable`, nothing recorded), with "Designs and scans are off: Refab's firewall rules that keep its workers off the network are missing on this PC. Run the Refab installer again and allow the administrator prompt." On Linux and macOS (development and CI) there is no firewall check.

**Files.** The worker reads only its run folder's `in\` (and, for its own code, the install's workers folder, and for a photogrammetry run, the engine pack), and writes only to `out\` and `tmp\`. Every path in a message is relative to the run folder, with `/` separators, and never absolute, never with `..`, a drive or a link; the worker refuses any other (`bad_request`), and the server refuses any such output (`protocol_error`). Exactly: 1 to 16 segments, each 1 to 128 of `A`–`Z`, `a`–`z`, `0`–`9`, `.`, `_` and `-`, not starting or ending with a dot (`^[A-Za-z0-9_-]([A-Za-z0-9._-]{0,126}[A-Za-z0-9_-])?(/…){0,15}$`), so `.`, `..`, a drive, a backslash, a space and an empty segment are all refused by the type itself (P1-03, `RunPath`). Workers do not run under a restricted token or an AppContainer in v1: the job object, the firewall rules, the inputs copied into the run folder and the audit hook are the fence. Adding one is to try on a Windows PC with CUDA and the engine pack before the M4 security review (P1-04 could not test it).

**No secrets.** Nothing the server gives a worker is a secret, and a worker never asks for one. Its log therefore holds none; it still never logs a photo's content or metadata.

## Framing
- One JSON object per line, UTF-8, ending in `\n`, on standard input (server → worker) and standard output (worker → server). A line is at most **64 KiB**, its `\n` included. A reader ignores a `\r` before the `\n` (Python's text mode on Windows writes one); a writer sends none.
- Every object has a `type`. The worker writes nothing else to standard output: anything a library prints goes to standard error (P1-05 redirects `sys.stdout` before importing any library).
- Each side ignores fields it does not know. An unknown `type`, a line that does not parse or is too long, or a message out of order is a protocol error: the server kills the attempt (`protocol_error`).

## Messages
Each message type, its fields and an example. IDs: a run is `wrk_<ULID>`.

### `hello` (worker → server, first)
Sent as soon as the worker starts, before it imports any engine or kernel, within **30 s** of the process starting (`start_timeout`).

| Field | Type | Meaning |
|---|---|---|
| `v` | `1` | The protocol version. The server kills a worker with another (`protocol_error`). |
| `worker_version` | string | The `refab_workers` package version, recorded with the run. |
| `tasks` | [string] | The tasks this build can run. |

```json
{"type": "hello", "v": 1, "worker_version": "0.1.0", "tasks": ["noop.echo", "photogrammetry.reconstruct", "mesh.clean_scale", "mesh.prepare", "mesh.measure", "cad.inspect", "cad.build"]}
```

### `run` (server → worker, once)
The server answers `hello` with exactly one `run`. A task the worker did not list is never sent (the run fails `unsupported_task`).

| Field | Type | Meaning |
|---|---|---|
| `v` | `1` | |
| `run_id` | `wrk_…` | |
| `attempt` | int ≥ 1 | Which attempt this is. |
| `task` | string | One of "Tasks" below. |
| `tier` | `cuda` \| `other_gpu` \| `cpu` | The compute tier for this attempt (`photos-to-cad.md`, "Compute tiers"). The CPU-only tasks get `cpu` whatever the PC has. |
| `gpu` | object? | For a `cuda` or `other_gpu` attempt: `{vendor, name, pci_bus_id, vram_mb, cuda_compute_capability?, driver_cuda_version?}`; `null` otherwise. |
| `engine` | object? | For a photogrammetry run: `{name, version, root, programs_dir}` from the engine pack's manifest (`root` is the absolute path of the pack, the one absolute path a message holds); `null` otherwise. |
| `limits` | object | `{time_s, memory_mb, output_mb, disk_mb}`, for the worker's own planning (the host enforces them). |
| `deadline` | timestamp | When the time limit ends, RFC 3339 UTC. |
| `inputs` | object | Name → relative path of each input under `in/`: one path, a list of paths (`photos`), or an object of paths by ID (`cad.build`'s `references`). |
| `params` | object | The task's parameters. |

```json
{"type": "run", "v": 1, "run_id": "wrk_01JEZ3Q6V8C0000000000000W1", "attempt": 1, "task": "cad.build",
 "tier": "cpu", "gpu": null, "engine": null,
 "limits": {"time_s": 300, "memory_mb": 4096, "output_mb": 512, "disk_mb": 2048},
 "deadline": "2026-12-03T10:05:00Z",
 "inputs": {"document": "in/document.json", "references": {}},
 "params": {"exports": ["step", "stl", "3mf", "glb"], "renders": ["iso", "front", "top", "right"], "render_px": 1024}}
```

### `cancel` (server → worker)
`{"type": "cancel", "run_id": "wrk_…", "reason": "person" | "superseded" | "shutdown"}`. The worker stops, answers `error` with code `cancelled`, and exits within **10 s**; otherwise the host ends the job. Closing standard input means the same. A cancelled run is never retried.

### `progress` (worker → server)
| Field | Type | Meaning |
|---|---|---|
| `run_id` | `wrk_…` | |
| `stage` | string | The task's current stage (each task lists its stages). |
| `stage_index`, `stage_count` | int | 1-based position of the stage and how many there are. |
| `fraction` | number 0–1 | Done so far, for the whole run; never goes down. |
| `message` | string? | One short sentence for people ("Depth maps: 12 of 40 photos"). |

```json
{"type": "progress", "run_id": "wrk_01JEZ3Q6V8C0000000000000W1", "stage": "depth_maps", "stage_index": 7, "stage_count": 11, "fraction": 0.42, "message": "Depth maps: 12 of 40 photos"}
```

It is also the heartbeat: the worker sends one at least every **30 s**, repeating the last values while a long stage runs (before a task's first stage, stage `start`, 1 of 1, fraction 0). With none for **120 s** the host ends the attempt (`stalled`). A worker sends at most 4 a second; the server passes them on to people at most every 2 s per design (`app-socket.md`, `design.progress`).

### `result` (worker → server, last)
| Field | Type | Meaning |
|---|---|---|
| `run_id` | `wrk_…` | |
| `outputs` | [output] | Each `{name, path, media_type, sha256, bytes}`: a file the worker wrote under `out/`. `name` is one the task lists. |
| `data` | object | The task's result data (each task lists its fields). |
| `warnings` | [`{code, message}`] | Things people should know that did not stop the run (`multiple_solids`, `low_scale_confidence`). |

```json
{"type": "result", "run_id": "wrk_01JEZ3Q6V8C0000000000000W1",
 "outputs": [{"name": "stl", "path": "out/part.stl", "media_type": "model/stl", "sha256": "9f2c4e1b7a6d3c5e8f0a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60", "bytes": 48213}],
 "data": {"bounding_box_mm": {"x": 60, "y": 40, "z": 40}, "volume_mm3": 21534.2, "solids": 1, "mesh_only": false, "fits_target": null, "key_dimensions": [], "pieces": []},
 "warnings": []}
```

### `error` (worker → server, last)
| Field | Type | Meaning |
|---|---|---|
| `run_id` | `wrk_…` | |
| `code` | string | From "Errors" below. |
| `message` | string | One plain sentence for people; never a path outside the run folder, a stack trace or a secret. |
| `retryable` | bool | Whether the same run may succeed if tried again (a crash in an engine program: yes; an invalid document: no). |
| `retry_on_cpu` | bool | A GPU stage failed and the CPU tier may succeed (`gpu_failed`). |
| `detail` | object? | Code-specific, e.g. `{"errors": [...]}` for `design_invalid`, `{"stage": "depth_maps", "exit_code": 3}` for `engine_failed`. |

After `result` or `error` the worker writes nothing more and exits. The host waits up to 10 s for the process to end, then ends the job. An exit without either message is `crashed`.

## Tasks
| Task | Inputs | Outputs | Default limits: time · memory |
|---|---|---|---|
| `noop.echo` | any | none, or what `params` asks | as given (tests only) |
| `photogrammetry.reconstruct` | `photos`: list of JPEGs | `mesh` (PLY, mm, in the scale card's frame), `cameras` (JSON), `markers` (JSON) | `cuda` 60 min, `cpu` 180 min (to measure, P1-06) · 16 GiB or 75 % of the PC's memory, whichever is less |
| `mesh.clean_scale` | `mesh`, `markers` | `clean` (STL, mm), `cad_mesh` (STL, ≤ 20 000 triangles), `preview` (GLB), `render_<view>` (PNG) | 20 min · 8 GiB |
| `mesh.prepare` | `model` (STL, 3MF, OBJ or PLY) | as `mesh.clean_scale` | 10 min · 4 GiB |
| `cad.inspect` | `model` (STEP) | `clean` (STL), `preview`, `render_<view>` | 5 min · 4 GiB |
| `mesh.measure` | `mesh` (STL) | none | 2 min · 2 GiB |
| `cad.build` | `document` (JSON), `references` (id → STL or STEP) | `step` (not for a mesh-only document), `stl`, `3mf`, `glb`, `render_<view>`; with a `split`, also `piece_<n>` (STL, from 1) and `plate` (3MF, every piece turned to print and laid out) | 5 min (10 min with a `split`) · 4 GiB |

Every run also has `output_mb` 512 (2048 for `photogrammetry.reconstruct`) and `disk_mb` 2048 (30 720 for `photogrammetry.reconstruct`). The numbers are a first setting, to confirm in P1-06, P1-07 and P1-08 on real scans; they live in the worker host's code, not in settings.

**`noop.echo`** (P1-04, P1-05): `params` `{sleep_s?, progress_steps?, fail?: code, allocate_mb?, write_bytes?, ignore_cancel?, connect?: "host:port"}` lets the tests prove start, progress, result, error, cancel, every limit and the network block. `data` echoes `params`. In order: it prints a line to standard output the way a library would (the worker must send it to standard error), allocates `allocate_mb`, tries `connect` (a refused attempt ends the run with `error` `internal`, `retryable: false`, `detail: {"connect": "refused"}`), writes `write_bytes` bytes to `out/echo.bin` (output `echo`, `application/octet-stream`), sends `progress_steps` progress messages over `sleep_s` seconds (stage `echo`, 1 of 1), then ends with `error` `fail` if given (`retryable` and `retry_on_cpu` as "Errors" gives them for that code) or `result`. With `ignore_cancel` it neither stops nor answers on `cancel`, so the host must end it.

**`photogrammetry.reconstruct`** (P1-06; pipeline per tier in `photos-to-cad.md`, "Reconstruction"). `params`: `{pipeline: "full" | "draft", max_image_px, scale_card: "v1", scale_bar_mm}`. Stages: `camera_init`, `features` (with the card's `cctag3` markers), `card_check` (markers seen per photo, before any long stage), `image_matching`, `feature_matching`, `sfm`, `scale` (`sfmTransform` to the markers' card positions, multiplied by `scale_bar_mm / 100`), then for `full` `dense_prep`, `depth_maps`, `depth_filter`, and for both `meshing`, `mesh_filter`, `export`. The markers are found and the scene is scaled by the engine pack's own programs (CCTag, MPL-2.0; ADR-0034); the worker reads their outputs and ships no marker detector of its own. The worker runs `full` only when `pipeline` is `full`, the attempt's `tier` is not `cpu` and the manifest lists that tier for `full`; otherwise it runs `draft` and says so in `data.pipeline`, so an `other_gpu` attempt runs `draft` on the CPU whatever it is sent. `detail`: `{stage, exit_code}` for `engine_failed` and `gpu_failed`; `{stage: "card_check", photos_with_card, photos_total}` or `{stage: "scale", markers_used, span_mm}` for `scale_card_not_found`; `{photos_registered, photos_total}` for `too_few_photos_registered`; `{reason}` for `engine_missing`. `data`: `{photos_total, photos_registered, photos_with_card, pipeline, mm_per_unit, vertices, faces, stage_seconds: {stage: s}}`. `cameras` is AliceVision's SfM JSON of the views, intrinsics and poses after `scale` (the scaled SfM file without its landmarks, photo paths made relative to the run folder). `markers` holds `{card: "v1", scale_bar_mm, mm_per_unit, markers: [{marker_id, card: [x, y], point: [x, y, z], views}]}`: each card marker placed by the reconstruction, its ID on the card (an integer), its card position (mm, already multiplied), its reconstructed centre (mm, in the card's frame after `scale`) and the number of photos it was seen in.

**`mesh.clean_scale`** (P1-07; `photos-to-cad.md`, "Mesh cleanup and scaling"). `params`: `{scale_card: "v1", target_faces: 500000, cad_faces: 20000, renders: [...], render_px}`. It checks the scale the engine pack made, it does not make it. Stages: `read`, `scale`, `ground`, `repair`, `simplify`, `export`, `render`. Outputs `out/clean.stl`, `out/cad_mesh.stl`, `out/preview.glb` (mm, Z up, positions and indices only) and `out/render_<view>.png`. A `target_faces` or `cad_faces` under 4 is `bad_request`; a `markers` file that does not parse, names a marker twice or is for another card is `input_invalid`. `scale_inconsistent` and `scale_card_not_found` carry the numbers in `detail` (`photos-to-cad.md`, "Checking the scale"). `data`: `{scale: {mm_per_unit, markers_used, pair_spread_pct, plane_rms_mm, confidence: "high" | "medium" | "low"}, bounding_box_mm: {x, y, z}, volume_mm3, faces, watertight, repaired: {holes_filled, components_removed}}`.

**`mesh.prepare`** and **`cad.inspect`** (a design that starts from an uploaded model): repair and measure without scaling. `params`: `{renders: [...], render_px}`. `data`: `{bounding_box_mm, volume_mm3, faces?, solids?, watertight, units_suspect}`; `units_suspect` is true when the model is under 2 mm or over 1000 mm on every axis (likely inches or metres): the Assistant asks the person. `cad.inspect`'s stages are `read`, `export`, `render`, and its model must be STEP holding at least one solid (`input_invalid` otherwise). `mesh.prepare`'s stages are `read`, `repair`, `simplify`, `export`, `render`, and its outputs are named and limited as `mesh.clean_scale`'s (the default face limits); a model it cannot make watertight still succeeds, with `watertight: false` and the warning `not_watertight`.

**`mesh.measure`** (P1-07; the `measure_model` tool). `params`: `{measurements: [measurement]}`, 1–20 of:
- `{"kind": "bounding_box"}` → `{kind, min, max, size}` (points, mm);
- `{"kind": "volume"}` → `{kind, volume_mm3, area_mm2}`;
- `{"kind": "section", "axis": "X" | "Y" | "Z", "offset": mm}` → `{kind, axis, offset, area_mm2, loops: [{shape: "circle" | "outline", center, diameter?, size, perimeter_mm}]}` (`center` a point, `size` the loop's bounding box as `[x, y, z]`, mm): the cut through the model at that offset, each closed loop (at most 50), a loop that fits a circle within 2 % reported as a circle (a hole or a shaft);
- `{"kind": "thickness", "point": [x, y, z], "direction": "+X" | … | "-Z"}` → `{kind, point, direction, thickness_mm}`: along the line from `point` (outside the model) in `direction`, the distance from where it first enters the model to where it next leaves; `null` if it misses.

`data`: `{results: [result]}` in the same order. Stages: `read`, `measure`. Coincident vertices are merged first (an STL's faces share none), and the numbers are rounded to 0.0001 mm. A section's `area_mm2` counts nested loops by the even-odd rule (a hole's area is taken off); `loops` are the 50 longest, longest first; a loop is a circle when its vertices and the middles of its edges all lie within 2 % of the fitted radius, so a square is never one. `thickness` counts the first face the line enters by (its normal against the line) and the next face it leaves by.

**`cad.build`** (P1-08; `design-document.md`). `params`: `{exports: ["step", "stl", "3mf", "glb"], renders: ["iso", "front", "top", "right"], render_px: 1024, target}`. `target` is the printer the design is for, from its effective profile (`photos-to-cad.md`, "The target printer"): `{printer_id, build_volume_mm: {x, y, z}, nozzle_diameter_mm, hole_clearance_mm, chosen: "intake" | "largest"}` (`nozzle_diameter_mm` is `null` when the profile does not say, as in `mcp-tools.md`), or `null` when no printer's build volume is known. STL, 3MF and GLB are tessellated at 0.01 mm linear and 0.2 rad angular deflection, both absolute (confirmed in P1-08: a 30 mm circle gets about 90 segments); the renders are drawn from a coarser one (0.1 mm, 0.3 rad). Stages: `check`, `build`, `split` (only with a `split`), `export`, `render`. `data`: `{bounding_box_mm, volume_mm3, solids, mesh_only, fits_target, key_dimensions: [{name, value, unit}], pieces}`: the key dimensions are the parameters marked `key`, in document order, plus `size_x`, `size_y`, `size_z` from the built part; `fits_target` says whether the whole part fits the target's build volume in some orientation turned by multiples of 90° (`null` without a target); `pieces` is `[]` without a split, else one `{index, kind: "part" | "dowels", bounding_box_mm, fits_target}` per piece, as turned to print. A document that fails its checks ends with `design_invalid` and `detail.errors` as in `design-document.md`, "Checking and refusal"; a run without a `document` input is `bad_request`.

**Renders** (`mesh.clean_scale`, `mesh.prepare`, `cad.inspect`, `cad.build`): PNG, `render_px` square (512–2048, default 1024), views `iso` (from +X −Y +Z), `front` (from −Y), `top` (from +Z), `right` (from +X), drawn off-screen without a display, with a scale bar in mm. `cad.build` and `cad.inspect` (P1-08) use the mesh worker's renderer; the mesh worker (P1-07) draws its own with NumPy (an orthographic view, a z-buffer, flat shading, the scale bar a 1, 2 or 5 × 10ⁿ mm length labelled in the bottom-left corner) and writes the PNG with `zlib`, from a copy of the mesh of at most 60 000 triangles.

## A run's life
1. A service asks the worker host for a run: task, inputs (file IDs), params, and the design it belongs to. The host computes the run's **input hash** (see "Retries and idempotency") and either reuses a run with that hash or queues a new one (`queued`).
2. When its lane is free (see "Limits"), the host checks the disk, makes the run folder, copies the inputs into `in/` (read-only), writes `run.json`, starts the process (`starting`) and waits for `hello`.
3. It sends `run` (`running`), then reads messages until `result` or `error`, enforcing the limits.
4. On `result` it checks every output (below) and moves each into the files store as a file (`fil_…`) linked to the run, in the design's project folder under its role (`projects.md`, "The project folder"); the run is `succeeded`. On `error` or a limit, the run is `failed` with its code, or retried (see "Retries and idempotency").
5. The run folder is removed. A failed attempt's folder is kept for 24 hours for diagnosis (at most 5 at a time), then removed.

**Checking outputs.** Each output must be a regular file (not a link or a reparse point) under `out/`, named by the task, with the media type its file type gives it (`.stl` `model/stl`, `.3mf` `model/3mf`, `.step` `model/step`, `.glb` `model/gltf-binary`, `.ply` `application/x-ply`, `.png` `image/png`, `.json` `application/json`; `noop.echo`'s `echo` `application/octet-stream`), of the stated size and SHA-256, at most 512 MiB, and all together within `output_mb`. `data` must match the task's type (P1-03). Anything else fails the run (`protocol_error`) and nothing is stored.

Run states: `queued → starting → running → succeeded | failed | cancelled`. The worker host records each run and attempt in SQLite: run ID, attempt, task, design, tier, input hash, state, outcome code, times and the worker version; a failed run keeps the worker's `detail` (at most 64 KiB as JSON, else none) with its code and message, for the service that asked (the design service reads `detail.errors`, `photos-to-cad.md`, "Modeling"), never in the activity log. The activity log has `worker.run_finished` for each run (actor `system`, the design as subject, the outcome code), never its inputs.

## Limits
- **Time:** the host ends the attempt at `deadline` (`timed_out`).
- **Memory:** the job object's memory limit; a run over it is ended (`memory_exceeded`). GPU memory is not limited by the job object; a CUDA out-of-memory error is the worker's `gpu_failed`.
- **Disk:** before a run starts, the data folder's disk must have `disk_mb` free plus 1 GiB (`disk_full`, not retried). The host checks the run folder's size every 10 s and ends a run over `disk_mb` (`disk_exceeded`).
- **Lanes:** a `heavy` lane (`photogrammetry.reconstruct`, `mesh.clean_scale`) runs one run at a time; a `light` lane (every other task) runs up to two. Each lane is first in, first out. At most 20 runs wait in all; more are refused (`busy`).
- **Cancel:** abandoning a design, or a person's cancel, cancels its queued and running runs.
- **Server stop:** the host sends `cancel` (`shutdown`) to every running attempt, waits up to 5 s, then closes the job objects. At the next start, runs that were `starting` or `running` are `interrupted` and retried once (see below), and runs that were `queued` are queued again in their order.

## Job folder
Under the server's data folder (`REFAB_DATA_DIR`, default `%LOCALAPPDATA%\Refab Data`, beside the install folder `%LOCALAPPDATA%\Refab`, never in it; ADR-0044):

```
files\                      the files store; a project's files are under files\projects\<project_id>\ (projects.md)
work\
  wrk_<ULID>.<attempt>\     one folder per attempt
    run.json                the run message, for diagnosis
    in\                     inputs, copied by the host, read-only
      photos\0001.jpg …
      document.json
      refs\<id>.stl | .step
    out\                    outputs the worker writes; only those it names in result are kept
    tmp\                    scratch (TEMP and TMP point here)
logs\workers\
  wrk_<ULID>.<attempt>.log  the worker's standard error, at most 10 MiB, kept 7 days
```

Inputs are copied in, never referenced in place, so a worker never sees the files store, the database, `secrets\` or another run.

## The engine pack and compute tier inputs
**Engine pack** (ADR-0032, ADR-0043): an optional folder, `<install>\engines\alicevision\`, added from the tray on a person's request (`Add the scan engine`, Settings › Scanning): the tray downloads `Refab_X.Y.Z_engine-pack.zip` from the release of its own version, checks it against the size and SHA-256 built into it, and unpacks it there without administrator rights (its programs land in `bin\`, which the firewall rules already cover, "The firewall rules"); below, "Adding, updating and removing it". The installer does not carry it (`releases.md`, step 3a). It has a manifest `engine.json`:

```json
{"name": "alicevision", "version": "<3.3.x tag>", "build": "refab",
 "build_id": "<CI run>",
 "programs_dir": "bin",
 "pipelines": {"full": {"tiers": ["cuda"]}, "draft": {"tiers": ["cpu"]}},
 "cuda": {"min_compute_capability": "<x.y>", "min_driver_cuda": "<x.y>"},
 "licences_dir": "licenses"}
```

The engine pack is optional and is always our own CI build (P1-15, ADR-0034): AliceVision from a 3.3.x release tag, built without SuiteSparse, OpenCV, ONNX, USD, FFmpeg or LibRaw, with CCTag and CUDA, holding only the programs our pipelines run, their DLLs, the camera sensor database and the notices (`licences_dir`, with the list of every DLL and its licence). `build` is `refab`; the server refuses a manifest with any other value (no engine pack). The values in angle brackets come from P1-15's build. **As built (P1-18):** `tools/engine-pack/assemble.py` writes it from `pack.toml`'s `[engine]` table and the build's values: `version` is the AliceVision tag without its `v` (`3.3.7`), `build_id` the CI run's URL, `min_compute_capability` `5.0` (AliceVision 3.3 with CUDA 12), `min_driver_cuda` the CUDA toolkit's major.minor (`12.9` for 12.9.1: the driver must support the CUDA version the programs were built with), and `full` on `cuda` only for a CUDA build (`draft` on `cpu` always); the notices are in `licenses\`. Beside it, `manifest.json` is the build's own record (every program and DLL and where it came from), which nothing at run time reads. No allowed engine computes depth maps on AMD or Intel GPUs today, so no pipeline lists `other_gpu`, and an `other_gpu` PC runs `draft` on `cpu`; an `other_gpu` pipeline is added only after an engine passes the licence policy (ADR-0034) and P1-06's quality checks. The server reads the manifest at start and when the tray reports a change: a missing or unreadable pack, or a program it lists that is missing, means **no engine pack** (`photos-to-cad.md`, "Compute tiers"). A photogrammetry run gets `engine` from it and runs only programs under `<root>\<programs_dir>`.

**Adding, updating and removing it (P1-26, as built).** The tray does it, on a person's press in Settings › Scanning (`desktop-app.md`), never on its own and never for an agent or the phone:
- **What it trusts.** The file's name, size and SHA-256 are built into the tray at compile time (`REFAB_ENGINE_PACK_FILE`, `REFAB_ENGINE_PACK_SIZE`, `REFAB_ENGINE_PACK_SHA256`, set by `release.yml` from step 3a of `releases.md`; `build.rs` fails the build when only some are set, the name is not `Refab_<the app's version>_engine-pack.zip`, the size is 0 or 2 GiB or more, or the SHA-256 is not 64 hex digits). Unset (a development build, or a dry run without a pack), the tray offers no download. The URL is made from compile-time values only: `https://github.com/<the build's repository, as the updater's>/releases/download/v<the app's version>/<file>`; nothing from `latest.json`, the server or the pack decides it. The request sends no cookie, no credential and nothing about the person; it follows at most 5 redirects, each `https` to `github.com`, `objects.githubusercontent.com` or `release-assets.githubusercontent.com` only.
- **The download.** Into `<install>\engines\.download-<random>.partial`. A `Content-Length` other than the built-in size is refused before the body is read; while it streams, more bytes than the size stop it, and the SHA-256 is computed as it arrives. A short file, a wrong hash, a stall of 60 s or any error removes the file: nothing is opened that did not match.
- **Unpacking.** Into `<install>\engines\.staging-<random>\`, after checking every entry's header: at most 20,000 entries and 16 GiB unpacked (counted as written, not as the header claims); plain files only (no folder entry is needed, no link, no encryption, Stored or Deflated only, no duplicate or overlapping entries); names in UTF-8, relative, of plain segments (no empty, `.` or `..` segment, no `\`, no `:` or drive letter, no leading `/`).
- **Checks.** `engine.json` is read: `name` `alicevision`, `build` `refab`, a `version` of 1–32 characters of `[0-9A-Za-z.+-]`, `programs_dir` `bin` (the folder the firewall rules cover). The programs folder holds at least one `.exe`, every `.exe` in the pack is in `bin\` and is one of `tools/engine-pack/pack.toml`'s `programs` (the firewall rules' list, "The firewall rules"; a test holds the tray's copy equal to both). Any failure removes the staging folder and says why in one line.
- **The move.** The tray writes `refab-pack.json` (`{file, size, sha256}`: which release file it came from) into the staging folder, then asks the server to hold the engine (`POST /v1/compute/engine/hold`). With the hold, an add is one rename of the staging folder to `alicevision\`; an update renames the old folder to `.old-<random>\` and the new one into place, and puts the old one back if the second rename fails, so the folder is the old pack or the new one, never a mix. A removal renames `alicevision\` to `.old-<random>\`. Then the tray asks the server to read the manifest again (`POST /v1/compute/engine/reload`), which ends the hold, and deletes the `.old-…` folder. Leftover `.download-…`, `.staging-…` and `.old-…` entries are removed before the next action.
- **Never while a scan runs.** `POST /v1/compute/engine/hold` answers `409 scan_running` while a `photogrammetry.reconstruct` run is queued, starting or running, or being submitted; the tray then changes nothing and says a scan is running. While the hold lasts (until the reload, at most 120 s), a new scan is refused `busy`, so a design waits and tries again (as for a full queue). `POST /v1/compute/engine/reload` also answers `409 scan_running` while a scan runs. Both routes are the tray's own: a phone gets `403 tray_only` and an agent `403 human_only`; neither is a route of the window's `api` command. Each answers `{compute}`; the reload starts a detection again (the CUDA needs come from the manifest). If the server is not running, the tray changes nothing.
- **Update.** `Update the scan engine` is offered when a pack is installed and its `refab-pack.json` names another SHA-256 than the built-in one, or it has none (a pack copied by hand).
- **Uninstall** removes `<install>\engines\` (`hooks.nsh`, after the program files), never during an update. No step needs an administrator: the folder is the person's own, and the firewall rules name the programs' paths whether or not the pack is there.

**Compute tier:** the `tier` and `gpu` fields of `run`, and the `pipeline` param. The host picks them from the PC's effective tier (`photos-to-cad.md`, "Compute tiers"): the `full` pipeline on the effective tier when the manifest lists that tier for `full`, otherwise the `draft` pipeline on `cpu` with `gpu: null`. Every task but `photogrammetry.reconstruct` gets `cpu`. The Open CASCADE libraries the CAD worker loads are not part of the engine pack: they ship in their own folder inside Refab's OCP wheel in the workers folder (`<install>\workers\python\Lib\site-packages\OCP\occt\`, with their licence files in `OCP\licenses\`), under their real names, from our own OCP build without FreeImage (P1-15, ADR-0034), replaceable as ADR-0032 requires.

## Retries and idempotency
A run is a function of its inputs. Its **input hash** is the SHA-256 of the canonical JSON (sorted keys, no spaces) of `{task, params, tier, engine: {name, version}, worker_version, inputs: {name: sha256 of each file, in order}}`. `params` are the ones sent (for a reconstruction, with the `pipeline` the host chose); `engine` is `null` without one; `worker_version` is the version the installed workers last reported in `hello` (the host records it; empty before the first run). A run's hash is computed when it is asked for; if its first `hello` reports another version, the hash is computed again with it.
- A request whose input hash matches a `succeeded` run whose outputs are still stored reuses that run; one that matches a `queued` or `running` run joins it. So a retry, a repeated tool call or a server restart never runs the same work twice at once. (A GPU reconstruction is not bit-for-bit repeatable; reuse avoids repeating work, it does not promise equal output.)
- Each attempt is its own process, pipes and folder: nothing from an earlier attempt is read after it ended, and a new attempt starts from the inputs, never from an earlier attempt's files.

| How an attempt ended | What happens |
|---|---|
| `result` | `succeeded` |
| `crashed`, `stalled`, `interrupted`, or `error` with `retryable: true` | Up to 2 more attempts, after 10 s and then 60 s; then `failed` |
| `error` with `retry_on_cpu: true` (`gpu_failed`) on a `cuda` or `other_gpu` attempt | One new run, the `draft` pipeline on `cpu` with `max_image_px` at most the draft size, 2000 (a new input hash), once; the design records that it fell back (`photos-to-cad.md`) |
| `timed_out`, `memory_exceeded`, `disk_full`, `disk_exceeded`, `protocol_error`, any other `error` | `failed`, not retried |
| `cancelled` | `cancelled`, not retried |

## Errors
Codes a worker sends in `error`, and outcomes the host records itself:

| Code | From | Retried | Meaning |
|---|---|---|---|
| `bad_request` | worker | no | The `run` message is malformed or names a path outside the run folder. |
| `unsupported_task` | host | no | The worker did not list the task. |
| `input_missing`, `input_invalid` | worker | no | An input is missing or not the format the task needs (a photo that is not a JPEG, an unreadable STL). |
| `engine_missing` | host, worker | no | No engine pack, or a program it lists is missing. |
| `engine_failed` | worker | yes | An engine program exited with an error (`detail.stage`, `detail.exit_code`). |
| `gpu_failed` | worker | once on `cpu` | A GPU stage failed: a CUDA error, out of GPU memory, a driver fault. |
| `too_few_photos_registered` | worker | no | Fewer than 60 % of the photos, or fewer than 15, could be placed (to confirm in P1-06). |
| `scale_card_not_found` | worker | no | The scale card was not seen well enough: too few photos with 2 markers, or fewer than 4 markers placed, spanning less than 100 mm (`photos-to-cad.md`, "Reconstruction"). |
| `scale_inconsistent` | worker | no | The marker distances disagree (`photos-to-cad.md`, "Checking the scale"). |
| `mesh_empty`, `ground_not_found`, `repair_failed` | worker | no | Cleanup found nothing, could not find the card's plane, or could not make the mesh watertight. |
| `design_invalid` | worker | no | The design document failed its checks (`detail.errors`). |
| `geometry_failed`, `selection_empty`, `selection_too_large`, `reference_invalid`, `result_not_solid`, `result_too_large` | worker | no | The CAD kernel could not build it (`design-document.md`; `detail.errors` names the feature). The split's `split_impossible` and `split_no_target` have no worker code of their own: they end the run as `geometry_failed`, with their code in `detail.errors`. |
| `cancelled` | worker, host | no | |
| `internal` | worker | yes | Anything else in the worker; the message stays general. |
| `start_timeout`, `stalled`, `crashed` | host | yes | No `hello` in 30 s; no message in 120 s; the process ended without a last message. |
| `interrupted` | host | yes, once | The server stopped during the run. |
| `timed_out`, `memory_exceeded`, `disk_full`, `disk_exceeded` | host | no | A limit. |
| `protocol_error` | host | no | A message that breaks this protocol, or an output that fails its checks. |
| `busy` | host | no | Too many runs waiting; the caller says so and tries later. |

## Versioning
`v` (in `hello` and `run`) changes only for a change the other side cannot ignore. New optional fields, new tasks and new codes are added without changing it.

## Tests
- P1-03: every message round-trips in Rust and Python, and the Python models equal the JSON Schema.
- P1-04 (a fake worker, a test binary): start, `hello`, `run`, progress, result, error, cancel (and a worker that ignores it), `start_timeout`, `stalled`, `crashed`, the time limit, the memory limit, the disk limit, output checks (a path with `..`, a link, a wrong hash), reuse by input hash, the retry table, `interrupted` after a restart, the lanes, and the network block.
- P1-05: the protocol loop with `noop.echo`; standard output carries only protocol lines even when a library prints; the audit hook refuses a socket and a write outside the run folder.
- P1-06 (a fake engine pack: test programs standing in for AliceVision's, writing synthetic outputs in AliceVision's formats until a real run is recorded): the stage order of each pipeline, `card_check` refusing too few markers before `image_matching`, `scale` given the card positions times `scale_bar_mm / 100`, a manifest whose `build` is not `refab` treated as no engine pack, and `other_gpu` running `draft` on `cpu`. P1-06 records the real runs from the P1-15 engine pack, on `cuda` and `cpu`, with their times (the `cpu` times to measure).
- P1-22: the rule list built from an install folder (and equal to `pack.toml`'s programs), the check for each way a rule can be wrong, a run refused before it is queued when its worker program or an engine program has no rule in place (and run when they do), all against rules held in memory on every platform; on Windows, against the real Windows Firewall, `add`, `check` and `remove` (only when the test runs as administrator, as GitHub's Windows runners do), and the job object's memory limit ending a run over it (`memory_exceeded`), with the fake worker and with the real worker when the Python environment exists (CI's Windows job makes it).
- G-03 (ADR-0048): `server_rule_is_private_profile_local_subnet_only` (the server's rule and its exact `netsh` command; each way it can be wrong, a Public or Domain profile included, is not in place), `firewall_status_reports_each_rule` (in place, missing, wrong and not checkable, and the JSON line), `add`, `check` and `remove` over the whole list in memory; on Windows, the real-firewall test above adds, reads back and removes the server's rule with the workers' rules.
- P1-07: the scale check on recorded `markers` with known positions: each confidence band, `scale_inconsistent`, and fewer than 4 markers.
