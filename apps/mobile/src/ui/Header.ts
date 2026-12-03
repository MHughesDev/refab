// The header (app-ui.md, "Home: the chat"): one line, on every screen of a
// paired phone. The menu glyph, one chip per printer (a tap opens its sheet;
// `Add a printer` with none), and Stop: one tap with exactly one active
// printer, else the Stop sheet, opened from what the app already holds. While
// the kill switch is engaged, `Kill switch on` stands in place of Stop.

import type { HumanOnlyGate } from '#a2ui';
import { stopPlan } from '../status/frame.ts';
import type { StripItem } from '../status/strip.ts';
import { Button, colors, h, styles, usePlatform } from './kit.ts';
import { TapStatus, useHumanTap } from './Safety.ts';

const chipStyle = { paddingVertical: 6, paddingHorizontal: 12, borderRadius: 16, backgroundColor: colors.fill } as const;

function Chip({ testID, label, detail, onPress }: { testID: string; label: string; detail?: string; onPress: () => void }): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  return h(
    P.Pressable as never,
    { testID, role: 'button', accessibilityLabel: detail ? `${label}: ${detail}` : label, style: { ...chipStyle, ...styles.row, gap: 6 }, onPress },
    h(P.Text as never, { style: styles.strong }, label),
    detail ? h(P.Text as never, { testID: `${testID}:status`, style: styles.detail }, detail) : null,
  );
}

export function Header({
  gate,
  printers,
  loaded,
  killSwitchOn,
  onMenu,
  onPrinter,
  onAddPrinter,
  onStopSheet,
  onChanged,
}: {
  gate: HumanOnlyGate;
  printers: readonly StripItem[];
  /** The printers' first read is in. */
  loaded: boolean;
  killSwitchOn: boolean;
  onMenu: () => void;
  onPrinter: (printerId: string) => void;
  onAddPrinter: () => void;
  onStopSheet: () => void;
  onChanged: () => void;
}): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const stop = useHumanTap(onChanged);
  const plan = stopPlan(printers);
  let right: ReturnType<typeof h> | null = null;
  if (killSwitchOn) {
    right = h(
      P.Pressable as never,
      { testID: 'header:kill-switch-on', role: 'button', accessibilityLabel: 'Kill switch on', style: { paddingVertical: 6 }, onPress: onMenu },
      h(P.Text as never, { style: { ...styles.strong, color: colors.danger } }, 'Kill switch on'),
    );
  } else if (plan.kind === 'one') {
    right = h(Button, {
      testID: 'header:stop',
      label: `Stop ${plan.name}`,
      tone: 'danger',
      onPress: event =>
        stop.tap(event, activation => gate.run('stopPrinter', { printerId: plan.printerId }, activation), `Stop sent to ${plan.name}.`),
    });
  } else if (plan.kind === 'sheet') {
    right = h(Button, { testID: 'header:stop', label: 'Stop', tone: 'danger', onPress: onStopSheet });
  }
  return h(
    P.View as never,
    { testID: 'header', style: { gap: 4 } },
    h(
      P.View as never,
      { style: styles.row },
      h(
        P.Pressable as never,
        { testID: 'menu:open', role: 'button', accessibilityLabel: 'Menu', style: { paddingVertical: 6, paddingRight: 4 }, onPress: onMenu },
        h(P.Text as never, { style: styles.heading }, '☰'),
      ),
      h(
        P.ScrollView as never,
        { testID: 'chips', horizontal: true, style: { flex: 1 }, contentContainerStyle: { gap: 8 }, accessibilityLabel: 'Printers' },
        printers.length > 0
          ? printers.map(p => h(Chip, { key: p.printerId, testID: `chip:${p.printerId}`, label: p.name, detail: p.chip, onPress: () => onPrinter(p.printerId) }))
          : loaded
            ? h(Chip, { testID: 'chip:add-printer', label: 'Add a printer', onPress: onAddPrinter })
            : null,
      ),
      right,
    ),
    h(TapStatus, { testID: 'header:status', state: stop.state }),
  );
}
