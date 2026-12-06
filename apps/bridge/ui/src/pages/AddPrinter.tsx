// Add printer (desktop-app.md "Printers"; app-ui.md "Add printer"), in a
// panel: 1. `Find your printer` lists what the scan found; the person picks
// one, names it, and adds it. 2. `Is this right?` shows what was read from
// it, with the sources; `Looks right` saves the ticked catalog profile (its
// own click) and nothing else. Then the printer page opens. Every write is
// the person's own click, one press each. The catalog and the match are the
// phone's (packages/client; printers-api.md, "Matching a printer to the
// catalog"; G-01).

import { useEffect, useState, type FormEvent } from "react";
import {
  MACHINE_PROFILES,
  catalogChange,
  catalogHints,
  isVersionConflict,
  matchCatalog,
  networkConnection,
  parseTyped,
  PROFILE_CHANGED_WORDS,
  type AddPrinterRequest,
  type CatalogProfile,
  type FoundPrinter,
  type PrinterRecord,
  type ScanResponse,
} from "@refab/client";
import { USB_BAUD } from "../catalog";
import { useApi, useServer } from "../context";
import { onPress } from "../press";
import { addNetworkPrinter, type PrinterProfile } from "../server";
import { Panel, Result } from "../ui";
import { profileLines } from "../words";

/** The profile offered, unticked, when the printer matches none. */
const FALLBACK = MACHINE_PROFILES.find((p) => p.id === "creality_ender_3") ?? MACHINE_PROFILES[0]!;

/** What a catalog profile sets, in words. */
export function catalogAbout(p: CatalogProfile): string {
  const v = p.values;
  const parts: string[] = [];
  if (v.build_volume_mm) parts.push(`Bed ${v.build_volume_mm.x} × ${v.build_volume_mm.y} × ${v.build_volume_mm.z} mm`);
  if (v.nozzle_diameter_mm) parts.push(`a ${v.nozzle_diameter_mm} mm nozzle`);
  if (v.max_nozzle_c) parts.push(`hottest nozzle ${v.max_nozzle_c}°`);
  if (v.max_bed_c) parts.push(`hottest bed ${v.max_bed_c}°`);
  return parts.length > 0 ? `${parts.join(", ")}.` : "";
}

export const NOT_LISTED_HELP =
  "Use a USB data cable (some cables only charge) straight into the PC, and switch the printer on. If Windows does not see it, install the driver for its USB chip (often CH340), then scan again.";

function messageOf(e: unknown): string {
  return e instanceof Error && e.message ? e.message : "That did not go through. Try again.";
}

/** The row's words: its name where known, else its connection. */
export function foundLabel(f: FoundPrinter): string {
  return f.name ?? f.model ?? whereOf(f);
}

export function whereOf(f: FoundPrinter): string {
  if (f.transport === "usb") return f.address ? `USB · ${f.address}` : "USB";
  return f.address ? `Network · ${f.address}` : "Network";
}

/** A found printer the person can add here: a network one only once this PC has checked it (ADR-0045). */
export function addable(f: FoundPrinter): boolean {
  if (f.added_printer_id || !f.driver || !f.address) return false;
  return f.transport === "usb" || (f.transport === "network" && f.checked === true);
}

/** The pill on a found row. */
function markOf(f: FoundPrinter): string {
  if (f.added_printer_id) return "Added";
  if (f.transport === "network" && f.checked !== true) return "Type its address";
  if (!addable(f)) return "Not supported yet";
  return f.needs_key ? "Needs its API key" : "New";
}

export const TYPED_HELP = "On the same network as this PC? Type the printer's address, like 192.168.1.50 or voron.local:7125.";

type Scan = { phase: "looking" } | { phase: "done"; result: ScanResponse } | { phase: "error"; message: string };

