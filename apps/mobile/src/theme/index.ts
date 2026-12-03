// The app's one theme module (docs/specs/app-ui.md, "Design"): the tokens,
// the theme for the phone's light or dark setting, and the shared shapes
// (text, buttons, tiles, inputs) that the frame and the Refab cards both draw
// with. The app's root provides the theme (ThemeContext); a surface rendered
// outside the app (the renderer's own tests) gets the light theme.

import { createContext, useContext } from 'react';
import { PALETTES, RADIUS, SPACE, STROKE, TOUCH, TYPE, WEIGHT } from './tokens.ts';
import type { ColorScheme, Palette } from './tokens.ts';

export { PALETTES, RADIUS, SPACE, STROKE, TOUCH, TYPE, WEIGHT };
export type { ColorScheme, Palette };

type Style = Record<string, unknown>;

export interface Theme {
  scheme: ColorScheme;
  color: Palette;
  styles: ThemeStyles;
}

/** `dark` for React Native's `useColorScheme()` saying so; light otherwise. */
export function schemeOf(value: unknown): ColorScheme {
  return value === 'dark' ? 'dark' : 'light';
}

function buildStyles(c: Palette) {
  const text = (fontSize: number, color: string, strong = false): Style => ({
    fontSize,
    lineHeight: Math.round(fontSize * 1.4),
    color,
    fontWeight: strong ? WEIGHT.strong : WEIGHT.regular,
  });
  const button: Style = {
    minHeight: TOUCH.min,
    minWidth: TOUCH.min,
    paddingHorizontal: SPACE.l,
    borderRadius: RADIUS.pill,
    alignItems: 'center',
    justifyContent: 'center',
    flexDirection: 'row',
    gap: SPACE.s,
  };
  return {
    // Text
    meta: text(TYPE.meta, c.muted),
    secondary: text(TYPE.secondary, c.muted),
    secondaryStrong: text(TYPE.secondary, c.text, true),
    body: text(TYPE.body, c.text),
    strong: text(TYPE.body, c.text, true),
    muted: text(TYPE.body, c.muted),
    title: text(TYPE.title, c.text, true),
    heading: { ...text(TYPE.heading, c.text, true), lineHeight: 32 },
    big: { ...text(TYPE.big, c.text, true), lineHeight: 36 },
    /** A group's small heading (`Up next`, `Waiting for approval`). */
    label: text(TYPE.secondary, c.muted, true),
    /** Something went wrong: said in words, in the text colour, never red. */
    error: text(TYPE.body, c.text, true),
    // Buttons: pills; one primary per screen, secondaries outlined, red only for Stop.
    primary: { ...button, minHeight: TOUCH.primary, backgroundColor: c.accent },
    outlined: { ...button, backgroundColor: c.surface, borderWidth: 1, borderColor: c.outline },
    danger: { ...button, minHeight: TOUCH.primary, backgroundColor: c.stop },
    /** A small button inside a row or a card: 44 tall. */
    compactPrimary: { ...button, backgroundColor: c.accent },
    compactDanger: { ...button, backgroundColor: c.stop },
    primaryText: text(TYPE.body, c.onAccent, true),
    secondaryText: text(TYPE.body, c.text, true),
    dangerText: text(TYPE.body, c.onStop, true),
    /** A round icon-only button (menu, back, close, send). */
    iconButton: { width: TOUCH.min, height: TOUCH.min, minWidth: TOUCH.min, minHeight: TOUCH.min, borderRadius: RADIUS.pill, alignItems: 'center', justifyContent: 'center' },
    // Surfaces
    page: { flex: 1, backgroundColor: c.background },
    surface: { backgroundColor: c.surface },
    /** A card: surface, hairline border, 16 px corners, no shadow. */
    card: { backgroundColor: c.surface, borderWidth: 1, borderColor: c.hairline, borderRadius: RADIUS.tile, padding: SPACE.l - 2, gap: SPACE.s + 2 },
    /** A filled tile (temperatures, a notice). */
    tile: { backgroundColor: c.tile, borderRadius: RADIUS.tile, padding: SPACE.l - 2, gap: 2 },
    notice: { backgroundColor: c.tile, borderRadius: RADIUS.tile, padding: SPACE.m + 2, gap: SPACE.s },
    /** A list row: at least 52 tall, a hairline under it. */
    row: { minHeight: TOUCH.primary, flexDirection: 'row', alignItems: 'center', gap: SPACE.m, borderBottomWidth: 1, borderColor: c.hairline },
    inline: { flexDirection: 'row', alignItems: 'center', gap: SPACE.s },
    hairline: { height: 1, alignSelf: 'stretch', backgroundColor: c.hairline },
    input: {
      minHeight: TOUCH.min,
      paddingHorizontal: SPACE.l,
      borderWidth: 1,
      borderColor: c.outline,
      borderRadius: RADIUS.control,
      backgroundColor: c.background,
      fontSize: TYPE.body,
      color: c.text,
    },
    /** An option in a choice list (approval mode, machine profile). */
    option: { minHeight: TOUCH.min, paddingHorizontal: SPACE.l, borderRadius: RADIUS.control, borderWidth: 1, borderColor: c.outline, justifyContent: 'center' },
    optionOn: { minHeight: TOUCH.min, paddingHorizontal: SPACE.l - 1, borderRadius: RADIUS.control, borderWidth: 2, borderColor: c.accent, justifyContent: 'center' },
    /** A checkbox's box, and the same box ticked. */
    box: { width: 22, height: 22, borderRadius: 6, borderWidth: 2, borderColor: c.outline, alignItems: 'center', justifyContent: 'center' },
    boxOn: { width: 22, height: 22, borderRadius: 6, borderWidth: 2, borderColor: c.accent, backgroundColor: c.accent, alignItems: 'center', justifyContent: 'center' },
    track: { height: 8, borderRadius: 4, backgroundColor: c.track, overflow: 'hidden' },
    fill: { height: 8, backgroundColor: c.accent },
    /** The sheet itself, over the scrim. */
    sheet: { backgroundColor: c.surface, borderTopLeftRadius: RADIUS.sheet, borderTopRightRadius: RADIUS.sheet, paddingHorizontal: SPACE.xl, paddingTop: SPACE.s + 2, paddingBottom: SPACE.xxl, gap: SPACE.l },
    handle: { alignSelf: 'center', width: 40, height: 5, borderRadius: 3, backgroundColor: c.outline },
  } satisfies Record<string, Style>;
}

