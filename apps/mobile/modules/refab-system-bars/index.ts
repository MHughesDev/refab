// JS side of the RefabSystemBars Expo module
// (android/…/RefabSystemBarsModule.kt): where the system bars are and where
// the app's view is, in window pixels. src/ui/system-bars.ts turns it into
// the padding that keeps the app out from under them.
//
// Needs a development build (`expo prebuild` / `expo run:android`); Expo Go
// does not include custom native modules.

import { NativeModule, requireNativeModule } from 'expo';
import type { SystemBarsReading } from '../../src/ui/system-bars.ts';

declare class RefabSystemBarsNative extends NativeModule<Record<never, never>> {
  /** The reading, or null before the window is laid out. */
  read(): Promise<SystemBarsReading | null>;
}

export default requireNativeModule<RefabSystemBarsNative>('RefabSystemBars');
