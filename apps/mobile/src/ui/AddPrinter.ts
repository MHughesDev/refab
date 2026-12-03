// Add a printer from the phone (app-ui.md, "Add printer"; printers-api.md,
// "Finding printers", "Network printers (M2)", "Printer profile"). Two steps.
//
// 1. `Find your printer`: the scan of the PC's bridges starts when the screen
//    opens; each found printer is a row (`USB · COM3`, `Network ·
//    192.168.1.50:7125`) marked `New` or `Added`, and `Not listed?` opens
//    short help and `Type its address` (the PC checks the address it is
//    given, read-only, before it can be added). A tap on a new one adds it
//    with a default name; a network printer that needs its API key first
//    asks for it in a secure field. The key goes once to the PC, inside the
//    add, and the app keeps no copy.
// 2. `Is this right?`: the new printer's profile as the printer reported it
//    (read again until it has), prefilled from the matching catalog profile,
//    each value with its source, and its name, editable. `Looks right` saves
//    them as one settings change by the person, against the profile's
//    version (a version conflict shows the values now, G-04); `Change
//    something` opens the profile form (the SettingsCard `machine_profile`
//    section) in place.
//    Either way the printer page opens next.
//
// This is the person's own screen, never placed by the Assistant and not an
// A2UI card: every tap goes straight to the PC's API with the phone's
// credential. Errors are shown as the server words them.

import { useEffect, useRef, useState } from 'react';
import type { ReactNode } from 'react';
import { MACHINE_PROFILES, userActivationFromPress } from '#a2ui';
import type { RefabClient } from '../api/client.ts';
import { networkConnection, parseTyped } from '@refab/client/api/address';
import type { ChangeRequest, FoundPrinter, PrinterProfile, PrinterRecord } from '../api/types.ts';
import {
  catalogHints,
  hasDetected,
  isEmptyChange,
  isVersionConflict,
  matchCatalog,
  prefillProfileForm,
  PROFILE_CHANGED_WORDS,
  profileChange,
  readProfileForm,
} from '../status/profile.ts';
import { pressable, SPACE, useTheme } from '../theme/index.ts';
import { Button, GroupLabel, h, Notice, Screen, usePlatform } from './kit.ts';
import type { PressEvent } from './kit.ts';
import { ProfileRows } from './Profile.ts';

/** A USB printer's serial speed: Marlin on the Ender 3 talks at 115200 baud. */
export const USB_BAUD = 115200;

/** The name a new printer starts with when its scan entry names no model; the person can change it. */
export const DEFAULT_PRINTER_NAME = '3D printer';

/** The catalog: one table, shared with the SettingsCard's profile form (refab-catalog.ts). */
export { MACHINE_PROFILES };

/** How often step 2 reads the profile again while the printer has not reported, and how many times. */
export const READ_EVERY_MS = 2000;
export const READ_TRIES = 8;

const FAILED = 'That did not go through. Try again.';

/** `Not listed?`: what to check. */
export const NOT_LISTED_HELP =
  'Use a USB data cable (some cables only charge) straight into the PC, and switch the printer on. If Windows does not see it, install the driver for its USB chip (often CH340), then scan again. A network printer must be on the same home network as the PC.';

function messageOf(e: unknown): string {
  return e instanceof Error && e.message ? e.message : FAILED;
}

/** A found printer the person can add: with an address and a driver, not yet on this install, and for a network printer checked by the PC. */
export function addable(f: FoundPrinter): boolean {
  if (!f.address || !f.driver || f.added_printer_id) return false;
  if (f.transport === 'usb') return true;
  return f.transport === 'network' && f.checked === true;
}

// A typed address's shape, shared with the Windows window.
export { networkConnection, parseTyped } from '@refab/client/api/address';

/** The name a found printer is added with: the model of the catalog profile it matches, else the model it reports, else `3D printer` (never a model's name, so no catalog profile is suggested from a guess). */
export function defaultName(f: FoundPrinter): string {
  return matchCatalog(MACHINE_PROFILES, [f.model, f.name])?.model ?? f.model ?? DEFAULT_PRINTER_NAME;
}

