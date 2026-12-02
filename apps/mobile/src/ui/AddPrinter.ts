// Add a USB printer from the phone (printers-api.md, "Finding printers",
// "Machine profiles"): scan the PC's bridges, pick a port, name it, choose
// a machine profile, add. This is the person's own screen, never placed by
// the Assistant and not an A2UI card: every tap goes straight to the PC's
// API with the phone's credential. Errors are shown as the server words
// them. When the printer is added, the existing safety-limits card shows
// the caps it got.

import { useState } from 'react';
import type { ReactNode } from 'react';
import { userActivationFromPress } from '#a2ui';
import type { RefabClient } from '../api/client.ts';
import type { FoundPrinter, PrinterRecord } from '../api/types.ts';
import { Button, colors, h, Notice, styles, usePlatform } from './kit.ts';
import type { PressEvent } from './kit.ts';

/** A USB printer's serial speed: Marlin on the Ender 3 talks at 115200 baud. */
export const USB_BAUD = 115200;

/** The name a new printer starts with; the person can change it. */
export const DEFAULT_PRINTER_NAME = 'Ender 3';

/**
 * Machine profiles: printer settings the app fills in right after adding,
 * as one ordinary settings change by the person, so the temperature caps
 * and the facts the policy checks are known. The server knows nothing of
 * profiles. One entry in v0.
 */
export const MACHINE_PROFILES = [
  {
    id: 'creality_ender3_stock',
    label: 'Creality Ender 3 (stock firmware)',
    settings: {
      'machine.build_volume_mm': { x: 220, y: 220, z: 250 },
      'machine.nozzle_diameter_mm': 0.4,
      'machine.max_nozzle_c': 260,
      'machine.max_bed_c': 110,
      'identity.make': 'Creality',
      'identity.model': 'Ender 3',
    },
  },
] as const satisfies readonly { id: string; label: string; settings: Record<string, unknown> }[];

export type MachineProfile = (typeof MACHINE_PROFILES)[number];

const FAILED = 'That did not go through. Try again.';

function messageOf(e: unknown): string {
  return e instanceof Error && e.message ? e.message : FAILED;
}

/** A found port the person can add: USB, with a port and a driver, not yet on this install. */
export function addable(f: FoundPrinter): boolean {
  return f.transport === 'usb' && !!f.address && !!f.driver && !f.added_printer_id;
}

function foundLabel(f: FoundPrinter): string {
  const where = f.address ?? f.discovery_key;
  const what = f.name ?? f.model;
  return what ? `${what} · ${where}` : where;
}

function foundDetail(f: FoundPrinter): string | undefined {
  if (f.added_printer_id) return 'Already added';
  if (f.transport !== 'usb' || !f.address || !f.driver) return 'Not supported yet';
  return undefined;
}

type Phase =
  | { kind: 'start' }
  | { kind: 'scanning' }
  | { kind: 'results'; found: FoundPrinter[]; note?: string }
  | { kind: 'adding'; found: FoundPrinter[]; note?: string }
  | { kind: 'done'; printer: PrinterRecord; profileError?: string };

function Toggle({ testID, label, on, onChange }: { testID: string; label: string; on: boolean; onChange: (on: boolean) => void }): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  return h(
    P.Pressable as never,
    { testID, role: 'switch', accessibilityLabel: label, accessibilityState: { checked: on }, style: styles.row, onPress: () => onChange(!on) },
    h(P.Text as never, { accessible: false, style: { ...styles.body, fontWeight: '700', color: on ? colors.primary : colors.muted } }, on ? 'On' : 'Off'),
    h(P.Text as never, { accessible: false, style: styles.body }, label),
  );
}

