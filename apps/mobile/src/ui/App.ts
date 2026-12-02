// The app: an unpaired phone shows only pairing; a paired phone shows the
// status strip, Stop and the kill switch, the person's manual controls
// (pause, resume, heat, home), the Assistant chat with its cards,
// the in-app events, and the human-only settings.

import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from 'react';
import { CertificateMismatchError, PC_UNREACHABLE_MESSAGE, PcUnreachableError, RefabApiError, RefabClient } from '../api/client.ts';
import type { PairedServer } from '../api/client.ts';
import { RefabHumanOnlyApi } from '../api/human-only.ts';
import { AppLink } from '../assistant/link.ts';
import { PairingStore } from '../pairing/store.ts';
import { loadFleet } from '../status/strip.ts';
import type { Fleet } from '../status/strip.ts';
import { Chat } from './Chat.ts';
import { loadControls, PrinterControls } from './Controls.ts';
import type { ControlTarget } from './Controls.ts';
import { Button, h, Notice, PlatformContext, styles, usePlatform } from './kit.ts';
import type { Platform } from './kit.ts';
import { NoticesScreen } from './Notices.ts';
import { PairingScreen } from './PairingScreen.ts';
import { SettingsScreen } from './Settings.ts';
import { SafetyControls, StatusStrip } from './StatusStrip.ts';

type Connection = 'ok' | 'unreachable' | 'certificate_mismatch';
type Screen = 'chat' | 'settings' | 'notices';

const CERT_TEXT =
  "Your PC answered with a different certificate from the one this phone paired with, so the app is not talking to it. If you reinstalled Refab on the PC, remove this phone in the tray and pair again.";

function Home({ server, onUnpaired }: { server: PairedServer; onUnpaired: () => void }): ReturnType<typeof h> {
  const platform = usePlatform();
  const P = platform.primitives;
  const client = useMemo(() => new RefabClient(platform.transport, server), [platform.transport, server]);
  const api = useMemo(() => new RefabHumanOnlyApi(client), [client]);
  const link = useMemo(() => new AppLink({ client, humanOnlyApi: api, openUrl: platform.openUrl }), [client, api, platform.openUrl]);
  const snapshot = useSyncExternalStore(
    l => link.subscribe(l),
    () => link.snapshot(),
    () => link.snapshot(),
  );
  const [fleet, setFleet] = useState<Fleet & { loaded: boolean }>({ items: [], networkPrinterIds: new Set(), loaded: false });
  const [controls, setControls] = useState<ControlTarget[]>([]);
  const [connection, setConnection] = useState<Connection>('ok');
  const [screen, setScreen] = useState<Screen>('chat');
  const unpaired = useRef(onUnpaired);
  unpaired.current = onUnpaired;

  useEffect(() => {
    link.connect();
    return () => link.dispose();
  }, [link]);

  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);
  // The manual controls follow the printers' and jobs' state; refreshed with
  // the strip, and again after each of their taps.
  const reloadControls = useCallback((): void => {
    loadControls(client).then(
      c => {
        if (mounted.current) setControls(c);
      },
      () => undefined,
    );
  }, [client]);

  useEffect(() => {
    let live = true;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const refresh = (): void => {
      reloadControls();
      loadFleet(client, Math.floor(platform.now() / 1000)).then(
        f => {
          if (!live) return;
          setFleet({ ...f, loaded: true });
          setConnection('ok');
        },
        (e: unknown) => {
          if (!live) return;
          if (e instanceof RefabApiError && e.unpaired) {
            unpaired.current();
            return;
          }
          if (e instanceof CertificateMismatchError) setConnection('certificate_mismatch');
          else if (e instanceof PcUnreachableError) setConnection('unreachable');
        },
      );
      if (platform.refreshMs !== 0) timer = setTimeout(refresh, platform.refreshMs ?? 5000);
    };
    refresh();
    return () => {
      live = false;
      if (timer !== undefined) clearTimeout(timer);
    };
  }, [client, platform, reloadControls]);

  const unreachable = connection === 'unreachable' || snapshot.link === 'unreachable';
  const mismatch = connection === 'certificate_mismatch' || snapshot.link === 'certificate_mismatch';
  const tab = (id: Screen, label: string): ReturnType<typeof h> =>
    h(Button, { key: id, testID: `tab:${id}`, label, tone: screen === id ? 'primary' : 'secondary', onPress: () => setScreen(id) });

  return h(
    P.View as never,
    { testID: 'home', style: styles.page },
    h(P.View as never, { style: styles.row }, tab('chat', 'Assistant'), tab('settings', 'Settings'), tab('notices', 'Notices')),
    mismatch
      ? h(Notice, { testID: 'connection', text: CERT_TEXT, tone: 'error' })
      : unreachable
        ? h(Notice, { testID: 'connection', text: PC_UNREACHABLE_MESSAGE, tone: 'error' })
        : null,
    h(StatusStrip, { items: fleet.items, loaded: fleet.loaded }),
    h(SafetyControls, { gate: link.session.humanOnly, printers: fleet.items.map(i => ({ printerId: i.printerId, name: i.name })) }),
    h(PrinterControls, { client, targets: controls, onChanged: reloadControls }),
    screen === 'chat'
      ? h(Chat, { link, snapshot, client })
      : screen === 'settings'
        ? h(SettingsScreen, { client, session: link.session, printers: fleet.items, networkPrinters: fleet.networkPrinterIds })
        : h(NoticesScreen, null),
  );
}

type AppState = { phase: 'loading' } | { phase: 'unpaired'; notice?: string } | { phase: 'paired'; server: PairedServer };

function Root(): ReturnType<typeof h> {
  const platform = usePlatform();
  const P = platform.primitives;
  const store = useMemo(() => new PairingStore(platform.storage), [platform.storage]);
  const [state, setState] = useState<AppState>({ phase: 'loading' });

  useEffect(() => {
    let live = true;
    store.load().then(
      server => live && setState(server ? { phase: 'paired', server } : { phase: 'unpaired' }),
      () => live && setState({ phase: 'unpaired' }),
    );
    return () => {
      live = false;
    };
  }, [store]);

  if (state.phase === 'loading') return h(P.View as never, { testID: 'loading', style: styles.page });
  if (state.phase === 'unpaired') {
    return h(PairingScreen, { notice: state.notice, onPaired: server => setState({ phase: 'paired', server }) });
  }
  return h(Home, {
    key: `${state.server.host}:${state.server.port}:${state.server.phoneId}`,
    server: state.server,
    onUnpaired: () => {
      void store.forget().catch(() => undefined);
      setState({ phase: 'unpaired', notice: 'This phone is no longer paired with your PC (it was removed in the tray). Pair it again to continue.' });
    },
  });
}

export function App({ platform }: { platform: Platform }): ReturnType<typeof h> {
  return h(PlatformContext.Provider, { value: platform }, h(Root, null));
}
