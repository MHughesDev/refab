// Human-only settings and secrets in plain UI (the menu's Settings, and a
// printer page's Settings for one printer), reachable even when the
// Assistant is down: first `Assistant`, which opens Settings → Assistant
// (the model provider, its address, model and key; ADR-0038,
// AssistantSettings.ts); each printer's profile, approval mode and safety
// limits (the Refab SettingsCard), its access code for a network printer
// (SecureInput); from P1 the scan tier (ComputeTierCard, P1-17). At the
// bottom, the link to the open-source licences. Taps go to the PC's API
// with the phone's credential; a typed secret lives only in the input's
// own state until it is sent, and never in the chat or any A2UI data model.

import type { RefabA2uiSession } from '#a2ui';
import type { StripItem } from '../status/strip.ts';
import { SPACE, useTheme } from '../theme/index.ts';
import { GroupLabel, h, LinkRow, usePlatform } from './kit.ts';
import { LocalCardView } from './local-cards.ts';

/** One printer's human-only settings: its profile form, approval mode, safety limits, and its access code if it is on the network. */
export function PrinterSettings({
  session,
  printer,
  network,
}: {
  session: RefabA2uiSession;
  printer: StripItem;
  network: boolean;
}): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const id = printer.printerId;
  return h(
    P.View as never,
    { testID: `settings:${id}`, style: { gap: SPACE.m } },
    h(GroupLabel, { text: printer.name }),
    h(LocalCardView, { session, card: { component: 'SettingsCard', printerId: id, section: 'machine_profile' } }),
    h(LocalCardView, { session, card: { component: 'SettingsCard', printerId: id, section: 'approval_mode' } }),
    h(LocalCardView, { session, card: { component: 'SettingsCard', printerId: id, section: 'safety_limits' } }),
    network ? h(LocalCardView, { session, card: { component: 'SecureInput', printerId: id, secret: 'access_code' } }) : null,
  );
}

/** The menu's Settings: Assistant, every printer's settings, the scan tier and the licences link. */
export function SettingsBody({
  session,
  printers,
  networkPrinters,
  onAssistant,
  onLicences,
}: {
  session: RefabA2uiSession;
  printers: readonly StripItem[];
  networkPrinters: ReadonlySet<string>;
  /** Opens Settings → Assistant. */
  onAssistant: () => void;
  onLicences: () => void;
}): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const { styles } = useTheme();
  return h(
    P.View as never,
    { testID: 'settings', style: { gap: SPACE.xxl } },
    h(LinkRow, { testID: 'settings:assistant', icon: 'chat', label: 'Assistant', detail: 'Model provider, key and limits', last: true, onPress: onAssistant }),
    printers.map(p => h(PrinterSettings, { key: p.printerId, session, printer: p, network: networkPrinters.has(p.printerId) })),
    printers.length === 0 ? h(P.Text as never, { testID: 'settings:no-printers', style: styles.secondary }, 'No printers yet.') : null,
    // The scan tier: what the PC's graphics allow, and the person's pin (photos-to-cad.md, "A pinned lower tier").
    h(P.View as never, { testID: 'settings:scan-tier', style: { gap: SPACE.m } }, h(GroupLabel, { text: 'Scans' }), h(LocalCardView, { session, card: { component: 'ComputeTierCard' } })),
    h(
      P.Text as never,
      { style: styles.secondary },
      'Pairing phones, agent grants and the "Allow auto-approve" tick are set only in the Refab tray on your PC.',
    ),
    h(LinkRow, { testID: 'settings:licences', icon: 'file', label: 'Open-source licences', last: true, onPress: onLicences }),
  );
}
