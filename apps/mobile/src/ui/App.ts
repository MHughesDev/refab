// The app: an unpaired phone shows only pairing; a paired phone shows the
// chat inside a thin frame (ADR-0029, docs/specs/app-ui.md): a one-line
// header (menu, printer chips, Stop) on every screen, the Assistant chat
// with the approvals banner above its composer, and the sheets and menu
// screens the header opens (Stop, a printer, Printers, Jobs, Settings).
// The frame reads everything from the API, never from the app socket or the
// model, and none of its taps go to the Assistant.

import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from 'react';
import { CertificateMismatchError, PC_UNREACHABLE_MESSAGE, PcUnreachableError, RefabApiError, RefabClient } from '../api/client.ts';
import type { PairedServer } from '../api/client.ts';
import { RefabHumanOnlyApi } from '../api/human-only.ts';
import { AppLink } from '../assistant/link.ts';
import { PairingStore } from '../pairing/store.ts';
import { approvalsWaiting, bannerText, loadFrame } from '../status/frame.ts';
import type { FrameData } from '../status/frame.ts';
import { AddPrinterScreen } from './AddPrinter.ts';
import { Chat } from './Chat.ts';
import { controlTargets } from './Controls.ts';
import { Header } from './Header.ts';
import { h, Notice, PlatformContext, Sheet, styles, usePlatform } from './kit.ts';
import type { Platform } from './kit.ts';
import { LocalCardView } from './local-cards.ts';
import { JobsBody } from './Jobs.ts';
import { MenuBody, PrintersBody } from './Menu.ts';
import { NoticesScreen } from './Notices.ts';
import { PairingScreen } from './PairingScreen.ts';
import { askAbout, PrinterSheetBody } from './PrinterSheet.ts';
import { StopSheetBody } from './Safety.ts';
import { PrinterSettings, SettingsBody } from './Settings.ts';

type Connection = 'ok' | 'unreachable' | 'certificate_mismatch';

/** What fills the screen under the header; the chat when nothing is open. */
type View =
  | { kind: 'menu' }
  | { kind: 'printers' }
  | { kind: 'jobs' }
  | { kind: 'settings' }
  | { kind: 'notices' }
  | { kind: 'add-printer' }
  | { kind: 'printer'; printerId: string }
  | { kind: 'printer-settings'; printerId: string }
  | { kind: 'stop' }
  | { kind: 'approvals' };

const CERT_TEXT =
  "Your PC answered with a different certificate from the one this phone paired with, so the app is not talking to it. If you reinstalled Refab on the PC, remove this phone in the tray and pair again.";

