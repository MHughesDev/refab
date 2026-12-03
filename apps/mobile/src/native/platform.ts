// The device's side of the app: React Native's host components, our pinned
// HTTPS module (requests, uploads, the socket and its bounded downloads), the
// Android Keystore (expo-secure-store), the camera (expo-camera), the document
// picker (expo-document-picker), the design cards' device parts
// (src/capture/device.ts) and Android's share sheet (expo-sharing) for a
// project's export. Only the app entry (index.ts) loads this file; tests use
// fakes for all of it.

import { useState } from 'react';
import { Linking, Text, View } from 'react-native';
import { CameraView, useCameraPermissions } from 'expo-camera';
import * as DocumentPicker from 'expo-document-picker';
import * as SecureStore from 'expo-secure-store';
import * as Sharing from 'expo-sharing';
import { reactNativePrimitives } from '#a2ui/react-native';
import RefabPinnedHttp from '../../modules/refab-pinned-http/index.ts';
import { createPinnedFileDownloader } from '../api/file-download.ts';
import type { PinnedFileDownloadNative } from '../api/file-download.ts';
import { createPinnedTransport } from '../api/native-transport.ts';
import type { PinnedHttpNative } from '../api/native-transport.ts';
import { expoCaptureDevice } from '../capture/device.ts';
import type { ExportedFile } from '#a2ui';
import type { SecureStorage } from '../pairing/store.ts';
import { App } from '../ui/App.ts';
import { Button, h, styles } from '../ui/kit.ts';
import type { PickedFile, Platform, QrScannerProps } from '../ui/kit.ts';

const storage: SecureStorage = {
  getItemAsync: key => SecureStore.getItemAsync(key, { keychainAccessible: SecureStore.WHEN_UNLOCKED_THIS_DEVICE_ONLY }),
  setItemAsync: (key, value) => SecureStore.setItemAsync(key, value, { keychainAccessible: SecureStore.WHEN_UNLOCKED_THIS_DEVICE_ONLY }),
  deleteItemAsync: key => SecureStore.deleteItemAsync(key),
};

function QrScanner({ onScanned, testID }: QrScannerProps): ReturnType<typeof h> {
  const [permission, requestPermission] = useCameraPermissions();
  const [done, setDone] = useState(false);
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
    style: { width: '100%', aspectRatio: 1, borderRadius: 12, overflow: 'hidden' },
    facing: 'back',
    barcodeScannerSettings: { barcodeTypes: ['qr'] },
    onBarcodeScanned: done
      ? undefined
      : ({ data }: { data: string }) => {
          setDone(true);
          onScanned(data);
          // Scan again after a moment, if pairing failed and the screen is still up.
          setTimeout(() => setDone(false), 2500);
        },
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
  defaultPhoneName: 'Android phone',
  now: () => Date.now(),
};

export function RefabApp(): ReturnType<typeof h> {
  return h(App, { platform });
}
