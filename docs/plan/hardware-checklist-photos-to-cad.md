# Hardware checklist: Photos → CAD on your PC and the Ender 3

P1's exit criteria (`docs/roadmap.md`, "P1 — Photos → CAD") run as end-to-end tests in `tests/e2e/tests/photos_cad.rs` (P1-12) against the real server and the real Python workers, with fakes for what CI does not have: a fake AliceVision engine pack that "reconstructs" a known 40 × 40 × 30 mm box, a fake slicer and a fake Marlin printer. This checklist is the check with the real things: your photos, the scan engine on your PC's graphics, the CAD worker, your own slicer and your Ender 3. You run it on your Windows PC and phone and send back what each step asks for. P1 is done when this checklist has been run.

What comes back is used twice: the measured numbers settle the thresholds the specs mark "to confirm" (scan time, the CPU tier's accuracy, the scale card's marker size), and the logs and files of a real scan become fixtures, so CI tests what a real engine does.

## Which criterion is checked where

| P1 exit criterion | Automated test (`tests/e2e/tests/photos_cad.rs`) | Step here |
|---|---|---|
| A bracket designed from a description and measurements prints on the Ender 3 from the phone | `e2e_p1_bracket_from_description_prints_from_phone` (the Assistant in the app, the CAD worker on build123d, the person's approval, the fake slicer, the bridge's gate, the fake Ender 3) | 3 |
| A scanned object, with the scale card, reconstructs within 1 mm on a 50 mm feature on the CUDA tier | `e2e_p1_scan_with_scale_card_within_1mm_on_cuda` (the fake engine pack's box within 1 mm, `high` confidence, also with a card printed at 95 %) | 4, 5 |
| The CPU tier produces a draft and says so | `e2e_p1_scan_on_cpu_tier_is_a_draft_and_says_so` | 6 |
| The CAD worker refuses any design document outside the schema; no model-written code runs | `e2e_p1_design_outside_schema_refused_and_no_code_runs` (and, ignored until fixed, `e2e_p1_server_refuses_a_division_by_zero_before_storing`, `e2e_p1_build_failure_keeps_the_workers_errors`) | 3 (what the Assistant does), automated otherwise |
| Workers have no network access and are stopped by their time and memory limits | `e2e_p1_workers_have_no_network_and_are_stopped_by_limits` (Linux); refab-api's worker tests in CI's Windows job | 7 |
| Every shipped component passes the licence check, with Open CASCADE as the one named LGPL exception | `just licenses` (CI's licence job); `e2e_p1_lgpl_exception_is_open_cascade_only` | 1, 8 |

Also from `photos-to-cad.md`, "Tests": a part larger than the Ender 3 split into pieces that fit (`e2e_p1_large_part_split_into_pieces_that_fit_and_approved_by_person`; slicing each piece is `e2e_p1_split_pieces_slice_as_their_own_jobs`, ignored until fixed), a design with no printer chosen made for the largest (`e2e_p1_no_printer_chosen_designs_for_the_largest`), and no engine pack (`e2e_p1_no_engine_pack_refuses_scans_only`). Step 9 tries the split on paper only; it prints nothing.

The automated tests need the workers' Python environment (`uv sync`); without it they say so and pass. Run them with `uv sync --locked --all-packages` then `cargo test -p refab-e2e --test photos_cad`.

## Safety first
Read the Ender 3 checklist's **Safety first** ([hardware-checklist-ender3.md](hardware-checklist-ender3.md)) before every session; it applies to every print here. In short: stay at the printer for every print, clear the bed, know where the power switch is, PLA settings only (hotend 200 °C, bed 60 °C), and switch off if anything looks or smells wrong.

Nothing a design or a scan does heats or moves the printer. A printed part reaches the printer only as a print job: sliced, scanned by Refab's G-code check, approved by you on the phone with the bed clear, and checked again by the bridge.

## What you need
- **The PC, the phone and the Ender 3 set up** as in [Installing Refab for the hardware test](hardware-test-install.md), with the Ender 3 checklist's steps 1–5 passed (the printer connects and prints a cube from the app). Use a build that has the CAD worker (the workers folder with our OCP wheel, P1-18); if step 3's design never builds, say so: the build lacks it.
- **Your slicer**: OrcaSlicer or PrusaSlicer, installed **by you** from its own website. Refab never downloads or bundles a slicer; it finds it, or you choose its program in the Refab window under **Settings › Slicer**. Use its stock Ender 3 profile once in the slicer itself so you know it works.
- **The scan engine** (optional, for steps 4–6): the engine pack, `<install folder>\engines\alicevision\`. From W-11 (ADR-0060) there is no button: ask for a design from photos once (it is refused while the engine is missing) and Refab adds the engine by itself; **Settings › Scanning** shows the download's progress. It downloads `Refab_X.Y.Z_engine-pack.zip` from the release of the version you installed, shows its progress, checks it against the size and SHA-256 built into Refab and adds it with no administrator prompt, then the card shows **Scan engine** with its version. Send back how long the download took and anything it said. A build from a CI run, not a release, has no built-in values and says it does not offer the scan engine: then take the `refab-engine-pack-…` artefact of a green run of `.github/workflows/engine-pack.yml` and unzip it into that folder, so that `engines\alicevision\engine.json` exists, and restart Refab. Without it, steps 4–6 are "not run (no engine pack)". After the run, **Remove the scan engine** (it asks first) should leave no `engines\alicevision\` folder; add it again if you continue.
- **A printer for paper** (A4 or Letter) and a **ruler** with millimetres.
- **Digital calipers** (0.01 mm).
- **A test object** with one flat-to-flat dimension of about **50 mm** that you can measure with the calipers: matte, opaque, with some texture or print on it (a wooden toy block, a small cardboard box with printing, a matte PLA block you printed earlier). Not shiny, not transparent, not plain white or black. Measure that dimension three times and note the average to 0.1 mm.
- PLA loaded in the Ender 3.

## Steps
Each step says what to do, what should happen, and what to send back. If a step does not go as expected, stop there, make the printer safe, and send back what you saw. Screenshots of the chat are welcome; never send your API key or a printer access code.

### 1. Record the PC
**Do:** In the Refab window, open **Settings** and find the compute section (the tier card). On the phone, open **☰ → Settings** and find the same. In the Refab window, check **Settings › Slicer**.

**Expected:** the window and the app show the same tier: **CUDA** with your NVIDIA GPU's name if you have one Refab can use, **Other GPU** for AMD or Intel (which scans on the processor for now), **CPU only** otherwise; no pin (**Pinned: none**). The engine pack shows as installed with its version, or **Add the scan engine**. The slicer page names your slicer and its version.

**Send back:** your GPU's name and its driver version (*Device Manager → Display adapters*, or `nvidia-smi` for NVIDIA), the tier Refab shows, the engine pack's version (or "none"), the slicer and version Refab found, and the Refab version (*Settings → About*, or the installer's file name).

### 2. Print the scale card
**Do:** On the phone, ask the Assistant "I want to scan something", or open the scale card from the tray (**Print the scale card**). Print the PDF on A4 or Letter at **100 % / Actual size**, never "Fit to page". Measure the black check bar below the frame with the ruler.

**Expected:** the page shows 12 circular markers round a dashed free area, a 100 mm bar and the words "Refab scale card v1. Print at 100 % (actual size). This bar must measure 100 mm." The bar measures 100 mm (99.5–100.5 is fine).

**Send back:** the paper size, what the bar measured, and a photo of the printed card.

### 3. A bracket from a description, printed from the phone
**Do:** In the phone's chat, type: *Design an L-bracket for a shelf: 60 mm wide, 40 mm legs, 5 mm thick, with two M5 screw holes in each leg. PLA, for the Ender 3.* Answer the Assistant's questions. When the 3D preview card shows the bracket, check its key dimensions, then tap **Approve for printing**. Ask it to print on the Ender 3. Read the slice summary, clear the bed, approve the print on the approval card (ticking that the bed is clear) and stay with the printer until it finishes. Then ask for one change, for example *make it 80 mm wide*, and look at the new preview; do not print it.

**Expected:**
- The Assistant asks what it still needs in one round (what it is for, the material, the exact dimensions), says it designs for the Ender 3, and never shows or asks you to run code.
- Within about a minute the 3D preview card shows the bracket with its key dimensions (width 60, depth 40, height 40, thickness 5, hole 5.5 mm), its size 60 × 40 × 40 mm, and that it fits the Ender 3.
- The slice summary gives a time, the filament, and temperatures within your caps (PLA, about 200 °C and 60 °C). The print waits for your approval; nothing moves before.
- The printed bracket: width 60 mm and thickness 5 mm within about 0.3 mm; an M5 screw goes through each hole.
- The change makes version 2 with its own preview and its own **Approve for printing**; version 1 stays approved.

**Send back:** screenshots of the chat from your first message to the slice summary; how long the design took from your message to the preview, and the slicing; the slice summary; your caliper readings of the width, a leg's thickness and a hole; whether the screws fit; a photo of the bracket; and anything that did not match.

### 4. Scan the test object (your PC's tier)
**Do:** Lay the scale card flat on a table in even, bright light without hard shadows, and put the test object on its free middle area. In the chat, type: *Scan this object so I can make a copy.* Read what the Assistant says about your PC. In the capture card: enter what the check bar measured (step 2), then take the photos the card asks for, moving the phone round the object, never the object or the card: a ring about 30° above the table (about 24 photos), a ring about 60° above (about 24), and a few from straight above; **40–60 photos**, the card in view in most of them, the object about half the frame. Tap **Done**. Note the time.

**Expected:**
- Before the scan the Assistant says what your tier means: on **CUDA**, full quality and about 10–20 minutes for 40 photos; on **Other GPU** or **CPU only**, a coarse draft on the processor, with no time promised, and it offers to design from measurements instead.
- The app shows the scan's progress by stage. At the end the Assistant reports the scan's size and the scale confidence (`high`, `medium` or `low`), and asks you to measure one dimension with calipers.
- On **CUDA**: confidence `high`.

**Send back:** the tier, the number of photos, the time from **Done** to the Assistant's report, the confidence, the scan's size as the Assistant gave it, any error the Assistant passed on (for example "the card was not seen well enough"), and screenshots of the capture card and the report. Keep the photos on the phone: we may ask for them as a test fixture.

### 5. Check the scan within 1 mm on the 50 mm feature (CUDA)
**Do:** Ask the Assistant to measure the scan along your 50 mm dimension, for example *How wide is the scan along X?* or *Measure the scan's bounding box.* Compare with your caliper average.

**Expected (CUDA tier):** the scan's value is within **1 mm** of your calipers on the 50 mm feature.

**Send back:** your caliper average, the scan's value, and the difference. On a PC without CUDA, send the same numbers: they are the draft's accuracy, which step 6 measures.

### 6. The CPU tier: a draft, and it says so
**Do:** If step 4 ran on **CUDA**: pin the tier to **CPU only** (the Refab window's compute card, or the app's Settings) and scan the same object again as in steps 4 and 5 (a new design). Then remove the pin. If step 4 already ran on **Other GPU** or **CPU only**, this step is step 4: send back the same numbers here.

**Expected:** the Assistant says the scan runs on the processor, is a coarse draft fine for overall size but not fine detail, and (with the pin) "Scans are limited to the processor in Settings." The scan takes longer than on CUDA. Its report says it is a draft.

**Send back:** the time from **Done** to the report, the confidence, the scan's value on the 50 mm feature against your calipers, and what the Assistant said before and after the scan.

### 7. The workers' fence on Windows
**Do:** Open PowerShell (not as administrator) and run:

```powershell
Get-NetFirewallRule -Direction Outbound -Action Block | Where-Object DisplayName -like '*Refab*' | Format-Table DisplayName, Enabled, Profile
Get-NetFirewallRule -Direction Outbound -Action Block | Where-Object DisplayName -like '*Refab*' | Get-NetFirewallApplicationFilter | Format-Table Program
```

During a scan or a design build (step 3 or 4), open *Task Manager → Details* and find the workers' `python.exe` (under the Refab install folder): right-click the column headers, **Select columns**, tick **Job object ID** if your Windows offers it.

**Expected:** outbound **Block** rules, enabled on every profile, for `<install folder>\workers\python\python.exe` and for the engine pack's programs (`engines\alicevision\bin\*.exe`), added by the installer (`worker-protocol.md`, "The worker process"). The worker's `python.exe` runs inside a job object while it works and is gone when the run ends.

**Send back:** the output of both commands (it holds program paths, no secrets), and whether the worker showed a job object.

### 8. Licences in the install
**Do:** Open the Refab install folder. Look at `workers\licences-native.md`, the third-party notices the installer put in the install folder (`THIRD-PARTY-NOTICES.txt`, also under **Settings › About → Open-source licences → Show**), and, if the engine pack is installed, `engines\alicevision\licences\`. Look at the CI run of the commit you installed: its **licenses** job.

**Expected:** `workers\licences-native.md` lists every native file of the workers with its licence. The notices include Open CASCADE's licence (LGPL-2.1 with the Open CASCADE exception) and where to get its exact source. The OCCT libraries are in their own folder (`workers\python\Lib\site-packages\OCP\occt` or similar) under their real `TK*.dll` names. The engine pack's `licences\` holds a `licences.md` and the licence of each library in it. The **licenses** job is green.

**Send back:** whether each of these is there (and its path), and the link to the green licence job.

### 9. A part too large for the Ender 3 (no print)
**Do:** In the chat: *Design the same bracket but 300 mm wide and 15 mm thick.* When the Assistant says it does not fit, agree to the split it proposes. Look at the pieces in the 3D preview card. Do not approve or print it.

**Expected:** the Assistant says the part is 300 × 40 × 40 mm, larger than the Ender 3's 220 × 220 × 250 mm, and proposes a split (where, how many pieces, pins). After you agree, the preview shows two pieces, numbered, each with its size and that it fits, and how they join.

**Send back:** screenshots of the explanation and of the pieces, and anything confusing in how it was explained.

## Results
Filled in by the orchestrator from what you send back: the date, the PC's GPU and tier, the Refab version, and for each step: passed, failed (with what was seen), or not run (with why).

| Step | Result | Notes |
|---|---|---|
| 1. Record the PC | not run yet | |
| 2. Print the scale card | not run yet | |
| 3. A bracket from a description, printed from the phone | not run yet | |
| 4. Scan the test object | not run yet | |
| 5. Within 1 mm on the 50 mm feature (CUDA) | not run yet | |
| 6. The CPU tier: a draft, and it says so | not run yet | |
| 7. The workers' fence on Windows | not run yet | |
| 8. Licences in the install | not run yet | |
| 9. A part too large for the Ender 3 | not run yet | |
