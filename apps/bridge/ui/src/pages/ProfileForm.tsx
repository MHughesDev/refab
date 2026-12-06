// `Edit` on `This printer` (desktop-app.md, "A printer"): the profile's
// main values as a form, saved as one settings change on the printer's
// layer (`PATCH /v1/settings/printer/{printer_id}`), a human-only change
// from the `Save` click. Only the values the person changed are sent, with
// the version of the profile the form was filled from (G-04): if the
// printer's layer moved on since, the form refills with the values now and
// the next `Save` sends their version.

import { useState, type FormEvent } from "react";
import { isVersionConflict, PROFILE_CHANGED_WORDS } from "@refab/client";
import { useServer } from "../context";
import { onPress } from "../press";
import type { PrinterProfile } from "../server";
import { Panel, Result } from "../ui";
import { levelingWord } from "../words";

interface Fields {
  x: string;
  y: string;
  z: string;
  nozzle: string;
  maxNozzle: string;
  maxBed: string;
  heatedBed: boolean;
  leveling: string;
}

function fieldsOf(p: PrinterProfile): Fields {
  const v = p.values;
  const num = (x: number | null | undefined) => (x === null || x === undefined ? "" : String(x));
  return {
    x: num(v.build_volume_mm?.value?.x),
    y: num(v.build_volume_mm?.value?.y),
    z: num(v.build_volume_mm?.value?.z),
    nozzle: num(v.nozzle_diameter_mm?.value),
    maxNozzle: num(v.max_nozzle_c?.value),
    maxBed: num(v.max_bed_c?.value),
    heatedBed: v.heated_bed?.value ?? true,
    leveling: v.leveling?.value ?? "",
  };
}

/** The settings change for what the person changed; a message if a value is not a number in range. */
export function profileChange(before: Fields, after: Fields): { set: Record<string, unknown> } | string {
  const set: Record<string, unknown> = {};
  const number = (s: string, label: string, min: number, max: number): number | string => {
    const v = Number(s);
    if (s.trim() === "" || !Number.isFinite(v) || v < min || v > max) return `${label}: a number from ${min} to ${max}.`;
    return v;
  };
  if (after.x !== before.x || after.y !== before.y || after.z !== before.z) {
    const x = number(after.x, "Width", 10, 2000);
    const y = number(after.y, "Depth", 10, 2000);
    const z = number(after.z, "Height", 10, 2000);
    for (const v of [x, y, z]) if (typeof v === "string") return v;
    set["machine.build_volume_mm"] = { x, y, z };
  }
  const pairs: [keyof Fields, string, string, number, number][] = [
    ["nozzle", "machine.nozzle_diameter_mm", "Nozzle", 0.1, 2],
    ["maxNozzle", "machine.max_nozzle_c", "Hottest nozzle", 150, 500],
    ["maxBed", "machine.max_bed_c", "Hottest bed", 0, 150],
  ];
  for (const [field, key, label, min, max] of pairs) {
    if (after[field] === before[field]) continue;
    const v = number(String(after[field]), label, min, max);
    if (typeof v === "string") return v;
    set[key] = v;
  }
  if (after.heatedBed !== before.heatedBed) set["machine.heated_bed"] = after.heatedBed;
  if (after.leveling !== before.leveling && after.leveling) set["machine.leveling"] = after.leveling;
  return { set };
}

export function ProfileForm({ printerId, profile, onClose, onSaved }: { printerId: string; profile: PrinterProfile; onClose: () => void; onSaved: () => void }) {
  const server = useServer();
  /** The profile the form was filled from: its values and its version. */
  const [seen, setSeen] = useState(profile);
  const [before, setBefore] = useState(() => fieldsOf(profile));
  const [f, setF] = useState(before);
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<{ ok: boolean; text: string } | null>(null);
  const put = (patch: Partial<Fields>) => setF((old) => ({ ...old, ...patch }));
  const save = async (e: FormEvent) => {
    e.preventDefault();
    const change = profileChange(before, f);
    if (typeof change === "string") {
      setResult({ ok: false, text: change });
      return;
    }
    if (Object.keys(change.set).length === 0) {
      onClose();
      return;
    }
    setBusy(true);
    setResult(null);
    try {
      await server.changePrinterSettings(printerId as never, { ...change, base_version: seen.version } as never);
      onSaved();
    } catch (err) {
      if (isVersionConflict(err)) {
        // The profile changed since: show the values now; the next Save sends their version.
        try {
          const now = await server.getPrinterProfile(printerId as never);
          setSeen(now);
          setBefore(fieldsOf(now));
          setF(fieldsOf(now));
          setResult({ ok: false, text: PROFILE_CHANGED_WORDS });
        } catch (again) {
          setResult({ ok: false, text: again instanceof Error ? again.message : "That did not go through. Try again." });
        }
        return;
      }
      setResult({ ok: false, text: err instanceof Error ? err.message : "That did not go through. Try again." });
    } finally {
      setBusy(false);
    }
  };
  const num = (id: keyof Fields, label: string, unit: string) => (
    <div className="field">
      <label htmlFor={`profile-${id}`}>{label}</label>
      <span className="with-unit">
        <input id={`profile-${id}`} inputMode="decimal" autoComplete="off" value={String(f[id])} onChange={(e) => put({ [id]: e.target.value })} />
        <span className="muted">{unit}</span>
      </span>
    </div>
  );
  return (
    <Panel title="This printer" onClose={onClose}>
      <form className="stack" onSubmit={onPress(save)}>
        <fieldset>
          <legend>Bed size</legend>
          <div className="field-row">
            {num("x", "Width", "mm")}
            {num("y", "Depth", "mm")}
            {num("z", "Height", "mm")}
          </div>
        </fieldset>
        {num("nozzle", "Nozzle", "mm")}
        {num("maxNozzle", "Hottest nozzle", "°")}
        {num("maxBed", "Hottest bed", "°")}
        <label className="tick">
          <input type="checkbox" checked={f.heatedBed} onChange={(e) => put({ heatedBed: e.target.checked })} />
          Heated bed
        </label>
        <div className="field">
          <label htmlFor="profile-leveling">Bed levelling</label>
          <select id="profile-leveling" value={f.leveling} onChange={(e) => put({ leveling: e.target.value })}>
            {!f.leveling && <option value="">Not known</option>}
            {["none", "manual", "abl", "mesh"].map((v) => (
              <option key={v} value={v}>
                {levelingWord(v)}
              </option>
            ))}
          </select>
        </div>
        <Result result={result} />
        <div className="panel-actions">
          <button type="button" className="outlined" onClick={onClose}>
            Cancel
          </button>
          <button type="submit" className="primary" disabled={busy}>
            {busy ? "Saving…" : "Save"}
          </button>
        </div>
      </form>
    </Panel>
  );
}