export function AddPrinter({
  scan,
  onRescan,
  onClose,
  onDone,
}: {
  /** The scan the person's click started. */
  scan: Promise<ScanResponse>;
  /** `Scan again`: the parent starts a new scan from this click. */
  onRescan: () => void;
  onClose: () => void;
  onDone: (printerId: string, edit: boolean) => void;
}) {
  const server = useServer();
  const tray = useApi();
  const [typed, setTyped] = useState("");
  const [checked, setChecked] = useState<FoundPrinter[]>([]);
  const [typedError, setTypedError] = useState<string | null>(null);
  const [state, setState] = useState<Scan>({ phase: "looking" });
  const [picked, setPicked] = useState<FoundPrinter | null>(null);
  const [name, setName] = useState("");
  const [code, setCode] = useState("");
  /** The person's tick; `null` until they change it (then: on when the printer matches). */
  const [withProfile, setWithProfile] = useState<boolean | null>(null);
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<{ ok: boolean; text: string } | null>(null);
  const [added, setAdded] = useState<PrinterRecord | null>(null);
  const [profile, setProfile] = useState<PrinterProfile | null>(null);
  const [help, setHelp] = useState(false);

  useEffect(() => {
    let gone = false;
    setState({ phase: "looking" });
    scan.then(
      (result) => !gone && setState({ phase: "done", result }),
      (e: unknown) => !gone && setState({ phase: "error", message: messageOf(e) }),
    );
    return () => {
      gone = true;
    };
  }, [scan]);

  useEffect(() => {
    if (!added) return;
    let gone = false;
    server.getPrinterProfile(added.printer_id).then(
      (p) => !gone && setProfile(p),
      () => {},
    );
    return () => {
      gone = true;
    };
  }, [server, added]);

  const pick = (f: FoundPrinter) => {
    setPicked(f);
    setName(foundLabel(f).slice(0, 64));
    setCode("");
    setResult(null);
  };

  const network = picked?.transport === "network";
  const nameOk = name.trim().length >= 1 && name.trim().length <= 64;
  const keyOk = !picked?.needs_key || code.length > 0;

  /** `Check`: the bridge identifies the printer at the typed address, read-only. */
  const check = async (e: FormEvent) => {
    e.preventDefault();
    const where = parseTyped(typed);
    setTypedError(null);
    if (!where) {
      setTypedError("Type the printer's address, like 192.168.1.50 or voron.local:7125.");
      return;
    }
    setBusy(true);
    try {
      const listed = state.phase === "done" ? state.result.found : [];
      const device = listed[0]?.device_id ?? (await server.listDevices()).find((d) => d.online)?.device_id;
      if (!device) {
        setTypedError("The bridge on this PC is not connected.");
        return;
      }
      const { found } = await server.probePrinter({ device_id: device, ...where });
      setChecked((c) => [...c.filter((x) => x.discovery_key !== found.discovery_key), found]);
    } catch (err) {
      setTypedError(messageOf(err));
    } finally {
      setBusy(false);
    }
  };

  const add = async (e: FormEvent) => {
    e.preventDefault();
    if (!picked || !nameOk) return;
    const accessCode = code;
    setCode("");
    setBusy(true);
    setResult(null);
    try {
      const request: AddPrinterRequest = {
        device_id: picked.device_id,
        name: name.trim(),
        driver: picked.driver!,
        connection: network ? networkConnection(picked.address!) : { kind: "usb", port: picked.address!, baud: USB_BAUD },
        discovery_key: picked.discovery_key,
      };
      // The key goes only through the window's own secret command.
      const answer =
        network && accessCode ? await addNetworkPrinter(tray, request, accessCode) : await server.addPrinter(request);
      setWithProfile(network ? false : null);
      setAdded(answer.printer);
    } catch (err) {
      setResult({ ok: false, text: messageOf(err) });
    } finally {
      setBusy(false);
    }
  };

  const matched = added ? matchCatalog(MACHINE_PROFILES, catalogHints(added.name, profile ?? undefined)) : undefined;
  const offered = matched ?? FALLBACK;
  const ticked = withProfile ?? matched !== undefined;

  /**
   * A save refused `409 version_conflict` (G-04): the profile changed since
   * (the printer reported, or the phone saved). Read it again and show the
   * values now; the next `Looks right` sends their version. `false` for any
   * other refusal.
   */
  const showValuesNow = async (err: unknown): Promise<boolean> => {
    if (!added || !isVersionConflict(err)) return false;
    try {
      setProfile(await server.getPrinterProfile(added.printer_id));
      setResult({ ok: false, text: PROFILE_CHANGED_WORDS });
    } catch (again) {
      setResult({ ok: false, text: messageOf(again) });
    }
    return true;
  };

  const confirm = async () => {
    if (!added) return;
    if (added.connection?.kind === "network") {
      // printers-api.md, "Confirming a network printer's profile": the
      // hottest nozzle and bed the printer reported become the person's,
      // still lowered by its report. Without both, the form asks for them.
      const set: Record<string, number> = {};
      let known = true;
      for (const key of ["max_nozzle_c", "max_bed_c"] as const) {
        const v = profile?.values[key];
        if (typeof v?.value !== "number") known = false;
        else if (v.source !== "person") set[`machine.${key}`] = v.value;
      }
      if (!known) {
        onDone(added.printer_id, true);
        return;
      }
      setBusy(true);
      setResult(null);
      try {
        // Against the version of the profile shown (G-04).
        if (Object.keys(set).length > 0) await server.changePrinterSettings(added.printer_id as never, { set, base_version: profile?.version ?? 0 });
        onDone(added.printer_id, false);
      } catch (err) {
        if (await showValuesNow(err)) return;
        setResult({ ok: false, text: `The limits were not saved: ${messageOf(err)}` });
      } finally {
        setBusy(false);
      }
      return;
    }
    if (!ticked || profile?.catalog_profile) {
      onDone(added.printer_id, false);
      return;
    }
    setBusy(true);
    setResult(null);
    try {
      await server.changePrinterSettings(added.printer_id as never, catalogChange(offered, MACHINE_PROFILES, profile ?? undefined, added.printer_id));
      onDone(added.printer_id, false);
    } catch (err) {
      if (await showValuesNow(err)) return;
      setResult({ ok: false, text: `The profile was not saved: ${messageOf(err)}` });
    } finally {
      setBusy(false);
    }
  };

  if (added) {
    const usb = added.connection?.kind !== "network";
    return (
      <Panel title="Is this right?" onClose={() => onDone(added.printer_id, false)}>
        <p>
          <strong>{added.name}</strong> is added. Every print on it asks you first.
        </p>
        {profile ? (
          <table className="table compact" aria-label="What Refab knows">
            <tbody>
              {profileLines(profile).map((l) => (
                <tr key={l.id}>
                  <th scope="row">{l.label}</th>
                  <td>{l.value}</td>
                  <td className="muted small">{l.source}</td>
                </tr>
              ))}
            </tbody>
          </table>
        ) : (
          <p className="muted">Reading the printer…</p>
        )}
        {usb && !profile?.catalog_profile && (
          <>
            <label className="tick">
              <input type="checkbox" checked={ticked} onChange={(e) => setWithProfile(e.target.checked)} />
              {offered.label}
            </label>
            <span className="muted small">
              {ticked
                ? catalogAbout(offered)
                : "Without a profile the temperature limits are unknown, so the printer will not heat or print until you set them."}
            </span>
          </>
        )}
        <Result result={result} />
        <div className="panel-actions">
          <button type="button" className="outlined" onClick={() => onDone(added.printer_id, true)}>
            Change something
          </button>
          <button type="button" className="primary" disabled={busy} onClick={onPress(() => void confirm())}>
            Looks right
          </button>
        </div>
      </Panel>
    );
  }

  const scanned = state.phase === "done" ? state.result.found : [];
  const found = [...scanned.filter((f) => !checked.some((c) => c.discovery_key === f.discovery_key)), ...checked];
  return (
    <Panel title={picked ? "Add printer" : "Find your printer"} onClose={onClose}>
      <p className="muted">Plug it in by USB, or connect it to this PC's network, and switch it on.</p>
      {state.phase === "looking" && <p role="status">Looking…</p>}
      {state.phase === "error" && <p className="error">{state.message}</p>}
      {state.phase === "done" && state.result.note && <p className="notice">{state.result.note}</p>}
      {state.phase === "done" && found.length === 0 && !state.result.note && (
        <p>No printers found. Check the cable and that the printer is on, then scan again.</p>
      )}
      {found.length > 0 && (
        <ul className="found" aria-label="Printers found">
          {found.map((f) => {
            const key = `${f.device_id}:${f.discovery_key}`;
            const can = addable(f);
            const chosen = picked && `${picked.device_id}:${picked.discovery_key}` === key;
            return (
              <li key={key}>
                <button type="button" className={`found-row${chosen ? " chosen" : ""}`} disabled={!can} onClick={() => pick(f)}>
                  <span>
                    <strong>{foundLabel(f)}</strong>
                    {(f.name ?? f.model) && <span className="muted small"> {whereOf(f)}</span>}
                  </span>
                  <span className="pill">{markOf(f)}</span>
                </button>
              </li>
            );
          })}
        </ul>
      )}
      {picked && (
        <form className="stack" onSubmit={onPress(add)}>
          <label htmlFor="new-printer-name">Name</label>
          <input id="new-printer-name" autoComplete="off" value={name} maxLength={64} onChange={(e) => setName(e.target.value)} />
          {network ? (
            <>
              <label htmlFor="new-printer-code">API key{picked.needs_key ? "" : " (if it has one)"}</label>
              <input
                id="new-printer-code"
                type="password"
                autoComplete="off"
                spellCheck={false}
                maxLength={256}
                value={code}
                onChange={(e) => setCode(e.target.value)}
              />
              <span className="muted small">From the printer's web page. It is checked with the printer, kept only on this PC and never shown again.</span>
            </>
          ) : null}
          <Result result={result} />
          <div className="panel-actions">
            <button type="submit" className="primary" disabled={busy || !nameOk || !keyOk}>
              {busy ? "Adding…" : "Add printer"}
            </button>
          </div>
        </form>
      )}
      <div className="panel-actions">
        <button type="button" className="link" onClick={() => setHelp((h) => !h)} aria-expanded={help}>
          Not listed?
        </button>
        <button type="button" className="outlined" onClick={onPress(onRescan)} disabled={state.phase === "looking"}>
          Scan again
        </button>
      </div>
      {help && (
        <>
          <p className="muted small">{NOT_LISTED_HELP}</p>
          <form className="stack" onSubmit={onPress(check)}>
            <label htmlFor="typed-address">{TYPED_HELP}</label>
            <input
              id="typed-address"
              value={typed}
              maxLength={260}
              autoComplete="off"
              spellCheck={false}
              onChange={(e) => setTyped(e.target.value)}
            />
            {typedError && <p className="error">{typedError}</p>}
            <div className="panel-actions">
              <button type="submit" className="outlined" disabled={busy || typed.trim() === ""}>
                Check
              </button>
            </div>
          </form>
        </>
      )}
    </Panel>
  );
}

