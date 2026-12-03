// Human-only settings and secrets in plain UI (the menu's Settings, and a
// printer sheet's Settings for one printer), reachable even when the
// Assistant is down: each printer's approval mode and safety limits (the
// Refab SettingsCard), its access code for a network printer (SecureInput),
// and the model API key the Assistant uses. At the bottom, the link to the
// open-source licences. Taps go to the PC's API with the
// phone's credential; a typed secret lives only in the input's own state
// until it is sent, and never in the chat or any A2UI data model.

import { useState } from 'react';
import { userActivationFromPress } from '#a2ui';
import type { RefabA2uiSession } from '#a2ui';
import type { RefabClient } from '../api/client.ts';
import type { StripItem } from '../status/strip.ts';
import { Button, h, LinkRow, styles, usePlatform } from './kit.ts';
import { LocalCardView } from './local-cards.ts';

/** The model API key: a secure input whose value goes only to `PUT /v1/secrets/model-api-key`. */
export function ModelApiKeyInput({ client }: { client: RefabClient }): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const [value, setValue] = useState('');
  const [state, setState] = useState<{ phase: 'idle' | 'busy' | 'done' | 'failed'; text?: string }>({ phase: 'idle' });
  return h(
    P.View as never,
    { testID: 'api-key', style: styles.section },
    h(P.Text as never, { style: styles.strong, role: 'header' }, 'Model API key'),
    h(
      P.Text as never,
      { style: styles.detail },
      'Your own Anthropic API key. Stored encrypted on your PC and never shown again, not even to the Assistant.',
    ),
    h(P.TextInput as never, {
      testID: 'api-key:control',
      accessibilityLabel: 'Model API key',
      value,
      onChangeText: setValue,
      secureTextEntry: true,
      autoCorrect: false,
      autoCapitalize: 'none',
      autoComplete: 'off',
      importantForAutofill: 'no',
      style: styles.input,
    }),
    h(Button, {
      testID: 'api-key:save',
      label: 'Save key',
      tone: 'primary',
      disabled: value.trim().length === 0 || state.phase === 'busy',
      onPress: event => {
        try {
          userActivationFromPress(event);
        } catch {
          return;
        }
        const typed = value.trim();
        setValue('');
        setState({ phase: 'busy' });
        client.putSecret('model-api-key', typed).then(
          () => setState({ phase: 'done', text: 'Saved on your PC.' }),
          () => setState({ phase: 'failed', text: 'That did not go through. Try again.' }),
        );
      },
    }),
    state.text ? h(P.Text as never, { style: state.phase === 'failed' ? styles.error : styles.detail, accessibilityLiveRegion: 'polite' }, state.text) : null,
  );
}

/** One printer's human-only settings: approval mode, safety limits, and its access code if it is on the network. */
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
    { testID: `settings:${id}`, style: styles.section },
    h(P.Text as never, { style: styles.strong, role: 'header' }, printer.name),
    h(LocalCardView, { session, card: { component: 'SettingsCard', printerId: id, section: 'approval_mode' } }),
    h(LocalCardView, { session, card: { component: 'SettingsCard', printerId: id, section: 'safety_limits' } }),
    network ? h(LocalCardView, { session, card: { component: 'SecureInput', printerId: id, secret: 'access_code' } }) : null,
  );
}

/** The menu's Settings: the model API key, every printer's settings, and the licences link. */
export function SettingsBody({
  client,
  session,
  printers,
  networkPrinters,
  onLicences,
}: {
  client: RefabClient;
  session: RefabA2uiSession;
  printers: readonly StripItem[];
  networkPrinters: ReadonlySet<string>;
  onLicences: () => void;
}): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  return h(
    P.View as never,
    { testID: 'settings', style: { gap: 12 } },
    h(ModelApiKeyInput, { client }),
    printers.map(p => h(PrinterSettings, { key: p.printerId, session, printer: p, network: networkPrinters.has(p.printerId) })),
    printers.length === 0 ? h(P.Text as never, { testID: 'settings:no-printers', style: styles.detail }, 'No printers yet.') : null,
    h(
      P.Text as never,
      { style: styles.detail },
      'Pairing phones, agent grants and the "Allow auto-approve" tick are set only in the Refab tray on your PC.',
    ),
    h(LinkRow, { testID: 'settings:licences', label: 'Open-source licences', onPress: onLicences }),
  );
}