/** Its connection: `USB · COM3`, `Network · 192.168.1.50:7125`. */
function whereOf(f: FoundPrinter): string {
  if (f.transport === 'usb' && f.address) return `USB · ${f.address}`;
  if (f.transport === 'network' && f.address) return `Network · ${f.address}`;
  return f.address ?? f.discovery_key;
}

/** The row's words: its name where known, else its connection. */
function foundLabel(f: FoundPrinter): string {
  return f.name ?? f.model ?? whereOf(f);
}

function foundMark(f: FoundPrinter): string {
  if (f.added_printer_id) return 'Added';
  if (f.transport === 'network' && f.checked !== true) return 'Did not answer: type its address';
  if (!addable(f)) return 'Not supported yet';
  return f.needs_key ? 'New · needs its API key' : 'New';
}

type Phase =
  | { kind: 'scanning' }
  | { kind: 'failed' }
  | { kind: 'results'; found: FoundPrinter[]; note?: string; adding?: string; key?: FoundPrinter }
  | { kind: 'confirm'; printer: PrinterRecord };

/**
 * The change `Looks right` saves: the form as prefilled (app-ui.md, "The
 * profile form"), and the name as `identity.name` when the person changed it.
 */
export function confirmChange(profile: PrinterProfile, printer: PrinterRecord, name: string): ChangeRequest {
  const form = prefillProfileForm(profile, MACHINE_PROFILES, catalogHints(printer.name, profile));
  const change = profileChange(form, profile, MACHINE_PROFILES);
  const trimmed = name.trim();
  if (trimmed !== printer.name) change.set = { ...(change.set ?? {}), 'identity.name': trimmed };
  // Against the version shown (G-04), the name too when it is all that changed.
  if (!isEmptyChange(change)) change.base_version = profile.version;
  return change;
}

/**
 * Reads the new printer's profile until a value comes from the printer, at
 * most READ_TRIES times, `every` ms apart (0: once). Each profile read goes
 * to `onProfile`; the answer is the last read's error when no read
 * succeeded, else `undefined`. Reads and moves nothing on the printer.
 */
export async function readUntilReported(o: {
  read: () => Promise<PrinterProfile>;
  every: number;
  wait: (ms: number) => Promise<unknown>;
  live: () => boolean;
  onProfile: (p: PrinterProfile) => void;
  tries?: number;
}): Promise<unknown> {
  const tries = o.every === 0 ? 1 : (o.tries ?? READ_TRIES);
  let got = false;
  let failed: unknown;
  for (let i = 0; i < tries && o.live(); i++) {
    if (i > 0) await o.wait(o.every);
    if (!o.live()) break;
    try {
      const p = await o.read();
      if (!o.live()) break;
      got = true;
      o.onProfile(p);
      if (hasDetected(p)) break;
    } catch (e) {
      failed = e;
    }
  }
  return got ? undefined : (failed ?? new Error(FAILED));
}