/** The line beside `Looks right` (W-11, ADR-0060 item 7). */
export const LOOKS_RIGHT_LINE = "Check its hottest nozzle and bed, then confirm.";

/**
 * A printer whose temperature limits no person has confirmed yet: the caps
 * the policy enforces are unknown (a network printer always until its
 * `Looks right`, ADR-0033/0045), so it heats and prints nothing.
 */
export function needsLooksRight(profile: PrinterProfile | null): boolean {
  if (!profile) return false;
  return profile.temperature_caps.nozzle_c === null || profile.temperature_caps.bed_c === null;
}

/**
 * The catalog profile `Looks right` offers for a printer that reported no
 * maximums: the one its reported model (`machine_type`, Marlin's `M115`)
 * matches, with both limits in it. Only what the printer reported counts,
 * never the name a person gave it (desktop-app.md "Looks right").
 */
export function looksRightCatalog(profile: PrinterProfile): CatalogProfile | undefined {
  const model = profile.values.machine_type?.value;
  if (typeof model !== "string" || model.length === 0) return undefined;
  const entry = matchCatalog(MACHINE_PROFILES, [model]);
  return entry && typeof entry.values.max_nozzle_c === "number" && typeof entry.values.max_bed_c === "number" ? entry : undefined;
}

/** `Usual for a Creality Ender 3 V2: hottest nozzle 255°, bed 100°.` */
export function usualLimitsLine(entry: CatalogProfile): string {
  return `Usual for a ${entry.make} ${entry.model}: hottest nozzle ${entry.values.max_nozzle_c}°, bed ${entry.values.max_bed_c}°.`;
}

