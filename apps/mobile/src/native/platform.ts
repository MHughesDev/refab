// The device's side of the app: React Native's host components, our pinned
// HTTPS module (requests, uploads, the socket and its bounded downloads), the
// remote link (modules/refab-link, ADR-0055), the
// Android Keystore (expo-secure-store), the camera (expo-camera, with our
// ZXing module reading the pairing code: no Google Play services or ML Kit,
// ADR-0051), the document picker (expo-document-picker), the design cards' device parts
// (src/capture/device.ts) and Android's share sheet (expo-sharing) for a
// project's export. Only the app entry (index.ts) loads this file; tests use
// fakes for all of it.

import { useEffect, useRef, useState } from 'react';
import { AppState, Dimensions, Linking, Platform as NativePlatform, Text, View } from 'react-native';
import { CameraView, useCameraPermissions } from 'expo-camera';
import * as DocumentPicker from 'expo-document-picker';
import * as SecureStore from 'expo-secure-store';
import * as Sharing from 'expo-sharing';
import { reactNativePrimitives } from '#a2ui/react-native';
import RefabPinnedHttp from '../../modules/refab-pinned-http/index.ts';
import RefabQrScan from '../../modules/refab-qr-scan/index.ts';
import RefabLink from '../../modules/refab-link/index.ts';
import RefabSystemBars from '../../modules/refab-system-bars/index.ts';
import type { SystemBarsNative } from '../ui/system-bars.ts';
import { createPinnedFileDownloader } from '../api/file-download.ts';
import type { PinnedFileDownloadNative } from '../api/file-download.ts';
import { createPinnedTransport } from '../api/native-transport.ts';
import type { PinnedHttpNative } from '../api/native-transport.ts';
import { expoCaptureDevice } from '../capture/device.ts';
import { linkStatusOf } from '../link/native.ts';
import type { LinkStatus, RemoteLinkNative } from '../link/native.ts';
import type { ExportedFile } from '#a2ui';
import { chooseScanPictureSize, startStillScan } from '../pairing/scan.ts';
import type { SecureStorage } from '../pairing/store.ts';
import { App } from '../ui/App.ts';
import { Button, h, styles } from '../ui/kit.ts';
import { deviceModelName } from '../pairing/join.ts';
import type { PickedFile, Platform, QrScannerProps } from '../ui/kit.ts';

const storage: SecureStorage = {
  getItemAsync: key => SecureStore.getItemAsync(key, { keychainAccessible: SecureStore.WHEN_UNLOCKED_THIS_DEVICE_ONLY }),
  setItemAsync: (key, value) => SecureStore.setItemAsync(key, value, { keychainAccessible: SecureStore.WHEN_UNLOCKED_THIS_DEVICE_ONLY }),
  deleteItemAsync: key => SecureStore.deleteItemAsync(key),
};

// expo-camera's own barcode scanner is off in the build (ADR-0051): the
// camera takes small stills and RefabQrScan reads them (src/pairing/scan.ts).
function QrScanner({ onScanned, testID }: QrScannerProps): ReturnType<typeof h> {
  const [permission, requestPermission] = useCameraPermissions();
  const ref = useRef<CameraView | null>(null);
  const [ready, setReady] = useState(false);
  const [pictureSize, setPictureSize] = useState<string | undefined>(undefined);
  const report = useRef(onScanned);
  report.current = onScanned;

  useEffect(() => {
    if (!ready) return undefined;
    return startStillScan({
      takeStill: async () => {
        const camera = ref.current;
        if (!camera) return undefined;
        const still = await camera.takePictureAsync({ quality: 0.7, exif: false, shutterSound: false, skipProcessing: true });
        return still?.uri;
      },
      decode: uri => RefabQrScan.decodeImageFile(uri),
      onScanned: text => report.current(text),
      wait: ms => new Promise(resolve => setTimeout(resolve, ms)),
    });
  }, [ready]);

  const onCameraReady = async (): Promise<void> => {
    try {
      const camera = ref.current;
      if (camera) setPictureSize(chooseScanPictureSize(await camera.getAvailablePictureSizesAsync()));
    } catch {
      // The camera's default size.
    }
    setReady(true);
  };

  if (!permission) return h(View, { testID });
  if (!permission.granted) {
    return h(
      View,
      { testID, style: { gap: 8 } },
      h(Text, { style: styles.body }, 'Refab needs the camera to scan the pairing code. It is used for nothing else.'),
      h(Button, { testID: 'camera:allow', label: 'Allow the camera', tone: 'primary', onPress: () => void requestPermission() }),
    );
  }
  return h(CameraView, {
    testID,
    ref,
    style: { width: '100%', aspectRatio: 1, borderRadius: 12, overflow: 'hidden' },
    facing: 'back',
    mode: 'picture',
    pictureSize,
    animateShutter: false,
    onCameraReady: () => void onCameraReady(),
  });
}

async function pickFile(): Promise<PickedFile | undefined> {
  const result = await DocumentPicker.getDocumentAsync({ copyToCacheDirectory: false, multiple: false, type: '*/*' });
  if (result.canceled || result.assets.length === 0) return undefined;
  const asset = result.assets[0];
  return { uri: asset.uri, name: asset.name, mimeType: asset.mimeType ?? 'application/octet-stream' };
}

/** Android's share sheet for a file the pinned module downloaded into the app's cache folder. */
async function shareFile(file: ExportedFile): Promise<void> {
  if (!(await Sharing.isAvailableAsync())) throw new Error('This phone cannot share a file.');
  await Sharing.shareAsync(file.uri, { mimeType: 'application/zip', dialogTitle: `Share ${file.name}` });
}

function parseStatus(json: string): LinkStatus {
  try {
    return linkStatusOf(JSON.parse(json));
  } catch {
    return { state: 'stopped' };
  }
}

// The remote link (modules/refab-link; remote-link.md, "The phone").
const link: RemoteLinkNative = {
  generateKey: () => RefabLink.generateKey(),
  start: c => RefabLink.start(c.pcLinkKey, c.phoneSeed, c.linkSecret, c.stunServers),
  awaitSettled: async ms => parseStatus(await RefabLink.awaitSettled(ms)),
  status: () => parseStatus(RefabLink.status()),
  stop: () => RefabLink.stop(),
  addListener: (event, listener) => RefabLink.addListener(event, listener),
};

// Android's status and navigation bars (modules/refab-system-bars; app-ui.md,
// "Look"): read again on a rotation and when the app comes back.
const systemBars: SystemBarsNative = {
  read: () => RefabSystemBars.read(),
  onChange: listener => {
    const size = Dimensions.addEventListener('change', () => listener());
    const state = AppState.addEventListener('change', s => {
      if (s === 'active') listener();
    });
    return () => {
      size.remove();
      state.remove();
    };
  },
};

const platform: Platform = {
  primitives: reactNativePrimitives,
  transport: createPinnedTransport(RefabPinnedHttp as unknown as PinnedHttpNative),
  storage,
  QrScanner,
  pickFile,
  openUrl: url => void Linking.openURL(url),
  downloader: createPinnedFileDownloader(RefabPinnedHttp as unknown as PinnedFileDownloadNative),
  share: shareFile,
  captureDevice: expoCaptureDevice,
  link,
  systemBars,
  // W-11: the device model (`Build.MODEL`), `Android phone` without one.
  defaultPhoneName: deviceModelName(NativePlatform.constants as { Model?: unknown }),
  now: () => Date.now(),
};

export function RefabApp(): ReturnType<typeof h> {
  return h(App, { platform });
}
