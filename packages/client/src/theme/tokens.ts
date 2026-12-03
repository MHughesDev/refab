// The design tokens (docs/specs/app-ui.md, "Design" → "Look"): colours for
// light and dark, the type scale, corner radii, spacing and touch sizes. The
// phone and the window share the colours and the rule that text meets 4.5:1
// (desktop-app.md, "Design"); the type scale and sizes here are the phone's.
// This file is the only place that writes a colour: the phone's screens and
// Refab cards take theirs from here through apps/mobile/src/theme (the app's
// test `theme_is_the_only_source_of_colours` scans its src for others).

export type ColorScheme = 'light' | 'dark';

export interface Palette {
  /** The page behind everything. */
  background: string;
  /** Header, composer, cards and sheets. */
  surface: string;
  text: string;
  /** Secondary text: one muted line, meta, counts. */
  muted: string;
  /** Hairline dividers and card borders. */
  hairline: string;
  /** The one primary action on a screen, links, the user's own messages. */
  accent: string;
  /** Text and marks on the accent colour. */
  onAccent: string;
  /** Only Stop and Stop everything. */
  stop: string;
  /** Text and marks on the stop colour. */
  onStop: string;
  /** Status marks (dots, rings): never text. */
  ready: string;
  needsYou: string;
  offline: string;
  /** The border of outlined (secondary) buttons, chips and inputs. */
  outline: string;
  /** The fill of a tile (temperatures, notices) and of an icon's square. */
  tile: string;
  /** The empty part of a progress bar or ring. */
  track: string;
  /** Behind a sheet. */
  scrim: string;
  /** A row's trailing chevron. */
  chevron: string;
}

export const PALETTES: Readonly<Record<ColorScheme, Palette>> = {
  light: {
    background: '#FAFAF8',
    surface: '#FFFFFF',
    text: '#16181B',
    muted: '#5E636B',
    hairline: '#E6E6E1',
    accent: '#2457D6',
    onAccent: '#FFFFFF',
    stop: '#C62828',
    onStop: '#FFFFFF',
    ready: '#2E7D4F',
    needsYou: '#B26A00',
    offline: '#8A8F98',
    outline: '#DCDCD6',
    tile: '#F6F6F3',
    track: '#E8ECF6',
    scrim: 'rgba(22,24,27,0.35)',
    chevron: '#9A9EA6',
  },
  dark: {
    background: '#111214',
    surface: '#1A1C1F',
    text: '#F2F2F0',
    muted: '#A3A8B0',
    hairline: '#2C2F34',
    accent: '#6F95F2',
    // White on #6F95F2 or #E05252 falls short of 4.5:1; the dark background passes.
    onAccent: '#111214',
    stop: '#E05252',
    onStop: '#111214',
    ready: '#2E7D4F',
    needsYou: '#B26A00',
    offline: '#8A8F98',
    outline: '#3A3E44',
    tile: '#24272B',
    track: '#2A3242',
    scrim: 'rgba(0,0,0,0.55)',
    chevron: '#6B7079',
  },
};

/** Font sizes: meta, secondary, body, screen title, home heading, big numbers. */
export const TYPE = { meta: 13, secondary: 15, body: 16, title: 20, heading: 26, big: 30 } as const;

/** The two weights. */
export const WEIGHT = { regular: '400', strong: '600' } as const;

export const RADIUS = { pill: 999, tile: 16, sheet: 24, control: 12 } as const;

export const SPACE = { xs: 4, s: 8, m: 12, l: 16, xl: 20, xxl: 24 } as const;

/** Touch targets: every pressable at least `min` on each side; primary buttons 52–56. */
export const TOUCH = { min: 44, primary: 52, primaryTall: 56 } as const;

/** Line icons: stroke width (app-ui.md: 1.8–2 px). */
export const STROKE = 2;

/** WCAG contrast ratio of two `#RRGGBB` colours. */
export function contrast(a: string, b: string): number {
  const lum = (hex: string): number => {
    const [r, g, bl] = [1, 3, 5].map(i => parseInt(hex.slice(i, i + 2), 16) / 255).map(v => (v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4));
    return 0.2126 * r + 0.7152 * g + 0.0722 * bl;
  };
  const [x, y] = [lum(a), lum(b)];
  return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05);
}