/**
 * `Looks right` (W-11, ADR-0060 item 7; desktop-app.md "Looks right"), on
 * the welcome screen's printers and on the printer cards: the same action
 * as `Add printer`'s step 2 for a network printer (printers-api.md,
 * "Confirming a network printer's profile"). The hottest nozzle and bed the
 * printer reported, shown here, become the person's (one settings change
 * against the version shown, its own press). Without them, the catalog
 * profile its reported model matches is offered and saved as Add printer's
 * step 2 saves it (`looksRightCatalog`); without a match it opens the
 * printer's page at `This printer`. It moves, heats and starts
 * nothing; a printer added by itself waits for this before it can heat.
 */
export function LooksRight({ printerId, onOpenPrinter }: { printerId: string; onOpenPrinter?: (printerId: string, edit?: boolean) => void }) {
  const server = useServer();
  const [profile, setProfile] = useState<PrinterProfile | null>(null);
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<{ ok: boolean; text: string } | null>(null);
  useEffect(() => {
    let live = true;
    server.getPrinterProfile(printerId as never).then(
      (p) => live && setProfile(p),
      () => {},
    );
    return () => {
      live = false;
    };
  }, [server, printerId]);
  if (!needsLooksRight(profile) || !profile) return null;
  const nozzle = profile.values.max_nozzle_c;
  const bed = profile.values.max_bed_c;
  const known = typeof nozzle.value === "number" && typeof bed.value === "number";
  // A Marlin printer reports its model but never its maximums: the catalog
  // profile its reported model matches (never the name a person gave it).
  const usual = known ? undefined : looksRightCatalog(profile);
  const confirm = async () => {
    if (!known && !usual) {
      onOpenPrinter?.(printerId, true);
      return;
    }
    setBusy(true);
    setResult(null);
    try {
      // Against the version of the profile shown (G-04).
      if (usual) {
        await server.changePrinterSettings(printerId as never, catalogChange(usual, MACHINE_PROFILES, profile, printerId));
      } else {
        const set: Record<string, number> = {};
        if (nozzle.source !== "person") set["machine.max_nozzle_c"] = nozzle.value as number;
        if (bed.source !== "person") set["machine.max_bed_c"] = bed.value as number;
        if (Object.keys(set).length > 0) await server.changePrinterSettings(printerId as never, { set, base_version: profile.version });
      }
      setProfile(await server.getPrinterProfile(printerId as never));
    } catch (err) {
      if (isVersionConflict(err)) {
        try {
          setProfile(await server.getPrinterProfile(printerId as never));
          setResult({ ok: false, text: PROFILE_CHANGED_WORDS });
        } catch (again) {
          setResult({ ok: false, text: messageOf(again) });
        }
      } else {
        setResult({ ok: false, text: `The limits were not saved: ${messageOf(err)}` });
      }
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className="looks-right stack" aria-label="Confirm the limits">
      <p className="muted small">
        {LOOKS_RIGHT_LINE}
        {known ? ` The printer reports a hottest nozzle of ${nozzle.value}° and bed of ${bed.value}°.` : ""}
        {usual ? ` ${usualLimitsLine(usual)}` : ""}
      </p>
      <div className="row">
        <button type="button" className="outlined" disabled={busy || (!known && !usual && !onOpenPrinter)} onClick={onPress(() => void confirm())}>
          Looks right
        </button>
      </div>
      <Result result={result} />
    </div>
  );
}
