// The app: an unpaired phone shows only pairing; a paired phone shows the
// chat inside a thin frame (ADR-0029, docs/specs/app-ui.md): a one-line
// header (menu, printer chips, Stop) on every screen, the Assistant chat
// with the oldest waiting approval card pinned above its composer, and the
// screens the header opens (a printer's page, the menu, Printers, Jobs,
// Projects and a project's page, Settings, Settings → Assistant) and the Stop sheet. Colours come from the theme for the phone's
// light or dark setting; Android's Back goes back one screen.
// The frame reads everything from the API, never from the app socket or the
// model, and none of its taps go to the Assistant.

import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from 'react';
import { CertificateMismatchError, PC_UNREACHABLE_MESSAGE, PcUnreachableError, RefabApiError, RefabClient } from '../api/client.ts';
import type { PairedServer } from '../api/client.ts';
import { RefabHumanOnlyApi } from '../api/human-only.ts';
import { createProjectKit, RefabComputeApi } from '../api/project-kit.ts';
import { createDesignKit } from '../capture/index.ts';
import { AppLink } from '../assistant/link.ts';
import { AwayFromHomeContext } from '#a2ui';
import { LINK_UNREACHABLE_MESSAGE, REMOTE_LABEL } from '../link/native.ts';
import { PathChooser, routedDownloader, routedTransport } from '../link/path.ts';
import type { PathState } from '../link/path.ts';
import { PairingStore } from '../pairing/store.ts';
import { approvalsWaiting, chipOf, loadFrame, printersNeedingYou, suggestions } from '../status/frame.ts';
import type { FrameData } from '../status/frame.ts';
import { AddPrinterScreen } from './AddPrinter.ts';
import { AssistantSettingsScreen } from './AssistantSettings.ts';
import { Chat } from './Chat.ts';
import { controlTargets } from './Controls.ts';
import { Header } from './Header.ts';
import { schemeOf, SPACE, ThemeContext, themeFor, useTheme } from '../theme/index.ts';
import { BottomSheet, Button, h, Notice, PlatformContext, Screen, setActiveTheme, usePlatform } from './kit.ts';
import type { Platform } from './kit.ts';
import { LocalCardView } from './local-cards.ts';
import { LogbookBody } from './Logbook.ts';
import { JobsBody } from './Jobs.ts';
import { AddPrinterButton, MenuBody, PrintersBody } from './Menu.ts';
import { NoticesScreen } from './Notices.ts';
import { PairingScreen } from './PairingScreen.ts';
import { askAboutProject } from './project-words.ts';
import { ProjectBody, ProjectsBody } from './Projects.ts';
import { askAbout, PrinterPage } from './PrinterPage.ts';
import { StopSheetBody } from './Safety.ts';
import { PrinterSettings, SettingsBody } from './Settings.ts';
import { AWAY_FROM_HOME_CHAT_LINE, awayFromHomeLine } from '../pairing/away.ts';
import { InsetsContext, useSystemBarInsets } from './system-bars.ts';

type Connection = 'ok' | 'unreachable' | 'certificate_mismatch';

/** What fills the screen under the header; the chat when nothing is open. */
type View =
  | { kind: 'menu' }
  | { kind: 'printers' }
  | { kind: 'jobs' }
  | { kind: 'projects' }
  | { kind: 'project'; projectId: string; name: string }
  | { kind: 'settings' }
  | { kind: 'assistant-settings' }
  | { kind: 'notices' }
  | { kind: 'add-printer' }
  | { kind: 'printer'; printerId: string }
  | { kind: 'printer-settings'; printerId: string }
  | { kind: 'printer-profile'; printerId: string }
  | { kind: 'logbook'; printerId: string }
  | { kind: 'proposal'; printerId: string; proposalId: string }
  | { kind: 'stop' };

const CERT_TEXT =
  "Your PC answered with a different certificate from the one this phone paired with, so the app is not talking to it. If you reinstalled Refab on the PC, remove this phone in the tray and pair again.";

const EMPTY_FRAME: FrameData & { loaded: boolean } = { printers: [], items: [], networkPrinterIds: new Set(), jobs: null, killSwitch: null, settings: new Map(), loaded: false };

