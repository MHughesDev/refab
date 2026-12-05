// The person's manual controls (jobs-api.md "Pause" and "Printer controls";
// M1-18), on each printer's page (app-ui.md): Pause while a job prints,
// Resume while it is paused, and, while the printer is idle or paused, a bed
// and a nozzle target and Home all.
//
// These are the person's own buttons in plain UI, never placed by the
// Assistant and never inside an A2UI card. A tap goes straight to the PC's
// API with the phone's credential. The app holds no limit of its own: the
// server's policy and the bridge's gate decide (caps, printer state, the
// printer's allowed remote actions), and a refusal is shown as the server
// words it.

import { useState } from 'react';
import type { ReactNode } from 'react';
import { userActivationFromPress } from '#a2ui';
import type { PrinterId } from '@refab/protocol';
import { PcUnreachableError, RefabApiError } from '../api/client.ts';
import type { RefabClient } from '../api/client.ts';
import type { JobRecord } from '../api/pending.ts';
import type { PrinterRecord } from '../api/types.ts';
import { SPACE, useTheme } from '../theme/index.ts';
import { Button, GroupLabel, h, usePlatform } from './kit.ts';
import type { PressEvent } from './kit.ts';

/** A printer as the controls see it. */
export interface ControlTarget {
  printerId: PrinterId;
  name: string;
  /** What the printer last reported, reduced to what the controls need. */
  printer: 'printing' | 'paused' | 'idle' | 'other';
  /** Its job that is printing or paused, if the server lists one. */
  job?: { jobId: string; name: string; state: string };
}

function printerKind(p: PrinterRecord): ControlTarget['printer'] {
  switch (p.state?.kind) {
    case 'printing':
      return 'printing';
    case 'paused':
      return 'paused';
    case 'idle':
      return 'idle';
    default:
      return 'other';
  }
}

/** Each printer with its printing or paused job. */
export function controlTargets(printers: readonly PrinterRecord[], jobs: readonly JobRecord[]): ControlTarget[] {
  return printers.map(p => {
    const job = jobs.find(j => j.printer_id === p.printer_id && (j.state === 'printing' || j.state === 'paused'));
    return {
      printerId: p.printer_id,
      name: p.name,
      printer: printerKind(p),
      job: job ? { jobId: job.job_id, name: job.name, state: job.state } : undefined,
    };
  });
}

/** Which controls a printer shows now. */
export function controlsFor(t: ControlTarget): { pause: boolean; resume: boolean; heatHome: boolean } {
  return {
    pause: t.printer === 'printing' && t.job?.state === 'printing',
    resume: t.printer === 'paused' && t.job?.state === 'paused',
    heatHome: t.printer === 'idle' || t.printer === 'paused',
  };
}

/** The server's own words for a refusal (e.g. over the cap), or why the PC did not answer. */
export function refusalText(e: unknown): string {
  if (e instanceof RefabApiError || e instanceof PcUnreachableError) return e.message;
  return 'That did not go through. Try again.';
}

type Status = { phase: 'idle' } | { phase: 'busy' } | { phase: 'sent'; text: string } | { phase: 'failed'; text: string };

type Heater = 'nozzle' | 'bed';
const HEATER_NAME: Record<Heater, string> = { nozzle: 'Nozzle', bed: 'Bed' };

/**
 * A printer's controls, as its state allows (the printer page): `Pause` or
 * `Resume` beside Stop (`stop`, always there), then `Home all` and the
 * heaters while the printer is ready or paused, then what the last tap did.
 */
