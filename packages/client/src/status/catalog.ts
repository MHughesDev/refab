// The catalog of printer profiles (printers-api.md, "Printer profile", "The
// catalog", the source of truth for these values; G-01): one table, used by
// the phone (the SettingsCard's `machine_profile` form and Add printer) and
// the Windows window (Add printer). The profile form prefills from the
// profile a printer matches (`matchCatalog`, the longest match), and saving
// records the pick as `machine.catalog_profile`. Its values fill the
// effective profile only where neither the person nor the printer gives one,
// and never set a cap until the person saves them as theirs.

import type { CatalogProfile } from './profile.ts';

export const MACHINE_PROFILES: readonly CatalogProfile[] = [
  {
    id: 'creality_ender_3',
    label: 'Creality Ender 3 (stock firmware)',
    make: 'Creality',
    model: 'Ender 3',
    match: ['Ender 3'],
    values: {
      build_volume_mm: { x: 220, y: 220, z: 250 },
      nozzle_diameter_mm: 0.4,
      max_nozzle_c: 260,
      max_bed_c: 110,
      heated_bed: true,
    },
  },
  {
    id: 'creality_ender_3_pro',
    label: 'Creality Ender 3 Pro (stock firmware)',
    make: 'Creality',
    model: 'Ender 3 Pro',
    match: ['Ender 3 Pro'],
    values: {
      build_volume_mm: { x: 220, y: 220, z: 250 },
      nozzle_diameter_mm: 0.4,
      extruder: 'bowden',
      leveling: 'manual',
      max_nozzle_c: 255,
      max_bed_c: 110,
      heated_bed: true,
    },
  },
  {
    id: 'creality_ender_3_v2',
    label: 'Creality Ender 3 V2 (stock firmware)',
    make: 'Creality',
    model: 'Ender 3 V2',
    match: ['Ender 3 V2'],
    values: {
      build_volume_mm: { x: 220, y: 220, z: 250 },
      nozzle_diameter_mm: 0.4,
      extruder: 'bowden',
      leveling: 'manual',
      max_nozzle_c: 255,
      max_bed_c: 100,
      heated_bed: true,
    },
  },
  {
    id: 'creality_ender_3_s1',
    label: 'Creality Ender 3 S1 (stock firmware)',
    make: 'Creality',
    model: 'Ender 3 S1',
    match: ['Ender 3 S1'],
    values: {
      build_volume_mm: { x: 220, y: 220, z: 270 },
      nozzle_diameter_mm: 0.4,
      extruder: 'direct',
      leveling: 'abl',
      max_nozzle_c: 260,
      max_bed_c: 100,
      heated_bed: true,
    },
  },
];
