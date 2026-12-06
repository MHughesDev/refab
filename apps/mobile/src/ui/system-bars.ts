// Keeping the app out from under Android's status bar, navigation bar and a
// camera cutout (app-ui.md, "Look"). Seen in the 0.1.0 test: Android draws
// the app edge to edge, so ☰ sat under the clock, Stop over the Wi-Fi and
// battery icons, and the bottom of Settings under the navigation bar.
//
// The native module (modules/refab-system-bars) reports where the bars are
// and where the app's view is; the padding is only the part of the view the
// bars cover, so it is right whether Android draws the app under them or
// not.

import { createContext, useContext, useEffect, useState } from 'react';

/** What the native module reports, in window pixels. */
export interface SystemBarsReading {
  /** The bars' insets from the window's edges: left, top, right, bottom. */
  bars: number[];
  /** The app's view in the window: x, y, width, height. */
  content: number[];
  /** The window: width, height. */
  window: number[];
  /** Pixels per density-independent pixel. */
  density: number;
}

/** The padding, in density-independent pixels (React Native's units). */
export interface Insets {
  top: number;
  bottom: number;
  left: number;
  right: number;
}

export const NO_INSETS: Insets = { top: 0, bottom: 0, left: 0, right: 0 };

/** The device's side (src/native/platform.ts); tests use a fake. */
export interface SystemBarsNative {
  read(): Promise<SystemBarsReading | null>;
  /** Calls `listener` when the bars may have moved (rotation, back to the app); returns the unsubscribe. */
  onChange(listener: () => void): () => void;
}

const num = (v: unknown): number => (typeof v === 'number' && Number.isFinite(v) && v > 0 ? v : 0);

/** How much of the app's view each bar covers, in density-independent pixels. */
export function coveredInsets(r: SystemBarsReading | null | undefined): Insets {
  if (!r || !Array.isArray(r.bars) || !Array.isArray(r.content) || !Array.isArray(r.window)) return NO_INSETS;
  const [bl, bt, br, bb] = [0, 1, 2, 3].map(i => num(r.bars[i]));
  const [x, y, w, h] = [0, 1, 2, 3].map(i => (i < 2 ? Math.max(0, Number(r.content[i]) || 0) : num(r.content[i])));
  const [ww, wh] = [num(r.window[0]), num(r.window[1])];
  const density = num(r.density) || 1;
  if (w === 0 || h === 0 || ww === 0 || wh === 0) return NO_INSETS;
  const dp = (px: number): number => Math.round(Math.max(0, px) / density);
  return {
    top: dp(bt - y),
    left: dp(bl - x),
    bottom: dp(y + h - (wh - bb)),
    right: dp(x + w - (ww - br)),
  };
}

/** The padding now, read again whenever the bars may have moved. */
export function useSystemBarInsets(native: SystemBarsNative | undefined): Insets {
  const [insets, setInsets] = useState<Insets>(NO_INSETS);
  useEffect(() => {
    if (!native) return undefined;
    let live = true;
    let retry: ReturnType<typeof setTimeout> | undefined;
    const read = (tries: number): void => {
      native.read().then(
        r => {
          if (!live) return;
          // Before the first layout there is nothing to read yet: try again shortly.
          if (r === null && tries > 0) {
            retry = setTimeout(() => read(tries - 1), 250);
            return;
          }
          const next = coveredInsets(r);
          setInsets(prev =>
            prev.top === next.top && prev.bottom === next.bottom && prev.left === next.left && prev.right === next.right ? prev : next,
          );
        },
        () => undefined,
      );
    };
    read(8);
    const off = native.onChange(() => read(2));
    return () => {
      live = false;
      if (retry) clearTimeout(retry);
      off();
    };
  }, [native]);
  return insets;
}

/** The padding the app's root applies, for what draws in its own window (a sheet's Modal). */
export const InsetsContext = createContext<Insets>(NO_INSETS);

export function useInsets(): Insets {
  return useContext(InsetsContext);
}
