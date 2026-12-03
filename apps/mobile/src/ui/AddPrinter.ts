// Add a USB printer from the phone (app-ui.md, "Add printer"; printers-api.md,
// "Finding printers", "Machine profiles"). Step 1, `Find your printer`: the
// scan of the PC's bridges starts when the screen opens; each found printer
// is a row (`USB · COM3`) marked `New` or `Added`, and `Not listed?` opens
// short help. A tap on a new one opens step 2: its name and machine profile,
// then `Add printer`. This is the person's own screen, never placed by the
// Assistant and not an A2UI card: every tap goes straight to the PC's API
// with the phone's credential. Errors are shown as the server words them.
// When the printer is added, the existing safety-limits card shows the caps
// it got.

import { useEffect, useRef, useState } from 'react';
import type { ReactNode } from 'react';
import { MACHINE_PROFILES, userActivationFromPress } from '#a2ui';
import type { RefabClient } from '../api/client.ts';
import type { FoundPrinter, PrinterRecord } from '../api/types.ts';
import { pressable, SPACE, useTheme } from '../theme/index.ts';
import { Button, GroupLabel, h, Notice, Screen, usePlatform } from './kit.ts';
import type { PressEvent } from './kit.ts';

/** A USB printer's serial speed: Marlin on the Ender 3 talks at 115200 baud. */
export const USB_BAUD = 115200;

/** The name a new printer starts with; the person can change it. */
export const DEFAULT_PRINTER_NAME = 'Ender 3';

/** The machine profiles: one table, shared with the SettingsCard (refab-catalog.ts). */
export { MACHINE_PROFILES };

export type MachineProfile = (typeof MACHINE_PROFILES)[number];

const FAILED = 'That did not go through. Try again.';

/** `Not listed?`: what to check. */
export const NOT_LISTED_HELP =
  'Use a USB data cable (some cables only charge) straight into the PC, and switch the printer on. If Windows does not see it, install the driver for its USB chip (often CH340), then scan again.';

function messageOf(e: unknown): string {
  return e instanceof Error && e.message ? e.message : FAILED;
}

/** A found port the person can add: USB, with a port and a driver, not yet on this install. */
export function addable(f: FoundPrinter): boolean {
  return f.transport === 'usb' && !!f.address && !!f.driver && !f.added_printer_id;
}

/** Its connection: `USB · COM3`. */
function whereOf(f: FoundPrinter): string {
  return f.transport === 'usb' && f.address ? `USB · ${f.address}` : (f.address ?? f.discovery_key);
}

/** The row's words: its name where known, else its connection. */
function foundLabel(f: FoundPrinter): string {
  return f.name ?? f.model ?? whereOf(f);
}

function foundMark(f: FoundPrinter): string {
  if (f.added_printer_id) return 'Added';
  if (!addable(f)) return 'Not supported yet';
  return 'New';
}

type Phase =
  | { kind: 'scanning' }
  | { kind: 'failed' }
  | { kind: 'results'; found: FoundPrinter[]; note?: string }
  | { kind: 'adding'; found: FoundPrinter[]; note?: string }
  | { kind: 'done'; printer: PrinterRecord; profileError?: string };

function Toggle({ testID, label, on, onChange }: { testID: string; label: string; on: boolean; onChange: (on: boolean) => void }): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const { styles: s, color } = useTheme();
  return h(
    P.Pressable as never,
    { testID, role: 'switch', accessibilityLabel: label, accessibilityState: { checked: on }, style: pressable({ ...s.inline, minHeight: 44, gap: SPACE.m }), onPress: () => onChange(!on) },
    h(
      P.View as never,
      { accessible: false, style: { width: 44, height: 26, borderRadius: 13, padding: 3, backgroundColor: on ? color.accent : color.outline, alignItems: on ? 'flex-end' : 'flex-start' } },
      h(P.View as never, { style: { width: 20, height: 20, borderRadius: 10, backgroundColor: color.surface } }),
    ),
    h(P.Text as never, { accessible: false, style: { ...s.body, flex: 1 } }, label),
  );
}

