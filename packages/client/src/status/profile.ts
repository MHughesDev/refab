// "This printer" on the printer page (app-ui.md, "Printers and the printer
// page", part 5): the printer's facts in plain words. Today it reads what
// exists: the connection, and the machine profile's values in the printer's
// settings when one was picked (`machine.*`). M1-22 adds the effective
// profile (`get_printer_profile`, ADR-0033) with each value's source; M1-23
// swaps this one reader for it and adds `Change`.

import type { PrinterRecord, PrinterSettingsDoc } from '../api/types.ts';

/** Where a value comes from (shown as a small mark once M1-22 reports it). */
export type ProfileSource = 'printer' | 'catalog' | 'person';

export interface ProfileFact {
  id: string;
  label: string;
  value: string;
  source?: ProfileSource;
}

function num(v: unknown): number | undefined {
  return typeof v === 'number' && Number.isFinite(v) ? v : undefined;
}

/** A nested value of the resolved settings by dotted key (`machine.max_nozzle_c`). */
function at(settings: PrinterSettingsDoc | undefined, key: string): unknown {
  let node: unknown = settings?.resolved;
  for (const part of key.split('.')) {
    if (!node || typeof node !== 'object') return undefined;
    node = (node as Record<string, unknown>)[part];
  }
  return node;
}

/** The printer's facts the page shows, in order; only what is known. */
export function readPrinterProfile(printer: PrinterRecord, settings: PrinterSettingsDoc | undefined): ProfileFact[] {
  const facts: ProfileFact[] = [];
  const volume = at(settings, 'machine.build_volume_mm') as { x?: unknown; y?: unknown; z?: unknown } | undefined;
  const [x, y, z] = [num(volume?.x), num(volume?.y), num(volume?.z)];
  if (x !== undefined && y !== undefined) facts.push({ id: 'bed', label: 'Bed size', value: z !== undefined ? `${x} × ${y} × ${z} mm` : `${x} × ${y} mm` });
  const nozzle = num(at(settings, 'machine.nozzle_diameter_mm'));
  if (nozzle !== undefined) facts.push({ id: 'nozzle', label: 'Nozzle', value: `${nozzle} mm` });
  const maxNozzle = num(at(settings, 'machine.max_nozzle_c'));
  const maxBed = num(at(settings, 'machine.max_bed_c'));
  if (maxNozzle !== undefined || maxBed !== undefined) {
    facts.push({
      id: 'hottest',
      label: 'Hottest allowed',
      value: [maxNozzle !== undefined ? `Nozzle ${maxNozzle}°` : undefined, maxBed !== undefined ? `Bed ${maxBed}°` : undefined].filter(Boolean).join(' · '),
    });
  }
  const make = at(settings, 'identity.make');
  const model = at(settings, 'identity.model');
  if (typeof model === 'string' && model) facts.push({ id: 'model', label: 'Model', value: typeof make === 'string' && make ? `${make} ${model}` : model });
  const c = printer.connection;
  facts.push({ id: 'connection', label: 'Connection', value: c.kind === 'usb' ? `USB · ${c.port}` : `Network · ${c.host}` });
  return facts;
}
