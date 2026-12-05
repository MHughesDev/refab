// The app's small set of line icons (app-ui.md, "Marks"), drawn in the app
// from the shared shapes (@refab/client, the reference screens' paths on a
// 24 × 24 grid), 2 px strokes. An icon
// never stands alone: it sits beside a text label, or its button carries an
// accessibility label. Drawn with react-native-svg's elements, injected like
// every host component; without them an icon is an empty box of its size.

import { createElement as h } from 'react';
import type { NativePrimitives } from '../a2ui/native/primitives.ts';
import { ICONS } from '@refab/client/theme/icons';
import type { IconName, IconShape } from '@refab/client/theme/icons';
import { STROKE } from './tokens.ts';

export { ICONS };
export type { IconName };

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
  const shapes = ICONS[name] as readonly IconShape[];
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