export function AddPrinterScreen({
  client,
  onClose,
  limitsCard,
}: {
  client: RefabClient;
  /** Back to where it was opened from. */
  onClose: () => void;
  /** The safety-limits card for a printer (the Settings screen's own). */
  limitsCard: (printerId: string) => ReactNode;
}): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const { styles: s, color } = useTheme();
  const [phase, setPhase] = useState<Phase>({ kind: 'scanning' });
  const [picked, setPicked] = useState<FoundPrinter | undefined>(undefined);
  const [name, setName] = useState(DEFAULT_PRINTER_NAME);
  const [profileOn, setProfileOn] = useState(true);
  const [help, setHelp] = useState(false);
  const [error, setError] = useState<string | undefined>(undefined);
  const profile: MachineProfile = MACHINE_PROFILES[0];
  const live = useRef(true);

  const scan = (): void => {
    setError(undefined);
    setPicked(undefined);
    setPhase({ kind: 'scanning' });
    client.scanPrinters().then(
      res => live.current && setPhase({ kind: 'results', found: res.found, note: res.note }),
      (e: unknown) => {
        if (!live.current) return;
        setError(messageOf(e));
        setPhase({ kind: 'failed' });
      },
    );
  };

  // The scan starts when the screen opens: it lists ports, it moves and heats nothing.
  useEffect(() => {
    live.current = true;
    scan();
    return () => {
      live.current = false;
    };
  }, []);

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

  const errorLine = error ? h(P.Text as never, { testID: 'add-printer:error', style: s.error, accessibilityLiveRegion: 'polite' }, error) : null;

  if (phase.kind === 'done') {
    return h(
      Screen,
      { testID: 'add-printer', title: 'Printer added', onBack: onClose, footer: h(Button, { testID: 'add-printer:back', label: 'Done', tone: 'primary', onPress: onClose }) },
      h(P.Text as never, { testID: 'add-printer:done', style: s.body }, `${phase.printer.name} is added. Every print on it asks you first. Check its safety limits:`),
      phase.profileError ? h(Notice, { testID: 'add-printer:profile-error', text: phase.profileError, tone: 'error' }) : null,
      limitsCard(phase.printer.printer_id),
    );
  }

  const results = phase.kind === 'results' || phase.kind === 'adding' ? phase : undefined;
  const busy = phase.kind === 'scanning' || phase.kind === 'adding';
  const nameOk = name.trim().length >= 1 && name.trim().length <= 64;
  const pickedKey = picked ? `${picked.device_id}:${picked.discovery_key}` : undefined;

  // Step 2: the picked printer's name and profile.
  const form =
    results && picked
      ? h(
          P.View as never,
          { testID: 'add-printer:form', style: { gap: SPACE.m } },
          h(GroupLabel, { text: 'Name' }),
          h(P.TextInput as never, {
            testID: 'add-printer:name',
            accessibilityLabel: 'Printer name',
            value: name,
            onChangeText: setName,
            maxLength: 64,
            style: s.input,
          }),
          h(Toggle, { testID: 'add-printer:profile', label: profile.label, on: profileOn, onChange: setProfileOn }),
          h(
            P.Text as never,
            { style: s.secondary },
            profileOn
              ? "Sets the build volume (220 × 220 × 250 mm), the 0.4 mm nozzle and the printer's limits: nozzle 260 °C, bed 110 °C. You can lower them after."
              : 'Without a profile the temperature limits are unknown, so the printer will not heat or print until you set them.',
          ),
        )
      : null;

  return h(
    Screen,
    {
      testID: 'add-printer',
      title: picked ? 'Add printer' : 'Find your printer',
      onBack: onClose,
      footer: form
        ? h(Button, { testID: 'add-printer:add', label: phase.kind === 'adding' ? 'Adding…' : 'Add printer', tone: 'primary', disabled: busy || !nameOk, onPress: add })
        : null,
    },
    h(P.Text as never, { style: s.secondary }, 'Plug it in by USB and switch it on.'),
    phase.kind === 'scanning' ? h(P.Text as never, { testID: 'add-printer:looking', style: s.body, accessibilityLiveRegion: 'polite' }, 'Looking…') : null,
    results?.note ? h(Notice, { testID: 'add-printer:note', text: results.note }) : null,
    results && results.found.length === 0 && !results.note
      ? h(P.Text as never, { testID: 'add-printer:none', style: s.body }, 'No USB printers found. Check the cable and that the printer is on, then scan again.')
      : null,
    results && results.found.length > 0
      ? h(
          P.View as never,
          { testID: 'add-printer:found', accessibilityLabel: 'Printers found' },
          results.found.map((f, i) => {
            const id = `${f.device_id}:${f.discovery_key}`;
            const ok = addable(f);
            const chosen = pickedKey === id;
            const mark = foundMark(f);
            return h(
              P.Pressable as never,
              {
                key: id,
                testID: `add-printer:port:${f.discovery_key}`,
                role: 'radio',
                accessibilityLabel: [foundLabel(f), f.name ?? f.model ? whereOf(f) : undefined, chosen ? 'chosen' : mark].filter(Boolean).join(', '),
                accessibilityState: { disabled: !ok, selected: chosen },
                disabled: !ok || busy,
                style: pressable({
                  ...s.row,
                  ...(i === results.found.length - 1 ? { borderBottomWidth: 0 } : {}),
                  ...(chosen ? { backgroundColor: color.tile, borderRadius: 12, paddingHorizontal: SPACE.m } : {}),
                  opacity: ok ? 1 : 0.55,
                }),
                onPress: () => setPicked(f),
              },
              h(
                P.View as never,
                { style: { flex: 1, gap: 2 } },
                h(P.Text as never, { style: s.strong }, foundLabel(f)),
                f.name ?? f.model ? h(P.Text as never, { style: s.meta }, whereOf(f)) : null,
              ),
              h(P.Text as never, { style: ok ? { ...s.secondaryStrong, color: color.accent } : s.secondary }, chosen ? 'Chosen' : mark),
            );
          }),
        )
      : null,
    form,
    errorLine,
    h(
      P.View as never,
      { style: { ...s.inline, flexWrap: 'wrap', gap: SPACE.s } },
      h(Button, { testID: 'add-printer:scan', label: phase.kind === 'scanning' ? 'Looking…' : 'Scan again', tone: 'secondary', compact: true, disabled: busy, onPress: scan }),
      h(Button, { testID: 'add-printer:help', label: 'Not listed?', tone: 'secondary', compact: true, onPress: () => setHelp(v => !v) }),
    ),
    help ? h(P.Text as never, { testID: 'add-printer:help-text', style: s.secondary }, NOT_LISTED_HELP) : null,
  );
}
