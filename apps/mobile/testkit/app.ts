// Mounts the whole app against the fake PC.

import { App } from '../src/ui/App.ts';
import type { PickedFile, Platform, QrScannerProps } from '../src/ui/kit.ts';
import type { SystemBarsNative } from '../src/ui/system-bars.ts';
import { h } from '../src/ui/kit.ts';
import { PairingStore } from '../src/pairing/store.ts';
import type { PinnedTransport } from '../src/api/transport.ts';
import type { RemoteLinkNative } from '../src/link/native.ts';
import { CREDENTIAL, FakePc, MemoryStorage, NOW_S, PC_FINGERPRINT, PHONE_ID } from './fake-pc.ts';
import { createElement, flush, mount, TEST_PRIMITIVES } from './render.ts';
import type { Mounted } from './render.ts';

/** Stands in for the camera: tests fire `onScanned` on it. */
function FakeScanner({ onScanned, testID }: QrScannerProps): ReturnType<typeof h> {
  return h('View' as never, { testID, onScanned });
}

export interface TestApp {
  view: Mounted;
  pc: FakePc;
  storage: MemoryStorage;
  picked: PickedFile[];
}

export async function pairedStorage(pc: FakePc): Promise<MemoryStorage> {
  const storage = new MemoryStorage();
  await new PairingStore(storage).save({ host: '192.168.1.20', port: 47101, fingerprint: PC_FINGERPRINT, phoneId: PHONE_ID, credential: CREDENTIAL });
  pc.paired = true;
  return storage;
}

export async function mountApp(options: {
  paired: boolean;
  pc?: FakePc;
  storage?: MemoryStorage;
  file?: PickedFile;
  openUrl?: (url: string) => void;
  /** The remote link's module (remote-link.md); absent: the local network only. */
  link?: RemoteLinkNative;
  /** In place of the fake PC as the pinned transport (a two-path network). */
  transport?: PinnedTransport;
  /** Android's status and navigation bars (app-ui.md, "Look"); absent: no padding. */
  systemBars?: SystemBarsNative;
}): Promise<TestApp> {
  const pc = options.pc ?? new FakePc();
  const storage = options.storage ?? (options.paired ? await pairedStorage(pc) : new MemoryStorage());
  const picked: PickedFile[] = [];
  const platform: Platform = {
    primitives: TEST_PRIMITIVES,
    transport: options.transport ?? pc,
    storage,
    link: options.link,
    systemBars: options.systemBars,
    QrScanner: FakeScanner,
    pickFile: async () => {
      if (options.file) picked.push(options.file);
      return options.file;
    },
    openUrl: options.openUrl ?? (() => undefined),
    defaultPhoneName: 'Test phone',
    now: () => NOW_S * 1000,
    refreshMs: 0,
  };
  const view = await mount(createElement(App as never, { platform }));
  await flush();
  return { view, pc, storage, picked };
}