export type ThemeStyles = ReturnType<typeof buildStyles>;

const THEMES: Record<ColorScheme, Theme> = {
  light: { scheme: 'light', color: PALETTES.light, styles: buildStyles(PALETTES.light) },
  dark: { scheme: 'dark', color: PALETTES.dark, styles: buildStyles(PALETTES.dark) },
};

export function themeFor(scheme: ColorScheme): Theme {
  return THEMES[scheme];
}

export const ThemeContext = createContext<Theme>(THEMES.light);

/** The theme of the screen being drawn. */
export function useTheme(): Theme {
  return useContext(ThemeContext);
}

/**
 * A Pressable's style with its pressed state (every tap answers at once):
 * React Native calls it with `{ pressed }`.
 */
export function pressable(style: Style): (state: { pressed: boolean }) => Style {
  return ({ pressed }) => (pressed ? { ...style, opacity: 0.6 } : style);
}

/** WCAG contrast ratio of two `#RRGGBB` colours. */
export function contrast(a: string, b: string): number {
  const lum = (hex: string): number => {
    const [r, g, bl] = [1, 3, 5].map(i => parseInt(hex.slice(i, i + 2), 16) / 255).map(v => (v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4));
    return 0.2126 * r + 0.7152 * g + 0.0722 * bl;
  };
  const [x, y] = [lum(a), lum(b)];
  return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05);
}
