---
title: Level with a probe and save a mesh (Marlin)
applies_to: [marlin]
topic: levelling
summary: Use a BLTouch, CR Touch or inductive probe on a Marlin printer to measure the bed, store the mesh and set the probe's Z offset. Use it after fitting a probe or when prints come out uneven despite the probe.
updated: 2026-12-03
sources:
  - title: Marlin, automatic bed levelling
    url: https://marlinfw.org/docs/features/auto_bed_leveling.html
  - title: Marlin, unified bed levelling
    url: https://marlinfw.org/docs/features/unified_bed_leveling.html
  - title: Marlin, BLTouch
    url: https://marlinfw.org/docs/features/bltouch.html
licence: MIT
---

## What a probe does
A probe touches (or senses) the bed at a grid of points. The firmware stores the heights as a mesh and tilts each move to follow the bed. The probe still needs the bed roughly level by hand first, and it needs a correct Z offset: the distance between the probe's trigger point and the nozzle tip.

## Before you probe
1. Level the bed roughly by hand (`marlin-manual-levelling`). A mesh corrects small errors, not large ones.
2. Check the probe works. A BLTouch pin drops and lifts with a short self-test light when the printer powers on. An inductive probe has a light that turns on near a metal bed.
3. Heat the bed to printing temperature: Heat in the Refab app, or the Assistant's `set_temperature`.

## Probe the bed
Probing moves the printer. The person runs it from the printer's own screen.
1. On the printer's screen, open the levelling menu (often Motion or Prepare, then Bed Levelling or Auto Build Mesh).
2. Start the probing. Stay by the printer until it finishes.
3. Store the result from the same menu (Store Settings or Save Mesh). Stock Ender 3 firmware with a CR Touch saves it when the probe run ends.

## Set the Z offset
1. On the printer's screen, open the Z offset or Probe Z offset setting.
2. Start a first-layer test (see `z-offset-first-layer`) and adjust the offset in small steps while it prints, or with the paper method at the bed's centre.
3. Store the settings from the printer's menu.

## Make sure the mesh is used
1. Your slicer's start code must load the mesh after homing. Most stock printer profiles in slicers already do this; the person checks the start code in the slicer. Start code is a safety setting in Refab, so only the person changes it there.

## Record it
1. Tell the Assistant the probe is fitted and a mesh is saved. It records the probe and levelling method with `update_printer_setup` and adds a logbook entry with `log_printer_event`.
2. Refab also reads the mesh state when the printer connects, and the logbook asks "Did you relevel?" when it changes.
