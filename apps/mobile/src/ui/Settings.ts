// Human-only settings and secrets in plain UI (the menu's Settings, and a
// printer page's Settings for one printer), reachable even when the
// Assistant is down: first `Assistant`, which opens Settings → Assistant
// (the model provider, its address, model and key; ADR-0038,
// AssistantSettings.ts), then Agent access, Limited or Full (W-10,
// AgentAccess.ts); each printer's profile, approval mode and safety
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
import { AgentAccessCard } from './AgentAccess.ts';

/** The privacy policy: docs/privacy.md on GitHub (the Play listing's privacy-policy URL). */
export const PRIVACY_POLICY_URL = 'https://github.com/MHughesDev/refab/blob/main/docs/privacy.md';

/** `Allowed macros: CLEAN_NOZZLE, PURGE_LINE`, or `none` (app-ui.md, "Per-printer settings (M2)"). */
export function allowedMacrosLine(value: unknown): string {
  const names = Array.isArray(value) ? value.filter((v): v is string => typeof v === 'string').map(v => v.toUpperCase()) : [];
  return `Allowed macros: ${names.length > 0 ? names.join(', ') : 'none'}. Change them in the Windows app.`;
}

/**
 * The printer's allowed Klipper macros (`safety.allowed_macros`, G-09): one
 * read-only line. The phone never edits them; only a person's click on the
 * Windows app's printer page does, and no agent can. Nothing shows until the
 * printer's settings are read.
 */
export function AllowedMacrosLine({ client, printerId }: { client: Pick<RefabClient, 'getPrinterSettings'>; printerId: string }): ReturnType<typeof h> | null {
  const { primitives: P } = usePlatform();
  const { styles } = useTheme();
  const [line, setLine] = useState<string | undefined>(undefined);
  useEffect(() => {
    let live = true;
    client.getPrinterSettings(printerId as never).then(
      doc => live && setLine(allowedMacrosLine(doc.resolved.safety.allowed_macros)),
      () => undefined,
    );
    return () => {
      live = false;
    };
  }, [client, printerId]);
  if (line === undefined) return null;
  return h(P.Text as never, { testID: `settings:${printerId}:macros`, style: styles.secondary }, line);
}

/** One printer's human-only settings: its profile form, approval mode, safety limits (with the allowed macros, read-only), and its access code if it is on the network. */
export function PrinterSettings({
  session,
  printer,
  network,
  client,
}: {
  session: RefabA2uiSession;
  printer: StripItem;
  network: boolean;
  /** For the read-only allowed macros line; without it the line is left out. */
  client?: Pick<RefabClient, 'getPrinterSettings'>;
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
    client ? h(AllowedMacrosLine, { client, printerId: id }) : null,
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
  away,
}: {
  client: RefabClient;
  session: RefabA2uiSession;
  printers: readonly StripItem[];
  networkPrinters: ReadonlySet<string>;
  /** Opens Settings → Assistant. */
  onAssistant: () => void;
  onLicences: () => void;
  /** W-09: `Away from home: …` for this phone (pairing/away.ts). */
  away?: string;
}): ReturnType<typeof h> {
  const { primitives: P, openUrl } = usePlatform();
  const { styles } = useTheme();
  return h(
    P.View as never,
    { testID: 'settings', style: { gap: SPACE.xxl } },
    h(LinkRow, { testID: 'settings:assistant', icon: 'chat', label: 'Assistant', detail: 'Model provider, key and limits', last: true, onPress: onAssistant }),
    // Agent access (W-10; ADR-0059): the app's own human-only card.
    h(AgentAccessCard, { client }),
    printers.map(p => h(PrinterSettings, { key: p.printerId, session, printer: p, network: networkPrinters.has(p.printerId), client })),
    printers.length === 0 ? h(P.Text as never, { testID: 'settings:no-printers', style: styles.secondary }, 'No printers yet.') : null,
    // The scan tier: what the PC's graphics allow, and the person's pin (photos-to-cad.md, "A pinned lower tier").
    h(P.View as never, { testID: 'settings:scan-tier', style: { gap: SPACE.m } }, h(GroupLabel, { text: 'Scans' }), h(LocalCardView, { session, card: { component: 'ComputeTierCard' } })),
    h(SlicerLine, { client }),
    away
      ? h(
          P.View as never,
          { testID: 'settings:away', style: { gap: SPACE.xs } },
          h(GroupLabel, { text: 'Away from home' }),
          h(P.Text as never, { testID: 'settings:away:line', style: styles.body }, away),
        )
      : null,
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
