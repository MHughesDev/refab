// Human-only settings and secrets in plain UI, reachable even when the
// Assistant is down: each printer's approval mode and safety limits (the
// Refab SettingsCard), its access code for a network printer (SecureInput),
// and the model API key the Assistant uses. Taps go to the PC's API with the
// phone's credential; a typed secret lives only in the input's own state
// until it is sent, and never in the chat or any A2UI data model.

import { useState } from 'react';
import { BASIC_CATALOG_ID, REFAB_CATALOG_ID, RefabSurfaceView, userActivationFromPress } from '#a2ui';
import type { RefabA2uiSession } from '#a2ui';
import type { RefabClient } from '../api/client.ts';
import type { StripItem } from '../status/strip.ts';
import { AddPrinterScreen } from './AddPrinter.ts';
import { Button, h, styles, usePlatform } from './kit.ts';

/** Places a human-only card by ID in a local surface (the app's, not the agent's). */
function localCard(session: RefabA2uiSession, surfaceId: string, component: Record<string, string>): string {
  if (!session.getSurface(surfaceId)) {
    session.receive({
      version: '1.0',
      createSurface: {
        surfaceId,
        catalogId: BASIC_CATALOG_ID,
        components: [{ id: 'root', '@catalogId': REFAB_CATALOG_ID, ...component }],
      },
    });
  }
  return surfaceId;
}

/** The model API key: a secure input whose value goes only to `PUT /v1/secrets/model-api-key`. */
export function ModelApiKeyInput({ client }: { client: RefabClient }): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const [value, setValue] = useState('');
  const [state, setState] = useState<{ phase: 'idle' | 'busy' | 'done' | 'failed'; text?: string }>({ phase: 'idle' });
  return h(
    P.View as never,
    { testID: 'api-key', style: styles.card },
    h(P.Text as never, { style: styles.heading, role: 'header' }, 'Model API key'),
    h(
      P.Text as never,
      { style: styles.detail },
      'The Refab Assistant uses your own Anthropic API key. It is stored encrypted on your PC and never shown again, not even to the Assistant.',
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

export function SettingsScreen({
  client,
  session,
  printers,
  networkPrinters,
}: {
  client: RefabClient;
  session: RefabA2uiSession;
  printers: readonly StripItem[];
  networkPrinters: ReadonlySet<string>;
}): ReturnType<typeof h> {
  const platform = usePlatform();
  const P = platform.primitives;
  const surface = (surfaceId: string): ReturnType<typeof h> =>
    h(RefabSurfaceView as never, { key: surfaceId, session, surfaceId, primitives: P, openUrl: platform.openUrl });
  const [adding, setAdding] = useState(false);
  if (adding) {
    return h(AddPrinterScreen, {
      client,
      onClose: () => setAdding(false),
      limitsCard: (printerId: string) =>
        surface(localCard(session, `local:settings:${printerId}:safety_limits`, { id: 'root', component: 'SettingsCard', printerId, section: 'safety_limits' })),
    });
  }
  return h(
    P.ScrollView as never,
    { testID: 'settings', contentContainerStyle: { gap: 12 } },
    h(ModelApiKeyInput, { client }),
    printers.map(p =>
      h(
        P.View as never,
        { key: p.printerId, testID: `settings:${p.printerId}`, style: { gap: 8 } },
        h(P.Text as never, { style: styles.heading, role: 'header' }, p.name),
        surface(localCard(session, `local:settings:${p.printerId}:approval_mode`, { id: 'root', component: 'SettingsCard', printerId: p.printerId, section: 'approval_mode' })),
        surface(localCard(session, `local:settings:${p.printerId}:safety_limits`, { id: 'root', component: 'SettingsCard', printerId: p.printerId, section: 'safety_limits' })),
        networkPrinters.has(p.printerId)
          ? surface(localCard(session, `local:secret:${p.printerId}`, { id: 'root', component: 'SecureInput', printerId: p.printerId, secret: 'access_code' }))
          : null,
      ),
    ),
    printers.length === 0 ? h(P.Text as never, { testID: 'settings:no-printers', style: styles.body }, 'No printers yet.') : null,
    h(Button, { testID: 'settings:add-printer', label: 'Add printer', tone: printers.length === 0 ? 'primary' : 'secondary', onPress: () => setAdding(true) }),
    h(
      P.Text as never,
      { style: styles.detail },
      'Pairing phones, agent grants and the "Allow auto-approve" tick are set only in the Refab tray on your PC.',
    ),
  );
}
