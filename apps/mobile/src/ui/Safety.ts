// Stop Printer and the kill switch in the frame (app-ui.md, "Stop and the
// kill switch"). Both are human-only (safety-policy.md "Human-only actions"):
// a tap makes a one-shot user activation from its own press event and goes
// through the renderer's HumanOnlyGate straight to the PC's API. Releasing
// the kill switch is human-only too: a user activation from its own press,
// then `POST /v1/kill-switch/release` with the phone's credential. None of
// them is ever disabled by what the Assistant, the model or the chat is
// doing, and none of them goes to the Assistant.

import { useState } from 'react';
import { userActivationFromPress } from '#a2ui';
import type { HumanOnlyGate, UserActivation } from '#a2ui';
import type { RefabClient } from '../api/client.ts';
import type { StripItem } from '../status/strip.ts';
import { Button, h, styles, usePlatform } from './kit.ts';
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

export function TapStatus({ testID, state }: { testID?: string; state: RunState }): ReturnType<typeof h> | null {
  const { primitives: P } = usePlatform();
  if (state.phase === 'idle') return null;
  return h(P.Text as never, { testID, style: state.phase === 'failed' ? styles.error : styles.detail, accessibilityLiveRegion: 'polite' }, state.text);
}

/** `Stop <name>`: Stop Printer for one printer. */
export function StopButton({
  gate,
  printerId,
  name,
  testID,
  onDone,
}: {
  gate: HumanOnlyGate;
  printerId: string;
  name: string;
  testID?: string;
  onDone?: () => void;
}): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const { state, tap } = useHumanTap(onDone);
  return h(
    P.View as never,
    { style: { gap: 4 } },
    h(Button, {
      testID: testID ?? `stop:${printerId}`,
      label: `Stop ${name}`,
      tone: 'danger',
      onPress: event => tap(event, activation => gate.run('stopPrinter', { printerId }, activation), `Stop sent to ${name}.`),
    }),
    h(TapStatus, { state }),
  );
}

/** The kill switch: `Stop everything (kill switch)`, or `Release kill switch` while it is engaged. */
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
  const kill = useHumanTap(onDone);
  return h(
    P.View as never,
    { style: { gap: 4 } },
    engaged
      ? h(P.Text as never, { testID: 'kill-switch:on', style: styles.strong }, 'Kill switch on')
      : null,
    engaged
      ? h(Button, {
          testID: 'kill-switch:release',
          label: 'Release kill switch',
          tone: 'secondary',
          onPress: event => kill.tap(event, () => client.releaseKillSwitch(), 'Kill switch released: held jobs back in the queue, agents back on.'),
        })
      : h(Button, {
          testID: 'kill-switch',
          label: 'Stop everything (kill switch)',
          tone: 'danger',
          onPress: event =>
            kill.tap(event, activation => gate.run('engageKillSwitch', {}, activation), 'Kill switch engaged: jobs cancelled, queue held, agents paused.'),
        }),
    h(TapStatus, { testID: 'kill-switch:status', state: kill.state }),
  );
}

/** The Stop sheet: Stop for every printer and the kill switch, from what the app already holds. */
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
  return h(
    P.View as never,
    { testID: 'stop-sheet', style: { gap: 12 } },
    printers.map(p => h(StopButton, { key: p.printerId, gate, printerId: p.printerId, name: p.name, onDone })),
    h(KillSwitchControl, { gate, client, engaged: false, onDone }),
    h(
      P.Text as never,
      { style: styles.detail },
      'A printer busy heating or homing may stop only after that step. Its power switch always stops it at once.',
    ),
  );
}
