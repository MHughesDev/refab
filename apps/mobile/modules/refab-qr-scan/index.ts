// JS side of the RefabQrScan Expo module (android/…/RefabQrScanModule.kt).
//
// Reads the pairing QR code from a camera still with ZXing core, on the
// phone: no Google Play services, no ML Kit, no network (ADR-0051). The still
// is deleted once read. src/pairing/scan.ts runs the scan loop.
//
// Needs a development build (`expo prebuild` / `expo run:android`); Expo Go
// does not include custom native modules.

import { NativeModule, requireNativeModule } from 'expo';

declare class RefabQrScanNative extends NativeModule<Record<never, never>> {
  /**
   * The text of the QR code in the still at `uri` (a `file://` URI in the
   * app's cache folder, as `takePictureAsync` gives it), or null when it
   * holds none. The file is deleted either way.
   */
  decodeImageFile(uri: string): Promise<string | null>;
}

export default requireNativeModule<RefabQrScanNative>('RefabQrScan');
