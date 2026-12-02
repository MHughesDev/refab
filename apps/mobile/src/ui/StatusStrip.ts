// The glanceable printer status strip (plain UI, ADR-0021) and the
// controls that are always there: Stop Printer for each printer and the
// kill switch. Both are human-only (safety-policy.md "Human-only actions"):
// a tap makes a one-shot user activation from its own press event and goes
// through the renderer's HumanOnlyGate straight to the PC's API. They are
// never disabled, whatever the Assistant, the model or the chat is doing.

import { useState } from 'react';
import { userActivationFromPress } from '#a2ui';
import type { HumanOnlyGate } from '#a2ui';
import type { StripItem } from '../status/strip.ts';
import { Button, colors, h, styles, usePlatform } from './kit.ts';
import type { PressEvent } from './kit.ts';

const TONE_COLOR = { ready: colors.ok, busy: colors.primary, attention: colors.warn, offline: colors.muted } as const;

function StripCard({ item }: { item: StripItem }): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const base = `strip:${item.printerId}`;
  return h(
    P.View as never,
    { testID: base, style: { ...styles.card, minWidth: 220 }, accessibilityLabel: `${item.name}: ${item.stateLabel}` },
    h(P.Text as never, { style: styles.heading }, item.name),
    h(
      P.Text as never,
      { testID: `${base}:state`, style: { fontSize: 14, fontWeight: '600', color: TONE_COLOR[item.tone] } },
      item.progressPct !== undefined ? `${item.stateLabel} · ${Math.round(item.progressPct)}%` : item.stateLabel,
    ),
    item.temps ? h(P.Text as never, { style: styles.detail }, item.temps) : null,
    h(P.Text as never, { testID: `${base}:last-seen`, style: styles.detail }, item.lastSeenLabel),
    h(P.Text as never, { testID: `${base}:switches`, style: styles.detail }, item.switchesLabel),
  );
}

export function StatusStrip({ items, loaded }: { items: readonly StripItem[]; loaded: boolean }): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  return h(
    P.ScrollView as never,
    { testID: 'strip', horizontal: true, contentContainerStyle: { gap: 8 }, accessibilityLabel: 'Printers' },
    items.length > 0
      ? items.map(item => h(StripCard, { key: item.printerId, item }))
      : h(P.Text as never, { style: styles.detail }, loaded ? 'No printers yet. Add one from the Refab tray on your PC.' : 'Loading printers…'),
  );
}

type RunState = { phase: 'idle' } | { phase: 'sent'; text: string } | { phase: 'failed'; text: string };

function useTap(): { state: RunState; tap: (event: PressEvent, run: (activation: ReturnType<typeof userActivationFromPress>) => Promise<void>, done: string) => void } {
  const [state, setState] = useState<RunState>({ phase: 'idle' });
  const tap = (event: PressEvent, run: (activation: ReturnType<typeof userActivationFromPress>) => Promise<void>, done: string): void => {
    let activation;
    try {
      activation = userActivationFromPress(event);
    } catch {
      return;
    }
    run(activation).then(
      () => setState({ phase: 'sent', text: done }),
      (e: unknown) => setState({ phase: 'failed', text: e instanceof Error && e.message ? e.message : 'That did not go through. Try again.' }),
    );
  };
  return { state, tap };
}

function StopButton({ gate, printerId, name }: { gate: HumanOnlyGate; printerId: string; name: string }): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const { state, tap } = useTap();
  return h(
    P.View as never,
    { style: { gap: 4 } },
    h(Button, {
      testID: `stop:${printerId}`,
      label: `Stop ${name}`,
      tone: 'danger',
      onPress: event => tap(event, activation => gate.run('stopPrinter', { printerId }, activation), `Stop sent to ${name}.`),
    }),
    state.phase !== 'idle'
      ? h(P.Text as never, { style: state.phase === 'failed' ? styles.error : styles.detail, accessibilityLiveRegion: 'polite' }, state.text)
      : null,
  );
}

/** Stop Printer for every printer and the kill switch: always shown, never disabled. */
export function SafetyControls({ gate, printers }: { gate: HumanOnlyGate; printers: readonly { printerId: string; name: string }[] }): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const kill = useTap();
  return h(
    P.View as never,
    { testID: 'safety', style: { ...styles.card, gap: 8 } },
    printers.map(p => h(StopButton, { key: p.printerId, gate, printerId: p.printerId, name: p.name })),
    printers.length > 0
      ? h(
          P.Text as never,
          { style: styles.detail },
          'A printer busy heating or homing may stop only after that step. Its power switch always stops it at once.',
        )
      : null,
    h(Button, {
      testID: 'kill-switch',
      label: 'Stop everything (kill switch)',
      tone: 'danger',
      onPress: event => kill.tap(event, activation => gate.run('engageKillSwitch', {}, activation), 'Kill switch engaged: jobs cancelled, queue held, agents paused.'),
    }),
    kill.state.phase !== 'idle'
      ? h(
          P.Text as never,
          { testID: 'kill-switch:status', style: kill.state.phase === 'failed' ? styles.error : styles.detail, accessibilityLiveRegion: 'polite' },
          kill.state.text,
        )
      : null,
  );
}
