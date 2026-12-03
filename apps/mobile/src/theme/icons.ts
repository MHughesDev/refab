// The app's small set of line icons (app-ui.md, "Marks"), drawn in the app
// from the reference screens' paths on a 24 × 24 grid, 2 px strokes. An icon
// never stands alone: it sits beside a text label, or its button carries an
// accessibility label. Drawn with react-native-svg's elements, injected like
// every host component; without them an icon is an empty box of its size.

import { createElement as h } from 'react';
import type { NativePrimitives } from '../a2ui/native/primitives.ts';
import { STROKE } from './tokens.ts';

type Shape =
  | { path: string; fill?: boolean }
  | { rect: [x: number, y: number, w: number, hgt: number, rx: number]; fill?: boolean }
  | { circle: [cx: number, cy: number, r: number]; fill?: boolean };

export const ICONS = {
  menu: [{ path: 'M4 7h16M4 12h16M4 17h16' }],
  back: [{ path: 'M15 5l-7 7 7 7' }],
  forward: [{ path: 'M9 5l7 7-7 7' }],
  close: [{ path: 'M6 6l12 12M18 6L6 18' }],
  stop: [{ rect: [5, 5, 14, 14, 2], fill: true }],
  pause: [
    { rect: [6, 5, 4, 14, 1], fill: true },
    { rect: [14, 5, 4, 14, 1], fill: true },
  ],
  play: [{ path: 'M8 5v14l11-7z', fill: true }],
  plus: [{ path: 'M12 5v14M5 12h14' }],
  send: [{ path: 'M12 19V5M5 12l7-7 7 7' }],
  printer: [{ rect: [4, 3, 16, 18, 2] }, { path: 'M4 9h16M9 14h6v4H9z' }],
  list: [{ path: 'M8 6h12M8 12h12M8 18h12' }, { circle: [4, 6, 1] }, { circle: [4, 12, 1] }, { circle: [4, 18, 1] }],
  folder: [{ path: 'M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z' }],
  settings: [{ circle: [12, 12, 3] }, { path: 'M12 2v3M12 19v3M2 12h3M19 12h3M4.9 4.9l2.1 2.1M17 17l2.1 2.1M4.9 19.1L7 17M17 7l2.1-2.1' }],
  file: [{ path: 'M14 3H6a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V9z' }, { path: 'M14 3v6h6' }],
  camera: [{ path: 'M4 8h3l2-3h6l2 3h3v11H4z' }, { circle: [12, 13, 3.5] }],
  chat: [{ path: 'M4 5h16v11H9l-5 4z' }],
  share: [{ circle: [18, 5, 2.5] }, { circle: [6, 12, 2.5] }, { circle: [18, 19, 2.5] }, { path: 'M8.2 10.9l7.6-4.4M8.2 13.1l7.6 4.4' }],
  pencil: [{ path: 'M3 21l3-9 9-9 6 6-9 9z' }, { path: 'M14 4l6 6' }],
  home: [{ path: 'M4 11l8-7 8 7M6 9.5V20h12V9.5' }],
  heat: [{ path: 'M12 3c2 3 5 5 5 10a5 5 0 0 1-10 0c0-3 1.5-4.5 2.5-6 .5 2 1.5 3 2.5 3 0-3-1-5 0-7z' }],
} as const satisfies Record<string, readonly Shape[]>;

export type IconName = keyof typeof ICONS;

export function Icon({
  primitives: P,
  name,
  size = 20,
  color,
  strokeWidth = STROKE,
}: {
  primitives: NativePrimitives;
  name: IconName;
  size?: number;
  color: string;
  strokeWidth?: number;
}): ReturnType<typeof h> {
  const hidden = { accessible: false, importantForAccessibility: 'no-hide-descendants', accessibilityElementsHidden: true };
  if (!P.Svg || !P.Path || !P.Rect || !P.Circle) {
    return h(P.View as never, { ...hidden, testID: `icon:${name}`, style: { width: size, height: size } });
  }
  const shapes = ICONS[name] as readonly Shape[];
  return h(
    P.Svg as never,
    { ...hidden, testID: `icon:${name}`, width: size, height: size, viewBox: '0 0 24 24' },
    shapes.map((s, i) => {
      const paint = s.fill
        ? { fill: color }
        : { fill: 'none', stroke: color, strokeWidth, strokeLinecap: 'round', strokeLinejoin: 'round' };
      if ('path' in s) return h(P.Path as never, { key: i, d: s.path, ...paint });
      if ('rect' in s) {
        const [x, y, width, height, rx] = s.rect;
        return h(P.Rect as never, { key: i, x, y, width, height, rx, ...paint });
      }
      const [cx, cy, r] = s.circle;
      return h(P.Circle as never, { key: i, cx, cy, r, ...paint });
    }),
  );
}

/** A small progress ring (a printing chip's mark): `progress` from 0 to 1. */
export function Ring({
  primitives: P,
  progress,
  size = 16,
  color,
  track,
}: {
  primitives: NativePrimitives;
  progress: number;
  size?: number;
  color: string;
  track: string;
}): ReturnType<typeof h> {
  const hidden = { accessible: false, importantForAccessibility: 'no-hide-descendants', accessibilityElementsHidden: true };
  const p = Math.max(0, Math.min(1, progress));
  if (!P.Svg || !P.Circle) {
    return h(P.View as never, { ...hidden, testID: 'ring', style: { width: size, height: size, borderRadius: size / 2, borderWidth: 3, borderColor: color } });
  }
  const r = 7;
  const length = 2 * Math.PI * r;
  return h(
    P.Svg as never,
    { ...hidden, testID: 'ring', width: size, height: size, viewBox: '0 0 20 20' },
    h(P.Circle as never, { cx: 10, cy: 10, r, fill: 'none', stroke: track, strokeWidth: 3 }),
    h(P.Circle as never, {
      cx: 10,
      cy: 10,
      r,
      fill: 'none',
      stroke: color,
      strokeWidth: 3,
      strokeDasharray: `${(length * p).toFixed(2)} ${length.toFixed(2)}`,
      transform: 'rotate(-90 10 10)',
    }),
  );
}
