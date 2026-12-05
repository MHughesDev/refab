---
title: Bed surfaces, cleaning and which material suits each
applies_to: [any]
topic: bed_surfaces
summary: How PEI (smooth and textured), glass, spring steel sheets and build tape differ, how to clean each, and which filaments stick well to each. Use it when choosing or changing a surface, or when prints stop sticking.
updated: 2026-12-03
sources:
  - title: Prusa Knowledge Base, print sheets and adhesion
    url: https://help.prusa3d.com/
  - title: Ellis' Print Tuning Guide
    url: https://ellis3dp.com/Print-Tuning-Guide/
  - title: Simplify3D, print quality troubleshooting (not sticking to the bed)
    url: https://www.simplify3d.com/resources/print-quality-troubleshooting/
licence: MIT
---

## Smooth PEI
- Very flat, glossy bottom on prints. Grips PLA, PETG (too well; see below), ABS and ASA.
- Clean with isopropyl alcohol before most prints, and with warm water and dish soap now and then to remove skin oil.
- PETG can bond so hard it tears the PEI. Use a release layer (glue stick or window cleaner) for PETG.

## Textured PEI (powder-coated)
- Textured bottom, hides small first-layer flaws. Easy release when cool.
- Good for PLA, PETG (no release layer needed), ABS, ASA and TPU.
- Clean with warm water and dish soap. Isopropyl alcohol for a quick wipe.
- Needs a slightly closer first layer than smooth PEI.

## Glass
- Very flat, glossy bottom. Heavy and slow to heat.
- PLA sticks well when the glass is clean and at about 60 °C. PETG may stick too well and chip the glass: use glue stick as a release layer.
- ABS and nylon usually need glue stick or a special coating.
- Clean with glass cleaner or isopropyl alcohol. Let the glass cool before removing prints.

## Spring steel sheets
- A thin magnetic steel sheet coated with PEI or another surface. Flex it when cool and prints pop off.
- Keep the magnet base and the back of the sheet free of crumbs: anything under the sheet makes a bump.
- Store sheets flat. A bent sheet does not lie flat.

## Build tape and other films
- Blue painter's tape: cheap, good for PLA on an unheated bed. Replace when torn.
- Kapton (polyimide) tape: for ABS on a hot bed. Fit it without bubbles.
- Replace tape when it is scratched or shiny with use.

## Quick guide to materials
| Filament | Good surfaces | Notes |
|---|---|---|
| PLA | textured or smooth PEI, glass, blue tape | Bed about 55 to 65 °C |
| PETG | textured PEI, smooth PEI or glass with a release layer | Can bond too hard |
| ABS, ASA | PEI, Kapton, glass with glue | Bed about 90 to 110 °C, enclosure helps |
| TPU | textured PEI, glass with glue | Releases hard from smooth PEI |
| Nylon | glue stick on PEI, special nylon sheets | Dry it first |

## Changing the surface
1. Tell the Assistant which surface is now fitted. It records the bed surface with `update_printer_setup` and adds a logbook entry with `log_printer_event`, kind bed surface changed.
2. A new surface may change the first-layer height. Check it: `z-offset-first-layer`.