export function AddPrinterScreen({
  client,
  onClose,
  limitsCard,
}: {
  client: RefabClient;
  /** Back to the settings. */
  onClose: () => void;
  /** The safety-limits card for a printer (the Settings screen's own). */
  limitsCard: (printerId: string) => ReactNode;
}): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const [phase, setPhase] = useState<Phase>({ kind: 'start' });
  const [picked, setPicked] = useState<FoundPrinter | undefined>(undefined);
  const [name, setName] = useState(DEFAULT_PRINTER_NAME);
  const [profileOn, setProfileOn] = useState(true);
  const [error, setError] = useState<string | undefined>(undefined);
  const profile: MachineProfile = MACHINE_PROFILES[0];

  const scan = (): void => {
    setError(undefined);
    setPicked(undefined);
    setPhase({ kind: 'scanning' });
    client.scanPrinters().then(
      res => setPhase({ kind: 'results', found: res.found, note: res.note }),
      (e: unknown) => {
        setError(messageOf(e));
        setPhase({ kind: 'start' });
      },
    );
  };

  const add = (event: PressEvent): void => {
    try {
      userActivationFromPress(event);
    } catch {
      return;
    }
    if (!picked || phase.kind !== 'results') return;
    const chosen = picked;
    const listed = phase;
    setError(undefined);
    setPhase({ kind: 'adding', found: listed.found, note: listed.note });
    void (async () => {
      let printer: PrinterRecord;
      try {
        printer = (
          await client.addPrinter({
            device_id: chosen.device_id,
            name: name.trim(),
            driver: chosen.driver as string,
            connection: { kind: 'usb', port: chosen.address as string, baud: USB_BAUD },
            discovery_key: chosen.discovery_key,
          })
        ).printer;
      } catch (e) {
        setError(messageOf(e));
        setPhase({ kind: 'results', found: listed.found, note: listed.note });
        return;
      }
      let profileError: string | undefined;
      if (profileOn) {
        try {
          await client.changePrinterSettings(printer.printer_id, { set: { ...profile.settings } });
        } catch (e) {
          profileError = `${printer.name} was added, but the ${profile.label} profile was not saved: ${messageOf(e)}`;
        }
      }
      setPhase({ kind: 'done', printer, profileError });
    })();
  };

  const back = h(Button, { testID: 'add-printer:back', label: phase.kind === 'done' ? 'Done' : 'Back', tone: 'secondary', onPress: onClose });
  const errorLine = error ? h(P.Text as never, { testID: 'add-printer:error', style: styles.error, accessibilityLiveRegion: 'polite' }, error) : null;

  if (phase.kind === 'done') {
    return h(
      P.ScrollView as never,
      { testID: 'add-printer', contentContainerStyle: { gap: 12 } },
      h(P.Text as never, { style: styles.title, role: 'header' }, 'Printer added'),
      h(
        P.Text as never,
        { testID: 'add-printer:done', style: styles.body },
        `${phase.printer.name} is added. Every print on it asks you first. Check its safety limits:`,
      ),
      phase.profileError ? h(Notice, { testID: 'add-printer:profile-error', text: phase.profileError, tone: 'error' }) : null,
      limitsCard(phase.printer.printer_id),
      back,
    );
  }

  const results = phase.kind === 'results' || phase.kind === 'adding' ? phase : undefined;
  const busy = phase.kind === 'scanning' || phase.kind === 'adding';
  const nameOk = name.trim().length >= 1 && name.trim().length <= 64;

  return h(
    P.ScrollView as never,
    { testID: 'add-printer', contentContainerStyle: { gap: 12 } },
    h(P.Text as never, { style: styles.title, role: 'header' }, 'Add a printer'),
    h(
      P.Text as never,
      { style: styles.detail },
      "Plug the printer into the PC's USB port and turn it on. Scanning lists the PC's USB ports; it does not move or heat anything.",
    ),
    h(Button, {
      testID: 'add-printer:scan',
      label: phase.kind === 'scanning' ? 'Scanning…' : results ? 'Scan again' : 'Scan for printers',
      tone: results ? 'secondary' : 'primary',
      disabled: busy,
      onPress: scan,
    }),
    results?.note ? h(Notice, { testID: 'add-printer:note', text: results.note }) : null,
    results && results.found.length === 0 && !results.note
      ? h(
          P.Text as never,
          { testID: 'add-printer:none', style: styles.body },
          'No USB printers found. Check the cable and that the printer is on, then scan again.',
        )
      : null,
    results
      ? h(
          P.View as never,
          { testID: 'add-printer:found', style: { gap: 8 }, accessibilityLabel: 'Printers found' },
          results.found.map(f => {
            const id = `${f.device_id}:${f.discovery_key}`;
            const ok = addable(f);
            const chosen = picked !== undefined && `${picked.device_id}:${picked.discovery_key}` === id;
            const detail = foundDetail(f);
            return h(
              P.Pressable as never,
              {
                key: id,
                testID: `add-printer:port:${f.discovery_key}`,
                role: 'radio',
                accessibilityLabel: detail ? `${foundLabel(f)}, ${detail}` : foundLabel(f),
                accessibilityState: { disabled: !ok, selected: chosen },
                disabled: !ok || busy,
                style: { ...styles.card, opacity: ok ? 1 : 0.5, borderColor: chosen ? colors.primary : colors.border },
                onPress: () => setPicked(f),
              },
              h(P.Text as never, { style: styles.heading }, foundLabel(f)),
              detail ? h(P.Text as never, { style: styles.detail }, detail) : null,
            );
          }),
        )
      : null,
    results && picked
      ? h(
          P.View as never,
          { testID: 'add-printer:form', style: { ...styles.card } },
          h(P.Text as never, { style: styles.heading }, 'Name'),
          h(P.TextInput as never, {
            testID: 'add-printer:name',
            accessibilityLabel: 'Printer name',
            value: name,
            onChangeText: setName,
            maxLength: 64,
            style: styles.input,
          }),
          h(Toggle, { testID: 'add-printer:profile', label: profile.label, on: profileOn, onChange: setProfileOn }),
          h(
            P.Text as never,
            { style: styles.detail },
            profileOn
              ? 'Sets the build volume (220 × 220 × 250 mm), the 0.4 mm nozzle and the printer\'s limits: nozzle 260 °C, bed 110 °C. You can lower them after.'
              : 'Without a profile the temperature limits are unknown, so the printer will not heat or print until you set them.',
          ),
          h(Button, {
            testID: 'add-printer:add',
            label: phase.kind === 'adding' ? 'Adding…' : 'Add printer',
            tone: 'primary',
            disabled: busy || !nameOk,
            onPress: add,
          }),
        )
      : null,
    errorLine,
    back,
  );
}
