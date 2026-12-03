// The printer sheet (app-ui.md): one printer's status, temperatures,
// progress, when the PC last heard from it and both auto-approve switches;
// under them its running job and its queued jobs in order (Jobs.ts); its
// manual controls (M1-18) in the states they apply to; Stop; its Settings;
// and `Ask about this printer`, which only fills the composer.

import type { HumanOnlyGate, RefabA2uiSession } from '#a2ui';
import type { RefabClient } from '../api/client.ts';
import type { StripItem } from '../status/strip.ts';
import { ControlRow } from './Controls.ts';
import type { ControlTarget } from './Controls.ts';
import { PrinterJobs } from './Jobs.ts';
import { Button, h, styles, usePlatform } from './kit.ts';
import { StopButton } from './Safety.ts';

/** The composer text `Ask about this printer` puts in. */
export function askAbout(name: string): string {
  return `${name}: `;
}

export function PrinterSheetBody({
  gate,
  client,
  session,
  item,
  target,
  tick,
  nowS,
  onChanged,
  onSettings,
  onAsk,
}: {
  gate: HumanOnlyGate;
  client: RefabClient;
  session: RefabA2uiSession;
  item: StripItem;
  target: ControlTarget | undefined;
  /** Changes on each frame refresh: the jobs are read again. */
  tick: number;
  nowS: number;
  onChanged: () => void;
  onSettings: () => void;
  onAsk: () => void;
}): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const base = `printer:${item.printerId}`;
  const state = item.progressPct !== undefined ? `${item.stateLabel} · ${Math.round(item.progressPct)}%` : item.stateLabel;
  return h(
    P.View as never,
    { testID: base, style: { gap: 12 }, accessibilityLabel: `${item.name}: ${item.stateLabel}` },
    h(
      P.View as never,
      { style: styles.section },
      h(P.Text as never, { testID: `${base}:state`, style: styles.strong }, state),
      item.temps ? h(P.Text as never, { testID: `${base}:temps`, style: styles.body }, item.temps) : null,
      h(P.Text as never, { testID: `${base}:last-seen`, style: styles.detail }, item.lastSeenLabel),
      h(P.Text as never, { testID: `${base}:switches`, style: styles.detail }, item.switchesLabel),
    ),
    h(PrinterJobs, { client, session, printerId: item.printerId, progressPct: item.progressPct, tick, nowS }),
    target ? h(ControlRow, { client, target, onChanged }) : null,
    h(StopButton, { gate, printerId: item.printerId, name: item.name, onDone: onChanged }),
    h(Button, { testID: `${base}:settings`, label: 'Settings', tone: 'secondary', onPress: onSettings }),
    h(Button, { testID: `${base}:ask`, label: 'Ask about this printer', tone: 'secondary', onPress: onAsk }),
  );
}
