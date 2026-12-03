// Human-only settings and secrets in plain UI (the menu's Settings, and a
// printer page's Settings for one printer), reachable even when the
// Assistant is down: first `Assistant`, which opens Settings → Assistant
// (the model provider, its address, model and key; ADR-0038,
// AssistantSettings.ts); each printer's profile, approval mode and safety
// limits (the Refab SettingsCard), its access code for a network printer
// (SecureInput); from P1 the scan tier (ComputeTierCard, P1-17); the slicer
// the PC uses, one read-only line (G-01). At the
// bottom, the link to the open-source licences and the privacy policy
// (docs/privacy.md on GitHub, opened in the browser; M4-01). Taps go to the PC's API
// with the phone's credential; a typed secret lives only in the input's
// own state until it is sent, and never in the chat or any A2UI data model.

import { useEffect, useState } from 'react';
import type { RefabA2uiSession } from '#a2ui';
import type { SlicerStatus } from '@refab/client/api/types';
import { phoneSlicerLine } from '@refab/client/status/slicer';
import type { RefabClient } from '../api/client.ts';
import type { StripItem } from '../status/strip.ts';
import { SPACE, useTheme } from '../theme/index.ts';
import { GroupLabel, h, LinkRow, usePlatform } from './kit.ts';
import { LocalCardView } from './local-cards.ts';

/** The privacy policy: docs/privacy.md on GitHub (the Play listing's privacy-policy URL). */
export const PRIVACY_POLICY_URL = 'https://github.com/MHughesDev/refab/blob/main/docs/privacy.md';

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

/**
 * `Slicer` (app-ui.md, Settings; G-01): one read-only line, the slicer the
 * PC uses (`GET /v1/slicer`). The phone never chooses or searches for one: that
 * is the Windows app's Settings › Slicer. Nothing shows until the PC answers.
 */
export function SlicerLine({ client }: { client: RefabClient }): ReturnType<typeof h> | null {
  const { primitives: P } = usePlatform();
  const { styles } = useTheme();
  const [status, setStatus] = useState<SlicerStatus | undefined>(undefined);
  useEffect(() => {
    let live = true;
    client.getSlicer().then(
      s => live && setStatus(s),
      () => undefined,
    );
    return () => {
      live = false;
    };
  }, [client]);
  if (!status) return null;
  const { line, hint } = phoneSlicerLine(status);
  return h(
    P.View as never,
    { testID: 'settings:slicer', style: { gap: SPACE.xs } },
    h(GroupLabel, { text: 'Slicer' }),
    h(P.Text as never, { testID: 'settings:slicer:line', style: styles.body }, line),
    hint ? h(P.Text as never, { testID: 'settings:slicer:hint', style: styles.secondary }, hint) : null,
  );
}

/** The menu's Settings: Assistant, every printer's settings, the scan tier, the slicer and the licences link. */
export function SettingsBody({
  client,
  session,
  printers,
  networkPrinters,
  onAssistant,
  onLicences,
}: {
  client: RefabClient;
  session: RefabA2uiSession;
  printers: readonly StripItem[];
  networkPrinters: ReadonlySet<string>;
  /** Opens Settings → Assistant. */
  onAssistant: () => void;
  onLicences: () => void;
}): ReturnType<typeof h> {
  const { primitives: P, openUrl } = usePlatform();
  const { styles } = useTheme();
  return h(
    P.View as never,
    { testID: 'settings', style: { gap: SPACE.xxl } },
    h(LinkRow, { testID: 'settings:assistant', icon: 'chat', label: 'Assistant', detail: 'Model provider, key and limits', last: true, onPress: onAssistant }),
    printers.map(p => h(PrinterSettings, { key: p.printerId, session, printer: p, network: networkPrinters.has(p.printerId) })),
    printers.length === 0 ? h(P.Text as never, { testID: 'settings:no-printers', style: styles.secondary }, 'No printers yet.') : null,
    // The scan tier: what the PC's graphics allow, and the person's pin (photos-to-cad.md, "A pinned lower tier").
    h(P.View as never, { testID: 'settings:scan-tier', style: { gap: SPACE.m } }, h(GroupLabel, { text: 'Scans' }), h(LocalCardView, { session, card: { component: 'ComputeTierCard' } })),
    h(SlicerLine, { client }),
    h(
      P.Text as never,
      { style: styles.secondary },
      'Pairing phones, agent grants and the "Allow auto-approve" tick are set only in the Refab tray on your PC.',
    ),
    h(
      P.View as never,
      null,
      h(LinkRow, { testID: 'settings:licences', icon: 'file', label: 'Open-source licences', onPress: onLicences }),
      h(LinkRow, { testID: 'settings:privacy', icon: 'file', label: 'Privacy policy', detail: 'Opens on GitHub', last: true, onPress: () => openUrl(PRIVACY_POLICY_URL) }),
    ),
  );
}
