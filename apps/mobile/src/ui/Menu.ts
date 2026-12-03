// The menu (app-ui.md): the kill switch on top, then Printers, Jobs and
// Settings (Jobs.ts holds the Jobs screen). Printers lists each printer with
// its chip status, and Add printer.

import type { HumanOnlyGate } from '#a2ui';
import type { RefabClient } from '../api/client.ts';
import type { StripItem } from '../status/strip.ts';
import { Button, h, LinkRow, styles, usePlatform } from './kit.ts';
import { KillSwitchControl } from './Safety.ts';

export type MenuEntry = 'printers' | 'jobs' | 'settings';

export function MenuBody({
  gate,
  client,
  killSwitchOn,
  onOpen,
  onChanged,
}: {
  gate: HumanOnlyGate;
  client: RefabClient;
  killSwitchOn: boolean;
  onOpen: (entry: MenuEntry) => void;
  onChanged: () => void;
}): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  return h(
    P.View as never,
    { testID: 'menu', style: { gap: 12 } },
    h(P.View as never, { style: styles.section }, h(KillSwitchControl, { gate, client, engaged: killSwitchOn, onDone: onChanged })),
    h(LinkRow, { testID: 'menu:printers', label: 'Printers', onPress: () => onOpen('printers') }),
    h(LinkRow, { testID: 'menu:jobs', label: 'Jobs', onPress: () => onOpen('jobs') }),
    h(LinkRow, { testID: 'menu:settings', label: 'Settings', onPress: () => onOpen('settings') }),
  );
}

export function PrintersBody({
  printers,
  onPrinter,
  onAdd,
}: {
  printers: readonly StripItem[];
  onPrinter: (printerId: string) => void;
  onAdd: () => void;
}): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  return h(
    P.View as never,
    { testID: 'printers', style: { gap: 12 } },
    printers.map(p => h(LinkRow, { key: p.printerId, testID: `printers:${p.printerId}`, label: p.name, detail: p.chip, onPress: () => onPrinter(p.printerId) })),
    printers.length === 0 ? h(P.Text as never, { testID: 'printers:none', style: styles.detail }, 'No printers yet.') : null,
    h(Button, { testID: 'printers:add', label: 'Add printer', tone: 'secondary', onPress: onAdd }),
  );
}