const EMPTY_FRAME: FrameData & { loaded: boolean } = { printers: [], items: [], networkPrinterIds: new Set(), jobs: null, killSwitch: null, loaded: false };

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
  const [frame, setFrame] = useState<FrameData & { loaded: boolean }>(EMPTY_FRAME);
  const [tick, setTick] = useState(0);
  const [connection, setConnection] = useState<Connection>('ok');
  const [stack, setStack] = useState<View[]>([]);
  const [draft, setDraft] = useState('');
  const unpaired = useRef(onUnpaired);
  unpaired.current = onUnpaired;
  const gate = link.session.humanOnly;
  const nowS = Math.floor(platform.now() / 1000);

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

  // One read of everything the frame shows: on a timer, and after each of its taps.
  const reload = useCallback((): void => {
    loadFrame(client, Math.floor(platform.now() / 1000)).then(
      f => {
        if (!mounted.current) return;
        // A read that fails leaves the part it feeds as it was (app-ui.md).
        setFrame(prev => ({ ...f, jobs: f.jobs ?? prev.jobs, killSwitch: f.killSwitch ?? prev.killSwitch, loaded: true }));
        setTick(t => t + 1);
        setConnection('ok');
      },
      (e: unknown) => {
        if (!mounted.current) return;
        if (e instanceof RefabApiError && e.unpaired) {
          unpaired.current();
          return;
        }
        if (e instanceof CertificateMismatchError) setConnection('certificate_mismatch');
        else if (e instanceof PcUnreachableError) setConnection('unreachable');
      },
    );
  }, [client, platform]);

  useEffect(() => {
    let timer: ReturnType<typeof setTimeout> | undefined;
    let live = true;
    const tickOnce = (): void => {
      if (!live) return;
      reload();
      if (platform.refreshMs !== 0) timer = setTimeout(tickOnce, platform.refreshMs ?? 5000);
    };
    tickOnce();
    return () => {
      live = false;
      if (timer !== undefined) clearTimeout(timer);
    };
  }, [platform, reload]);

  const push = (view: View): void => setStack(s => [...s, view]);
  const back = (): void => setStack(s => s.slice(0, -1));
  const home = (): void => setStack([]);
  const top = stack.at(-1);

  const unreachable = connection === 'unreachable' || snapshot.link === 'unreachable';
  const mismatch = connection === 'certificate_mismatch' || snapshot.link === 'certificate_mismatch';
  const killSwitchOn = frame.killSwitch?.engaged === true;
  const waiting = approvalsWaiting(frame.jobs);
  const banner = bannerText(waiting);
  const itemOf = (printerId: string) => frame.items.find(i => i.printerId === printerId);

  let content: ReturnType<typeof h>;
  if (!top) {
    content = h(Chat, {
      link,
      snapshot,
      client,
      draft,
      setDraft,
      onEnterApiKey: () => push({ kind: 'settings' }),
      banner: banner
        ? h(
            P.Pressable as never,
            { testID: 'approvals-banner', role: 'button', accessibilityLabel: banner, style: styles.notice, onPress: () => push({ kind: 'approvals' }) },
            h(P.Text as never, { style: styles.strong }, banner),
          )
        : null,
    });
  } else if (top.kind === 'menu') {
    content = h(Sheet, { testID: 'sheet:menu', title: 'Menu', onBack: back }, h(MenuBody, { gate, client, killSwitchOn, onOpen: entry => push({ kind: entry }), onChanged: reload }));
  } else if (top.kind === 'printers') {
    content = h(
      Sheet,
      { testID: 'sheet:printers', title: 'Printers', onBack: back },
      h(PrintersBody, { printers: frame.items, onPrinter: printerId => push({ kind: 'printer', printerId }), onAdd: () => push({ kind: 'add-printer' }) }),
    );
  } else if (top.kind === 'jobs') {
    content = h(Sheet, { testID: 'sheet:jobs', title: 'Jobs', onBack: back }, h(JobsBody, { client, session: link.session, tick, nowS }));
  } else if (top.kind === 'settings') {
    content = h(
      Sheet,
      { testID: 'sheet:settings', title: 'Settings', onBack: back },
      h(SettingsBody, {
        client,
        session: link.session,
        printers: frame.items,
        networkPrinters: frame.networkPrinterIds,
        onLicences: () => push({ kind: 'notices' }),
      }),
    );
  } else if (top.kind === 'notices') {
    content = h(NoticesScreen, { onBack: back });
  } else if (top.kind === 'add-printer') {
    content = h(AddPrinterScreen, {
      client,
      onClose: () => {
        back();
        reload();
      },
      limitsCard: (printerId: string) => h(LocalCardView, { session: link.session, card: { component: 'SettingsCard', printerId, section: 'safety_limits' } }),
    });
  } else if (top.kind === 'stop') {
    content = h(Sheet, { testID: 'sheet:stop', title: 'Stop', onBack: back }, h(StopSheetBody, { gate, client, printers: frame.items, onDone: reload }));
  } else if (top.kind === 'approvals') {
    content = h(
      Sheet,
      { testID: 'sheet:approvals', title: 'Approvals', onBack: back },
      waiting.length > 0
        ? waiting.map(w =>
            h(
              P.View as never,
              { key: w.approvalRequestId, testID: `approvals:${w.approvalRequestId}`, style: styles.section },
              h(LocalCardView, { session: link.session, card: { component: 'ApprovalCard', approvalRequestId: w.approvalRequestId } }),
            ),
          )
        : h(P.Text as never, { testID: 'approvals:none', style: styles.detail }, 'Nothing is waiting for you.'),
    );
  } else {
    const item = itemOf(top.printerId);
    const title = item?.name ?? 'Printer';
    if (!item) {
      content = h(Sheet, { testID: `sheet:${top.kind}`, title, onBack: back }, h(P.Text as never, { style: styles.detail }, 'This printer is no longer on your PC.'));
    } else if (top.kind === 'printer-settings') {
      content = h(
        Sheet,
        { testID: 'sheet:printer-settings', title: `${item.name} settings`, onBack: back },
        h(PrinterSettings, { session: link.session, printer: item, network: frame.networkPrinterIds.has(item.printerId) }),
      );
    } else {
      const target = controlTargets(frame.printers, frame.jobs ?? []).find(t => t.printerId === item.printerId);
      content = h(
        Sheet,
        { testID: 'sheet:printer', title: item.name, onBack: back },
        h(PrinterSheetBody, {
          gate,
          client,
          session: link.session,
          item,
          target,
          tick,
          nowS,
          onChanged: reload,
          onSettings: () => push({ kind: 'printer-settings', printerId: item.printerId }),
          onAsk: () => {
            setDraft(askAbout(item.name));
            home();
          },
        }),
      );
    }
  }

  return h(
    P.View as never,
    { testID: 'home', style: styles.page },
    h(Header, {
      gate,
      printers: frame.items,
      loaded: frame.loaded,
      killSwitchOn,
      onMenu: () => setStack(s => (s.at(-1)?.kind === 'menu' ? s.slice(0, -1) : [{ kind: 'menu' }])),
      onPrinter: printerId => setStack([{ kind: 'printer', printerId }]),
      onAddPrinter: () => setStack([{ kind: 'add-printer' }]),
      onStopSheet: () => setStack([{ kind: 'stop' }]),
      onChanged: reload,
    }),
    mismatch
      ? h(Notice, { testID: 'connection', text: CERT_TEXT, tone: 'error' })
      : unreachable
        ? h(Notice, { testID: 'connection', text: PC_UNREACHABLE_MESSAGE, tone: 'error' })
        : null,
    content,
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