function Home({ server, onUnpaired }: { server: PairedServer; onUnpaired: () => void }): ReturnType<typeof h> {
  const platform = usePlatform();
  const P = platform.primitives;
  const { styles } = useTheme();
  // The path to the PC (remote-link.md, "Which path"): with link keys and the
  // module, the local address first, else the remote link; without them, the
  // local network only, exactly as before.
  const routing = useMemo(() => {
    if (!server.link || !platform.link) return undefined;
    const chooser = new PathChooser({ transport: platform.transport, server, link: { native: platform.link, keys: server.link } });
    return {
      chooser,
      transport: routedTransport(platform.transport, chooser),
      downloader: platform.downloader ? routedDownloader(platform.downloader, chooser) : undefined,
    };
  }, [platform, server]);
  const transport = routing?.transport ?? platform.transport;
  const downloader = routing?.downloader ?? platform.downloader;
  const pathState = useSyncExternalStore<PathState>(
    l => (routing ? routing.chooser.subscribe(l) : () => undefined),
    () => routing?.chooser.state() ?? 'local',
    () => routing?.chooser.state() ?? 'local',
  );
  const client = useMemo(() => new RefabClient(transport, server), [transport, server]);
  // Settings → Assistant from the Assistant's settings card (M1-32): the
  // stack's push is set below, so the card goes through a ref.
  const openAssistantSettings = useRef<() => void>(() => undefined);
  const api = useMemo(() => new RefabHumanOnlyApi(client, undefined, () => openAssistantSettings.current()), [client]);
  // The cards' kits (P1-11, P1-17): designs need the pinned downloads; projects
  // and the scan tier read over the same client, and a project change makes the
  // frame read again (the page's title, the list).
  const projectsChanged = useRef<() => void>(() => undefined);
  const design = useMemo(
    () => (downloader ? createDesignKit({ transport, downloader, paired: server, device: platform.captureDevice }) : undefined),
    [platform, server, transport, downloader],
  );
  const projects = useMemo(
    () => createProjectKit({ client, downloader, share: platform.share, now: platform.now, onChanged: () => projectsChanged.current() }),
    [client, platform, downloader],
  );
  const compute = useMemo(() => ({ api: new RefabComputeApi(client) }), [client]);
  const link = useMemo(
    () => new AppLink({ client, humanOnlyApi: api, openUrl: platform.openUrl, design, projects, compute }),
    [client, api, platform.openUrl, design, projects, compute],
  );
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
  const reload = useCallback((): Promise<void> => {
    return loadFrame(client, Math.floor(platform.now() / 1000)).then(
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

  // The phone's network changed while the link runs: choose the path again
  // (home Wi-Fi first) and read the frame. Leaving Home stops the link.
  const reloadRef = useRef(reload);
  reloadRef.current = reload;
  useEffect(() => {
    if (!routing || !platform.link) return undefined;
    const sub = platform.link.addListener('onNetworkChanged', () => {
      routing.chooser.networkChanged();
      void reloadRef.current();
    });
    return () => {
      sub.remove();
      routing.chooser.dispose();
    };
  }, [routing, platform.link]);

  projectsChanged.current = () => void reload();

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
  openAssistantSettings.current = () => push({ kind: 'assistant-settings' });
  const back = (): void => setStack(s => s.slice(0, -1));
  const home = (): void => setStack([]);
  const top = stack.at(-1);

  // Android's Back goes back one screen, then leaves the app from the chat.
  const depth = useRef(0);
  depth.current = stack.length;
  useEffect(() => {
    const sub = P.backHandler?.addEventListener('hardwareBackPress', () => {
      if (depth.current === 0) return false;
      setStack(s => s.slice(0, -1));
      return true;
    });
    return () => sub?.remove();
  }, [P]);

  const unreachable = connection === 'unreachable' || snapshot.link === 'unreachable';
  const mismatch = connection === 'certificate_mismatch' || snapshot.link === 'certificate_mismatch';
  const killSwitchOn = frame.killSwitch?.engaged === true;
  const waiting = approvalsWaiting(frame.jobs);
  const needsYou = printersNeedingYou(frame.jobs);
  const chips = frame.items.map(i => ({ printerId: i.printerId, name: i.name, progressPct: i.progressPct, ...chipOf(i, needsYou) }));
  const itemOf = (printerId: string) => frame.items.find(i => i.printerId === printerId);

  let content: ReturnType<typeof h>;
  if (!top || top.kind === 'stop') {
    content = h(Chat, {
      link,
      snapshot,
      client,
      draft,
      setDraft,
      onAssistantSettings: () => push({ kind: 'assistant-settings' }),
      awayLine: server.awayFromHome === true && server.link ? AWAY_FROM_HOME_CHAT_LINE : undefined,
      openUrl: platform.openUrl,
      suggestions: suggestions(frame.items, frame.jobs),
      // The oldest print waiting for this person, pinned above the composer while one waits.
      pinned:
        waiting.length > 0
          ? h(
              P.View as never,
              { style: { gap: SPACE.s } },
              h(LocalCardView, { key: waiting[0].approvalRequestId, session: link.session, card: { component: 'ApprovalCard', approvalRequestId: waiting[0].approvalRequestId } }),
              waiting.length > 1
                ? h(Button, { testID: 'approval-pin:more', label: `+${waiting.length - 1} more waiting`, tone: 'secondary', compact: true, onPress: () => setStack([{ kind: 'jobs' }]) })
                : null,
            )
          : null,
    });
  } else if (top.kind === 'menu') {
    content = h(
      Screen,
      { testID: 'screen:menu', title: 'Refab', onBack: back },
      h(MenuBody, { gate, client, items: frame.items, jobs: frame.jobs, killSwitchOn, onOpen: entry => push({ kind: entry }), onChanged: reload }),
    );
  } else if (top.kind === 'printers') {
    content = h(
      Screen,
      { testID: 'screen:printers', title: 'Printers', onBack: back, footer: h(AddPrinterButton, { onAdd: () => push({ kind: 'add-printer' }) }) },
      h(PrintersBody, { printers: frame.items, needsYou, nowS, onPrinter: printerId => push({ kind: 'printer', printerId }) }),
    );
  } else if (top.kind === 'jobs') {
    content = h(Screen, { testID: 'screen:jobs', title: 'Jobs', onBack: back }, h(JobsBody, { client, session: link.session, tick, nowS }));
  } else if (top.kind === 'projects') {
    content = h(
      Screen,
      { testID: 'screen:projects', title: 'Projects', onBack: back },
      h(ProjectsBody, { client, tick, nowS, onProject: p => push({ kind: 'project', projectId: p.project_id, name: p.name }) }),
    );
  } else if (top.kind === 'project') {
    const { projectId, name } = top;
    content = h(
      Screen,
      { testID: 'screen:project', title: name, onBack: back },
      h(ProjectBody, {
        client,
        session: link.session,
        pictures: projects.api.canReadPictures ? (fileId: string) => projects.api.pictureUri(fileId) : undefined,
        projectId,
        tick,
        nowS,
        // A rename elsewhere shows in the title on the next read.
        onLoaded: p => {
          if (p.name !== name) setStack(st => st.map(v => (v.kind === 'project' && v.projectId === projectId ? { ...v, name: p.name } : v)));
        },
        onAsk: p => {
          setDraft(askAboutProject(p.name));
          home();
        },
      }),
    );
  } else if (top.kind === 'settings') {
    content = h(
      Screen,
      { testID: 'screen:settings', title: 'Settings', onBack: back },
      h(SettingsBody, {
        client,
        session: link.session,
        printers: frame.items,
        networkPrinters: frame.networkPrinterIds,
        onAssistant: () => push({ kind: 'assistant-settings' }),
        onLicences: () => push({ kind: 'notices' }),
        away: awayFromHomeLine(server),
      }),
    );
  } else if (top.kind === 'assistant-settings') {
    // Settings → Assistant (ADR-0038): the person's own screen, never the Assistant's.
    content = h(AssistantSettingsScreen, { client, onBack: back });
  } else if (top.kind === 'notices') {
    content = h(NoticesScreen, { onBack: back });
  } else if (top.kind === 'add-printer') {
    content = h(AddPrinterScreen, {
      client,
      onClose: () => {
        back();
        void reload();
      },
      // Step 2 done: the printer page opens next, once the frame knows the new printer.
      onDone: (printerId: string) => {
        void reload().then(() => setStack(s => [...s.filter(v => v.kind !== 'add-printer'), { kind: 'printer', printerId }]));
      },
      profileForm: (printerId: string) => h(LocalCardView, { session: link.session, card: { component: 'SettingsCard', printerId, section: 'machine_profile' } }),
    });
  } else {
    const item = itemOf(top.printerId);
    const title = item?.name ?? 'Printer';
    if (!item) {
      content = h(Screen, { testID: `screen:${top.kind}`, title, onBack: back }, h(P.Text as never, { style: styles.muted }, 'This printer is no longer on your PC.'));
    } else if (top.kind === 'printer-profile') {
      // The printer profile form, the same SettingsCard section as in its settings and in the chat.
      content = h(
        Screen,
        { testID: 'screen:printer-profile', title: 'This printer', onBack: back },
        h(LocalCardView, { session: link.session, card: { component: 'SettingsCard', printerId: item.printerId, section: 'machine_profile' } }),
      );
    } else if (top.kind === 'logbook') {
      content = h(Screen, { testID: 'screen:logbook', title: `${item.name} logbook`, onBack: back }, h(LogbookBody, { client, printerId: item.printerId, tick, nowS, onChanged: reload }));
    } else if (top.kind === 'proposal') {
      // A suggested change: the SettingsCard proposal view, by its ID, saved only by the person's tap.
      content = h(
        Screen,
        { testID: 'screen:proposal', title: 'Suggested change', onBack: back },
        h(LocalCardView, { session: link.session, card: { component: 'SettingsCard', section: 'proposal', proposalId: top.proposalId, printerId: item.printerId } }),
      );
    } else if (top.kind === 'printer-settings') {
      content = h(
        Screen,
        { testID: 'screen:printer-settings', title: `${item.name} settings`, onBack: back },
        h(PrinterSettings, { session: link.session, printer: item, network: frame.networkPrinterIds.has(item.printerId), client }),
      );
    } else {
      const target = controlTargets(frame.printers, frame.jobs ?? []).find(t => t.printerId === item.printerId);
      content = h(PrinterPage, {
        gate,
        client,
        session: link.session,
        item,
        chip: chips.find(c => c.printerId === item.printerId) ?? { printerId: item.printerId, name: item.name, word: item.word, mark: item.mark },
        printer: frame.printers.find(p => p.printer_id === item.printerId),
        target,
        tick,
        nowS,
        onBack: back,
        onChanged: reload,
        onSettings: () => push({ kind: 'printer-settings', printerId: item.printerId }),
        onProfile: () => push({ kind: 'printer-profile', printerId: item.printerId }),
        onProposal: proposalId => push({ kind: 'proposal', printerId: item.printerId, proposalId }),
        onLogbook: () => push({ kind: 'logbook', printerId: item.printerId }),
        settings: frame.settings.get(item.printerId),
        onAsk: () => {
          setDraft(askAbout(item.name));
          home();
        },
      });
    }
  }

  // Over the link, every bed-clear confirmation says the person is away (remote-link.md, "Away from the printer").
  return h(
    AwayFromHomeContext.Provider,
    { value: pathState === 'remote' },
    h(
    P.View as never,
    { testID: 'home', style: styles.page },
    h(Header, {
      gate,
      printers: frame.items,
      chips,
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
        ? h(Notice, { testID: 'connection', text: pathState === 'link_unreachable' ? LINK_UNREACHABLE_MESSAGE : PC_UNREACHABLE_MESSAGE, tone: 'error' })
        : pathState === 'remote'
          ? h(P.Text as never, { testID: 'connection:remote', style: styles.label, accessibilityLiveRegion: 'polite' }, REMOTE_LABEL)
          : null,
    content,
    // The Stop sheet slides up over the chat.
    top?.kind === 'stop'
      ? h(BottomSheet, { testID: 'stop', title: 'Stop', onClose: back }, h(StopSheetBody, { gate, client, printers: frame.items, onDone: reload }))
      : null,
    ),
  );
}

type AppState = { phase: 'loading' } | { phase: 'unpaired'; notice?: string } | { phase: 'paired'; server: PairedServer };

function Root(): ReturnType<typeof h> {
  const platform = usePlatform();
  const P = platform.primitives;
  const { styles } = useTheme();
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

/** The theme for the phone's light or dark setting, for every screen under it. */
function Themed(): ReturnType<typeof h> {
  const { primitives: P, systemBars } = usePlatform();
  const theme = themeFor(schemeOf(P.useColorScheme?.()));
  setActiveTheme(theme);
  // Every screen inside Android's status and navigation bars (app-ui.md, "Look").
  const insets = useSystemBarInsets(systemBars);
  return h(
    ThemeContext.Provider,
    { value: theme },
    h(
      InsetsContext.Provider,
      { value: insets },
      h(
      P.View as never,
      {
        testID: 'system-bars',
        style: {
          flex: 1,
          backgroundColor: theme.color.background,
          paddingTop: insets.top,
          paddingBottom: insets.bottom,
          paddingLeft: insets.left,
          paddingRight: insets.right,
        },
      },
      h(Root, null),
      ),
    ),
  );
}

export function App({ platform }: { platform: Platform }): ReturnType<typeof h> {
  return h(PlatformContext.Provider, { value: platform }, h(Themed, null));
}
