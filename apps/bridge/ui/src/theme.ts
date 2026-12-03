// The window's colours come only from the shared tokens (packages/client,
// app-ui.md "Look"): this module writes them as CSS variables on the page,
// for light or dark. styles.css uses only these variables, never a colour
// of its own. The theme follows Windows unless the person chose one
// (Settings › General); the choice is a per-PC convenience kept in the
// page's storage.

import { PALETTES, type ColorScheme, type Palette } from "@refab/client";

export type ThemeChoice = "system" | "light" | "dark";

const KEY = "refab.theme";

function kebab(name: string): string {
  return name.replace(/[A-Z]/g, (c) => `-${c.toLowerCase()}`);
}

/** The CSS variables of a palette: `--c-background`, `--c-on-accent`, … */
export function cssVariables(palette: Palette): Record<string, string> {
  return Object.fromEntries(Object.entries(palette).map(([k, v]) => [`--c-${kebab(k)}`, v]));
}

export function readThemeChoice(): ThemeChoice {
  try {
    const v = localStorage.getItem(KEY);
    return v === "light" || v === "dark" ? v : "system";
  } catch {
    return "system";
  }
}

export function saveThemeChoice(choice: ThemeChoice): void {
  try {
    if (choice === "system") localStorage.removeItem(KEY);
    else localStorage.setItem(KEY, choice);
  } catch {
    // Not stored: the choice lasts until the window reloads.
  }
}

function systemScheme(): ColorScheme {
  try {
    return window.matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light";
  } catch {
    return "light";
  }
}

export function schemeOf(choice: ThemeChoice): ColorScheme {
  return choice === "system" ? systemScheme() : choice;
}

/** Writes the palette for `choice` onto the page. */
export function applyTheme(choice: ThemeChoice, root: HTMLElement = document.documentElement): ColorScheme {
  const scheme = schemeOf(choice);
  for (const [name, value] of Object.entries(cssVariables(PALETTES[scheme]))) root.style.setProperty(name, value);
  root.dataset.theme = scheme;
  root.style.colorScheme = scheme;
  return scheme;
}
