// The app's machine profiles (printers-api.md, "The catalog"): the same one
// table the phone has (apps/mobile/src/a2ui/catalogs/refab-catalog.ts). A
// picked profile is saved as one settings change by the person.

export const MACHINE_PROFILES = [
  {
    id: "creality_ender3_stock",
    label: "Creality Ender 3 (stock firmware)",
    about: "Bed 220 × 220 × 250 mm, a 0.4 mm nozzle, hottest nozzle 260°, hottest bed 110°.",
    settings: {
      "machine.build_volume_mm": { x: 220, y: 220, z: 250 },
      "machine.nozzle_diameter_mm": 0.4,
      "machine.max_nozzle_c": 260,
      "machine.max_bed_c": 110,
      "identity.make": "Creality",
      "identity.model": "Ender 3",
    },
  },
] as const satisfies readonly { id: string; label: string; about: string; settings: Record<string, unknown> }[];

/** A USB printer's serial speed: Marlin on the Ender 3 talks at 115200 baud. */
export const USB_BAUD = 115200;