/** Step 2, `Is this right?`, for the printer just added. */
function Confirm({
  client,
  printer,
  onClose,
  onDone,
  profileForm,
}: {
  client: RefabClient;
  printer: PrinterRecord;
  onClose: () => void;
  onDone: (printerId: string) => void;
  profileForm: (printerId: string) => ReactNode;
}): ReturnType<typeof h> {
  const platform = usePlatform();
  const P = platform.primitives;
  const { styles: s } = useTheme();
  const [profile, setProfile] = useState<PrinterProfile | undefined>(undefined);
  const [reading, setReading] = useState(true);
  const [name, setName] = useState(printer.name);
  const [changing, setChanging] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | undefined>(undefined);

  // Read the profile until the printer has reported (it connects after the add).
  useEffect(() => {
    const live = { current: true };
    let timer: ReturnType<typeof setTimeout> | undefined;
    readUntilReported({
      read: () => client.getPrinterProfile(printer.printer_id),
      every: platform.refreshMs === 0 ? 0 : READ_EVERY_MS,
      wait: ms =>
        new Promise<void>(resolve => {
          timer = setTimeout(() => resolve(), ms);
        }),
      live: () => live.current,
      onProfile: p => {
        setProfile(p);
        setError(undefined);
      },
    }).then(
      failed => {
        if (!live.current) return;
        if (failed) setError(messageOf(failed));
        setReading(false);
      },
      () => undefined,
    );
    return () => {
      live.current = false;
      if (timer !== undefined) clearTimeout(timer);
    };
  }, [client, printer.printer_id, platform.refreshMs]);

  const nameOk = name.trim().length >= 1 && name.trim().length <= 64;
  const save = (event: PressEvent, change: ChangeRequest): void => {
    try {
      userActivationFromPress(event);
    } catch {
      return;
    }
    if (isEmptyChange(change)) {
      onDone(printer.printer_id);
      return;
    }
    setError(undefined);
    setSaving(true);
    client.changePrinterSettings(printer.printer_id, change).then(
      () => onDone(printer.printer_id),
      (e: unknown) => {
        if (isVersionConflict(e)) {
          // The profile moved on since (the printer reported, or the other
          // app saved): show the values now; the next press sends their version.
          client.getPrinterProfile(printer.printer_id).then(
            p => {
              setProfile(p);
              setSaving(false);
              setError(PROFILE_CHANGED_WORDS);
            },
            (again: unknown) => {
              setSaving(false);
              setError(messageOf(again));
            },
          );
          return;
        }
        setSaving(false);
        setError(messageOf(e));
      },
    );
  };

  const form = profile ? prefillProfileForm(profile, MACHINE_PROFILES, catalogHints(printer.name, profile)) : undefined;
  const model = form?.catalogId ? MACHINE_PROFILES.find(c => c.id === form.catalogId) : undefined;
  const conn = printer.connection.kind === 'usb' ? 'USB' : 'the network';
  const footer = changing
    ? h(Button, {
        testID: 'add-printer:done',
        label: saving ? 'Saving…' : 'Done',
        tone: 'primary',
        disabled: saving || !nameOk,
        onPress: (event: PressEvent) => save(event, name.trim() !== printer.name ? { set: { 'identity.name': name.trim() } } : {}),
      })
    : h(
        P.View as never,
        { style: { gap: SPACE.s } },
        h(Button, {
          testID: 'add-printer:looks-right',
          label: saving ? 'Saving…' : 'Looks right',
          tone: 'primary',
          disabled: saving || reading || !profile || !nameOk,
          onPress: (event: PressEvent) => profile && save(event, confirmChange(profile, printer, name)),
        }),
        h(Button, { testID: 'add-printer:change', label: 'Change something', tone: 'secondary', disabled: saving, onPress: () => setChanging(true) }),
      );

  return h(
    Screen,
    { testID: 'add-printer', title: 'Is this right?', onBack: onClose, footer },
    h(
      P.Text as never,
      { testID: 'add-printer:confirm', style: s.secondary, accessibilityLiveRegion: 'polite' },
      reading ? 'Reading the printer…' : `${model?.label ?? printer.name} on ${conn}. We read this from the printer.`,
    ),
    h(GroupLabel, { text: 'Name' }),
    h(P.TextInput as never, {
      testID: 'add-printer:name',
      accessibilityLabel: 'Printer name',
      value: name,
      onChangeText: setName,
      maxLength: 64,
      style: s.input,
    }),
    changing
      ? profileForm(printer.printer_id)
      : form
        ? h(P.View as never, { testID: 'add-printer:profile' }, h(ProfileRows, { base: 'add-printer:profile', facts: readProfileForm(form) }))
        : null,
    error ? h(P.Text as never, { testID: 'add-printer:error', style: s.error, accessibilityLiveRegion: 'polite' }, error) : null,
  );
}

