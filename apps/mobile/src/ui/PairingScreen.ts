// The only screen an unpaired phone has (safety-policy.md "An unpaired
// client gets nothing"): scan the QR code the tray shows, name the phone,
// and pair. Nothing else is reachable until pairing succeeds.

import { useRef, useState } from 'react';
import type { PairedServer } from '../api/client.ts';
import { joinByQr } from '../pairing/join.ts';
import { PairingStore } from '../pairing/store.ts';
import { SPACE, useTheme } from '../theme/index.ts';
import { h, Notice, usePlatform } from './kit.ts';

export function PairingScreen({ onPaired, notice }: { onPaired: (server: PairedServer) => void; notice?: string }): ReturnType<typeof h> {
  const platform = usePlatform();
  const P = platform.primitives;
  const { styles } = useTheme();
  const [name, setName] = useState(platform.defaultPhoneName);
  const [phase, setPhase] = useState<{ kind: 'scan' } | { kind: 'pairing' } | { kind: 'failed'; message: string }>({ kind: 'scan' });
  const busy = useRef(false);

  const onScanned = (data: string): void => {
    if (busy.current) return;
    busy.current = true;
    setPhase({ kind: 'pairing' });
    joinByQr(data, name, { transport: platform.transport, store: new PairingStore(platform.storage), link: platform.link }).then(
      server => {
        busy.current = false;
        onPaired(server);
      },
      (e: unknown) => {
        busy.current = false;
        setPhase({ kind: 'failed', message: e instanceof Error ? e.message : 'Pairing failed. Try again.' });
      },
    );
  };

  return h(
    P.ScrollView as never,
    { testID: 'pairing', style: styles.page, contentContainerStyle: { padding: SPACE.xl, paddingTop: SPACE.xxl * 2, gap: SPACE.l } },
    h(P.Text as never, { style: styles.heading, role: 'header' }, 'Pair with your PC'),
    h(
      P.Text as never,
      { style: styles.body },
      'On the PC next to your printers, open the Refab tray. Under Phones, choose "Turn on phone access" if it is off, then scan the code it shows. Your phone must be on the same network as the PC.',
    ),
    notice ? h(Notice, { testID: 'pairing:notice', text: notice }) : null,
    h(P.Text as never, { style: styles.secondary }, 'Name this phone (the tray lists it by this name)'),
    h(P.TextInput as never, {
      testID: 'pairing:name',
      accessibilityLabel: 'Phone name',
      value: name,
      maxLength: 64,
      onChangeText: setName,
      style: styles.input,
    }),
    phase.kind === 'pairing'
      ? h(P.Text as never, { testID: 'pairing:busy', style: styles.body, accessibilityLiveRegion: 'polite' }, 'Pairing…')
      : h(platform.QrScanner, { testID: 'pairing:scanner', onScanned }),
    phase.kind === 'failed' ? h(Notice, { testID: 'pairing:error', text: phase.message, tone: 'error' }) : null,
  );
}
