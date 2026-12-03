// The design cards' kit for the app (P1-11): the API over the person's
// paired, pinned connection and the phone's device parts. The app passes it
// to the Assistant's A2UI session (`RefabA2uiSession`'s `design` option):
//
//   const design = createDesignKit({ transport, downloader, paired, device: expoCaptureDevice });
//   new RefabA2uiSession({ agent, humanOnlyApi, openUrl, design });
//
// `downloader` is createPinnedDownloader(RefabPinnedHttp) and `device` is
// expoCaptureDevice (./device.ts), both on the device only.

import type { CaptureDevice, DesignKit } from '#a2ui';
import type { PairedServer } from '../api/client.ts';
import type { PinnedTransport } from '../api/transport.ts';
import { RefabDesignApi } from './api.ts';
import type { PinnedDownloader } from './downloader.ts';

export { RefabDesignApi } from './api.ts';
export { createPinnedDownloader } from './downloader.ts';
export type { PinnedDownloader, PinnedDownloadNative } from './downloader.ts';

export function createDesignKit(options: {
  transport: PinnedTransport;
  downloader: PinnedDownloader;
  paired: PairedServer;
  device?: CaptureDevice;
}): DesignKit {
  return { api: new RefabDesignApi(options.transport, options.downloader, options.paired), device: options.device };
}