export function ControlRow({
  client,
  target,
  stop,
  onChanged,
}: {
  client: RefabClient;
  target: ControlTarget;
  /** The printer's Stop, drawn beside Pause or Resume. */
  stop?: ReactNode;
  onChanged: () => void;
}): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const { styles: s } = useTheme();
  const [status, setStatus] = useState<Status>({ phase: 'idle' });
  const [targets, setTargets] = useState<Record<Heater, string>>({ nozzle: '', bed: '' });
  const show = controlsFor(target);
  const base = `controls:${target.printerId}`;
  const busy = status.phase === 'busy';

  const run = (event: PressEvent, send: () => Promise<unknown>, done: string): void => {
    try {
      userActivationFromPress(event);
    } catch {
      return;
    }
    setStatus({ phase: 'busy' });
    send().then(
      () => {
        setStatus({ phase: 'sent', text: done });
        onChanged();
      },
      (e: unknown) => setStatus({ phase: 'failed', text: refusalText(e) }),
    );
  };

  const setHeater = (event: PressEvent, heater: Heater, off: boolean): void => {
    const typed = targets[heater].trim();
    const value = off ? 0 : Number(typed);
    if (!off && (typed === '' || !Number.isFinite(value) || value < 0)) {
      setStatus({ phase: 'failed', text: 'Enter a temperature in °C, or tap Off.' });
      return;
    }
    const done = value === 0 ? `${HEATER_NAME[heater]} heater off sent to ${target.name}.` : `${HEATER_NAME[heater]} target ${value} °C sent to ${target.name}.`;
    run(event, () => client.setTemperature(target.printerId, { heater, target_c: value }), done);
  };

  const heaterRow = (heater: Heater): ReturnType<typeof h> =>
    h(
      P.View as never,
      { key: heater, style: s.inline },
      h(P.Text as never, { style: { ...s.body, width: 56 } }, HEATER_NAME[heater]),
      h(P.TextInput as never, {
        testID: `${base}:${heater}:input`,
        accessibilityLabel: `${HEATER_NAME[heater]} target °C on ${target.name}`,
        placeholder: '°C',
        keyboardType: 'numeric',
        value: targets[heater],
        onChangeText: (text: string) => setTargets(t => ({ ...t, [heater]: text })),
        style: { ...s.input, flex: 1, minWidth: 72 },
      }),
      h(Button, {
        testID: `${base}:${heater}:set`,
        label: 'Set',
        accessibilityLabel: `Set ${HEATER_NAME[heater].toLowerCase()}`,
        tone: 'secondary',
        disabled: busy,
        onPress: event => setHeater(event, heater, false),
      }),
      h(Button, {
        testID: `${base}:${heater}:off`,
        label: 'Off',
        accessibilityLabel: `${HEATER_NAME[heater]} heater off`,
        tone: 'secondary',
        disabled: busy,
        onPress: event => setHeater(event, heater, true),
      }),
    );

  const jobButton =
    show.pause && target.job
      ? h(Button, {
          testID: `pause:${target.printerId}`,
          label: 'Pause',
          accessibilityLabel: `Pause ${target.job.name}`,
          icon: 'pause',
          tone: 'secondary',
          grow: true,
          disabled: busy,
          onPress: event => run(event, () => client.pauseJob(target.job!.jobId), `Pause sent to ${target.name}.`),
        })
      : show.resume && target.job
        ? h(Button, {
            testID: `resume:${target.printerId}`,
            label: 'Resume',
            accessibilityLabel: `Resume ${target.job.name}`,
            icon: 'play',
            tone: 'secondary',
            grow: true,
            disabled: busy,
            onPress: event => run(event, () => client.resumeJob(target.job!.jobId), `Resume sent to ${target.name}.`),
          })
        : null;

  return h(
    P.View as never,
    { testID: base, style: { gap: SPACE.m }, accessibilityLabel: `Controls for ${target.name}` },
    jobButton || stop ? h(P.View as never, { style: { flexDirection: 'row', gap: SPACE.s + 2 } }, jobButton, stop ?? null) : null,
    show.heatHome
      ? h(
          P.View as never,
          { testID: `${base}:manual`, style: { gap: SPACE.s } },
          h(GroupLabel, { text: 'Heat and home' }),
          heaterRow('nozzle'),
          heaterRow('bed'),
          h(Button, {
            testID: `home:${target.printerId}`,
            label: 'Home all',
            icon: 'home',
            tone: 'secondary',
            disabled: busy,
            onPress: event => run(event, () => client.homePrinter(target.printerId, { axes: ['x', 'y', 'z'] }), `Home sent to ${target.name}.`),
          }),
        )
      : null,
    status.phase === 'sent' || status.phase === 'failed'
      ? h(
          P.Text as never,
          { testID: `${base}:status`, style: status.phase === 'failed' ? s.error : s.secondaryStrong, accessibilityLiveRegion: 'polite' },
          status.text,
        )
      : null,
  );
}
