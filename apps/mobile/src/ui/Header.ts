// The header (app-ui.md, "Home: the chat"): one line, on every screen of a
// paired phone. The menu mark, one chip per printer (a status mark, the name
// and one short word; a tap opens its page; `Add a printer` with none), and
// Stop: one tap with exactly one active printer, else the Stop sheet, opened
// from what the app already holds. While the kill switch is engaged,
// `Kill switch on` stands in place of Stop. A stop sent from here is
// confirmed under the header (`Ender 3 stopped`).

import type { HumanOnlyGate } from '#a2ui';
import { stopPlan } from '../status/frame.ts';
import type { StatusMark, StripItem } from '../status/strip.ts';
import { pressable, RADIUS, SPACE, TOUCH, useTheme } from '../theme/index.ts';
import { Icon } from '../theme/icons.ts';
import { Button, h, IconButton, Mark, usePlatform } from './kit.ts';
import { stoppedText, TapStatus, useHumanTap } from './Safety.ts';

/** A printer chip: its mark, its name and one word. */
export interface HeaderChip {
  printerId: string;
  name: string;
  word: string;
  mark: StatusMark;
  progressPct?: number;
}

function Chip({
  testID,
  label,
  word,
  mark,
  progressPct,
  onPress,
}: {
  testID: string;
  label: string;
  word?: string;
  mark?: StatusMark;
  progressPct?: number;
  onPress: () => void;
}): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const { styles: s, color } = useTheme();
  return h(
    P.Pressable as never,
    {
      testID,
      role: 'button',
      accessibilityLabel: word ? `${label}: ${word}` : label,
      style: pressable({
        ...s.inline,
        minHeight: TOUCH.min,
        minWidth: TOUCH.min,
        paddingHorizontal: SPACE.m,
        borderRadius: RADIUS.pill,
        borderWidth: 1,
        borderColor: color.hairline,
        backgroundColor: color.surface,
      }),
      onPress,
    },
    mark ? h(Mark, { testID: `${testID}:mark`, mark, progressPct }) : h(Icon, { primitives: P, name: 'plus', size: 16, color: color.text }),
    h(P.Text as never, { style: s.secondaryStrong, numberOfLines: 1 }, label),
    word ? h(P.Text as never, { testID: `${testID}:status`, style: s.secondary }, word) : null,
  );
}

export function Header({
  gate,
  printers,
  chips,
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
  /** The chips, one per printer, oldest first. */
  chips: readonly HeaderChip[];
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
  const { color } = useTheme();
  const stop = useHumanTap(onChanged);
  const plan = stopPlan(printers);
  let right: ReturnType<typeof h> | null = null;
  if (killSwitchOn) {
    right = h(Button, { testID: 'header:kill-switch-on', label: 'Kill switch on', tone: 'danger', compact: true, onPress: onMenu });
  } else if (plan.kind === 'one') {
    right = h(Button, {
      testID: 'header:stop',
      label: 'Stop',
      accessibilityLabel: `Stop ${plan.name}`,
      icon: 'stop',
      tone: 'danger',
      compact: true,
      onPress: event => stop.tap(event, activation => gate.run('stopPrinter', { printerId: plan.printerId }, activation), stoppedText(plan.name)),
    });
  } else if (plan.kind === 'sheet') {
    right = h(Button, { testID: 'header:stop', label: 'Stop', icon: 'stop', tone: 'danger', compact: true, onPress: onStopSheet });
  }
  return h(
    P.View as never,
    { testID: 'header', style: { backgroundColor: color.surface, borderBottomWidth: 1, borderColor: color.hairline } },
    h(
      P.View as never,
      { style: { flexDirection: 'row', alignItems: 'center', gap: SPACE.s, paddingHorizontal: SPACE.m, paddingTop: SPACE.s, paddingBottom: SPACE.s } },
      h(IconButton, { testID: 'menu:open', icon: 'menu', label: 'Menu', onPress: onMenu }),
      h(
        P.ScrollView as never,
        {
          testID: 'chips',
          horizontal: true,
          showsHorizontalScrollIndicator: false,
          style: { flex: 1 },
          contentContainerStyle: { gap: SPACE.s - 2, alignItems: 'center' },
          accessibilityLabel: 'Printers',
        },
        chips.length > 0
          ? chips.map(c =>
              h(Chip, { key: c.printerId, testID: `chip:${c.printerId}`, label: c.name, word: c.word, mark: c.mark, progressPct: c.progressPct, onPress: () => onPrinter(c.printerId) }),
            )
          : loaded
            ? h(Chip, { testID: 'chip:add-printer', label: 'Add a printer', onPress: onAddPrinter })
            : null,
      ),
      right,
    ),
    stop.state.phase !== 'idle'
      ? h(P.View as never, { style: { paddingHorizontal: SPACE.l, paddingBottom: SPACE.s, alignItems: 'flex-end' } }, h(TapStatus, { testID: 'header:status', state: stop.state }))
      : null,
  );
}