export function AddPrinterScreen({
  client,
  onClose,
  onDone,
  profileForm,
}: {
  client: RefabClient;
  /** Back to where it was opened from. */
  onClose: () => void;
  /** Step 2 is done: the printer page opens next. */
  onDone: (printerId: string) => void;
  /** The profile form for a printer (the SettingsCard `machine_profile` section). */
  profileForm: (printerId: string) => ReactNode;
}): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const { styles: s, color } = useTheme();
  const [phase, setPhase] = useState<Phase>({ kind: 'scanning' });
  const [help, setHelp] = useState(false);
  const [error, setError] = useState<string | undefined>(undefined);
  // The API key, typed only here, in a secure field; cleared once sent.
  const [apiKey, setApiKey] = useState('');
  const [typed, setTyped] = useState('');
  const [probing, setProbing] = useState(false);
  const live = useRef(true);

  const scan = (): void => {
    setError(undefined);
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

  // A tap on a new printer adds it with a default name (the person's action);
  // a network printer that needs its key asks for it first.
  const add = (event: PressEvent, chosen: FoundPrinter, key?: string): void => {
    try {
      userActivationFromPress(event);
    } catch {
      return;
    }
    if (phase.kind !== 'results' || phase.adding || !addable(chosen)) return;
    const listed = { kind: 'results' as const, found: phase.found, note: phase.note };
    setError(undefined);
    if (chosen.transport === 'network' && chosen.needs_key && !key) {
      setApiKey('');
      setPhase({ ...listed, key: chosen });
      return;
    }
    setPhase({ ...listed, adding: chosen.discovery_key });
    const connection =
      chosen.transport === 'network'
        ? networkConnection(chosen.address as string)
        : { kind: 'usb' as const, port: chosen.address as string, baud: USB_BAUD };
    client
      .addPrinter({
        device_id: chosen.device_id,
        name: defaultName(chosen),
        driver: chosen.driver as string,
        connection,
        discovery_key: chosen.discovery_key,
        ...(key ? { access_code: key } : {}),
      })
      .then(
        res => {
          setApiKey('');
          if (live.current) setPhase({ kind: 'confirm', printer: res.printer });
        },
        (e: unknown) => {
          setApiKey('');
          if (!live.current) return;
          setError(messageOf(e));
          setPhase(chosen.transport === 'network' && chosen.needs_key ? { ...listed, key: chosen } : listed);
        },
      );
  };

  // `Check address`: the PC identifies what answers there, read-only, then it is a row like any other.
  const probe = (): void => {
    const where = parseTyped(typed);
    if (!where) {
      setError('Type the printer\'s address, like 192.168.1.50 or voron.local, with :port if it is not the usual one.');
      return;
    }
    const listed = phase.kind === 'results' ? phase : { kind: 'results' as const, found: [] as FoundPrinter[] };
    setError(undefined);
    setProbing(true);
    const device = listed.found[0]?.device_id;
    (device ? Promise.resolve(device) : client.listDevices().then(d => d.find(x => x.online)?.device_id))
      .then(deviceId => {
        if (!deviceId) throw new Error('The Refab tray on your PC is not connected. Make sure it is running, then try again.');
        return client.probePrinter({ device_id: deviceId, ...where });
      })
      .then(
        res => {
          if (!live.current) return;
          setProbing(false);
          setTyped('');
          const found = [...listed.found.filter(f => f.discovery_key !== res.found.discovery_key), res.found];
          setPhase({ kind: 'results', found, note: listed.note });
        },
        (e: unknown) => {
          if (!live.current) return;
          setProbing(false);
          setError(messageOf(e));
        },
      );
  };

  const keyFor = phase.kind === 'results' ? phase.key : undefined;
  if (keyFor) {
    const listed = phase as Extract<Phase, { kind: 'results' }>;
    return h(
      Screen,
      { testID: 'add-printer', title: 'Its API key', onBack: () => { setApiKey(''); setPhase({ kind: 'results', found: listed.found, note: listed.note }); } },
      h(P.Text as never, { testID: 'add-printer:key-for', style: s.secondary }, `${foundLabel(keyFor)} (${whereOf(keyFor)}) needs its API key. Find it in the printer's own web page (${keyFor.driver === 'octoprint' ? 'OctoPrint: Settings › API' : 'Moonraker: its API key'}). It goes once to your PC, which keeps it encrypted.`),
      h(GroupLabel, { text: 'API key' }),
      h(P.TextInput as never, {
        testID: 'add-printer:key',
        accessibilityLabel: 'Printer API key',
        value: apiKey,
        onChangeText: setApiKey,
        secureTextEntry: true,
        autoCorrect: false,
        autoCapitalize: 'none',
        autoComplete: 'off',
        importantForAutofill: 'no',
        spellCheck: false,
        textContentType: 'password',
        style: s.input,
      }),
      error ? h(P.Text as never, { testID: 'add-printer:error', style: s.error, accessibilityLiveRegion: 'polite' }, error) : null,
      h(Button, {
        testID: 'add-printer:key-add',
        label: listed.adding ? 'Checking…' : 'Add printer',
        tone: 'primary',
        disabled: !!listed.adding || apiKey.trim().length === 0,
        onPress: (event: PressEvent) => add(event, keyFor, apiKey.trim()),
      }),
    );
  }

  if (phase.kind === 'confirm') {
    return h(Confirm, { client, printer: phase.printer, onClose, onDone, profileForm });
  }

  const results = phase.kind === 'results' ? phase : undefined;
  const busy = phase.kind === 'scanning' || !!results?.adding;

  return h(
    Screen,
    { testID: 'add-printer', title: 'Find your printer', onBack: onClose },
    h(P.Text as never, { style: s.secondary }, 'Plug it in by USB, or have it on your home network, and switch it on.'),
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
            const ok = addable(f);
            const adding = results.adding === f.discovery_key;
            const mark = adding ? 'Adding…' : foundMark(f);
            return h(
              P.Pressable as never,
              {
                key: `${f.device_id}:${f.discovery_key}`,
                testID: `add-printer:port:${f.discovery_key}`,
                role: 'button',
                accessibilityLabel: [foundLabel(f), f.name ?? f.model ? whereOf(f) : undefined, mark].filter(Boolean).join(', '),
                accessibilityState: { disabled: !ok || busy, busy: adding },
                disabled: !ok || busy,
                style: pressable({
                  ...s.row,
                  ...(i === results.found.length - 1 ? { borderBottomWidth: 0 } : {}),
                  opacity: ok ? 1 : 0.55,
                }),
                onPress: (event: PressEvent) => add(event, f),
              },
              h(
                P.View as never,
                { style: { flex: 1, gap: 2 } },
                h(P.Text as never, { style: s.strong }, foundLabel(f)),
                f.name ?? f.model ? h(P.Text as never, { style: s.meta }, whereOf(f)) : null,
              ),
              h(P.Text as never, { style: ok ? { ...s.secondaryStrong, color: color.accent } : s.secondary }, mark),
            );
          }),
        )
      : null,
    error ? h(P.Text as never, { testID: 'add-printer:error', style: s.error, accessibilityLiveRegion: 'polite' }, error) : null,
    h(
      P.View as never,
      { style: { ...s.inline, flexWrap: 'wrap', gap: SPACE.s } },
      h(Button, { testID: 'add-printer:scan', label: phase.kind === 'scanning' ? 'Looking…' : 'Scan again', tone: 'secondary', compact: true, disabled: busy, onPress: scan }),
      h(Button, { testID: 'add-printer:help', label: 'Not listed?', tone: 'secondary', compact: true, onPress: () => setHelp(v => !v) }),
    ),
    help ? h(P.Text as never, { testID: 'add-printer:help-text', style: s.secondary }, NOT_LISTED_HELP) : null,
    help ? h(GroupLabel, { text: 'Type its address' }) : null,
    help
      ? h(
          P.View as never,
          { style: { gap: SPACE.s } },
          h(P.Text as never, { style: s.secondary }, 'A Klipper or OctoPrint printer on your home network: type its address. The PC only asks it what it is.'),
          h(P.TextInput as never, {
            testID: 'add-printer:address',
            accessibilityLabel: 'Printer address',
            value: typed,
            onChangeText: setTyped,
            autoCorrect: false,
            autoCapitalize: 'none',
            keyboardType: 'url',
            placeholder: '192.168.1.50',
            style: s.input,
          }),
          h(Button, {
            testID: 'add-printer:check',
            label: probing ? 'Checking…' : 'Check address',
            tone: 'secondary',
            compact: true,
            disabled: probing || busy || typed.trim().length === 0,
            onPress: probe,
          }),
        )
      : null,
  );
}
