// Stop Printer and the kill switch in the frame (app-ui.md, "Stop and the
// kill switch"). Both are human-only (safety-policy.md "Human-only actions"):
// a tap makes a one-shot user activation from its own press event and goes
// through the renderer's HumanOnlyGate straight to the PC's API. Releasing
// the kill switch is human-only too: a user activation from its own press,
// then `POST /v1/kill-switch/release` with the phone's credential. None of
// them is ever disabled by what the Assistant, the model or the chat is
// doing, and none of them goes to the Assistant. After a tap, a short line
// says what happened (`Ender 3 stopped`).

import { useState } from 'react';
import { userActivationFromPress } from '#a2ui';
import type { HumanOnlyGate, UserActivation } from '#a2ui';
import type { RefabClient } from '../api/client.ts';
import type { StripItem } from '../status/strip.ts';
import { SPACE, useTheme } from '../theme/index.ts';
import { Button, h, usePlatform } from './kit.ts';
import type { PressEvent } from './kit.ts';

type RunState = { phase: 'idle' } | { phase: 'sent'; text: string } | { phase: 'failed'; text: string };

/** One human-only tap: an activation from this press, then the call; its outcome in words. */
export function useHumanTap(onDone?: () => void): {
  state: RunState;
  tap: (event: PressEvent, run: (activation: UserActivation) => Promise<unknown>, done: string) => void;
} {
  const [state, setState] = useState<RunState>({ phase: 'idle' });
  const tap = (event: PressEvent, run: (activation: UserActivation) => Promise<unknown>, done: string): void => {
    let activation: UserActivation;
    try {
      activation = userActivationFromPress(event);
    } catch {
      return;
    }
    run(activation).then(
      () => {
        setState({ phase: 'sent', text: done });
        onDone?.();
      },
      (e: unknown) => setState({ phase: 'failed', text: e instanceof Error && e.message ? e.message : 'That did not go through. Try again.' }),
    );
  };
  return { state, tap };
}

export function TapStatus({ testID, state, center }: { testID?: string; state: RunState; center?: boolean }): ReturnType<typeof h> | null {
  const { primitives: P } = usePlatform();
  const { styles: s } = useTheme();
  if (state.phase === 'idle') return null;
  return h(
    P.Text as never,
    { testID, style: { ...(state.phase === 'failed' ? s.error : s.secondaryStrong), ...(center ? { textAlign: 'center' } : {}) }, accessibilityLiveRegion: 'polite' },
    state.text,
  );
}

/** What a stop says once sent. */
export function stoppedText(name: string): string {
  return `${name} stopped`;
}

/** Stop Printer for one printer: `Stop <name>`, or `Stop` where the name is already on screen. */
export function StopButton({
  gate,
  printerId,
  name,
  testID,
  short,
  compact,
  grow,
  onDone,
}: {
  gate: HumanOnlyGate;
  printerId: string;
  name: string;
  testID?: string;
  /** Shows only `Stop` (a printer's page names the printer); screen readers still hear the name. */
  short?: boolean;
  compact?: boolean;
  grow?: boolean;
  onDone?: () => void;
}): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const { state, tap } = useHumanTap(onDone);
  const id = testID ?? `stop:${printerId}`;
  return h(
    P.View as never,
    { style: { gap: SPACE.xs, ...(grow ? { flex: 1 } : {}) } },
    h(Button, {
      testID: id,
      label: short ? 'Stop' : `Stop ${name}`,
      accessibilityLabel: `Stop ${name}`,
      icon: 'stop',
      tone: 'danger',
      compact,
      onPress: event => tap(event, activation => gate.run('stopPrinter', { printerId }, activation), stoppedText(name)),
    }),
    h(TapStatus, { testID: `${id}:status`, state }),
  );
}

/** The kill switch: `Stop everything`, or `Release kill switch` while it is engaged. */
export function KillSwitchControl({
  gate,
  client,
  engaged,
  onDone,
}: {
  gate: HumanOnlyGate;
  client: RefabClient;
  /** From `GET /v1/kill-switch`; unknown shows the switch, never the release. */
  engaged: boolean;
  onDone?: () => void;
}): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const { styles: s } = useTheme();
  const kill = useHumanTap(onDone);
  return h(
    P.View as never,
    { style: { gap: SPACE.s } },
    engaged
      ? h(P.Text as never, { testID: 'kill-switch:on', style: { ...s.strong, textAlign: 'center' } }, 'Kill switch on')
      : null,
    engaged
      ? h(Button, {
          testID: 'kill-switch:release',
          label: 'Release kill switch',
          tone: 'secondary',
          onPress: event => kill.tap(event, () => client.releaseKillSwitch(), 'Released. Agents can work again.'),
        })
      : h(Button, {
          testID: 'kill-switch',
          label: 'Stop everything',
          icon: 'stop',
          tone: 'danger',
          onPress: event => kill.tap(event, activation => gate.run('engageKillSwitch', {}, activation), 'Everything stopped'),
        }),
    engaged
      ? h(P.Text as never, { style: { ...s.meta, textAlign: 'center' } }, 'Printers stay stopped and agents paused until you release it.')
      : h(P.Text as never, { style: { ...s.meta, textAlign: 'center' } }, 'Stops all printers and pauses agents'),
    h(TapStatus, { testID: 'kill-switch:status', state: kill.state, center: true }),
  );
}

/** The Stop sheet: Stop for every printer and Stop everything, from what the app already holds. */
export function StopSheetBody({
  gate,
  client,
  printers,
  onDone,
}: {
  gate: HumanOnlyGate;
  client: RefabClient;
  printers: readonly StripItem[];
  onDone: () => void;
}): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const { styles: s } = useTheme();
  return h(
    P.View as never,
    { testID: 'stop-sheet', style: { gap: SPACE.m } },
    printers.map(p => h(StopButton, { key: p.printerId, gate, printerId: p.printerId, name: p.name, onDone })),
    h(P.View as never, { style: s.hairline }),
    h(KillSwitchControl, { gate, client, engaged: false, onDone }),
    h(P.Text as never, { style: s.meta }, 'A printer busy heating or homing may stop only after that step. Its power switch always stops it at once.'),
  );
}
