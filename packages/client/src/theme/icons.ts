// The small set of line icons (app-ui.md, "Marks") as shapes on a 24 × 24
// grid, from the reference screens' paths: data only. Each app draws them
// with its own elements (react-native-svg on the phone, SVG in the window),
// with the stroke width of the tokens (`STROKE`), never without a text label
// or an accessibility label.

/** One shape of an icon: a path, a rounded rectangle or a circle; outlined unless `fill`. */
export type IconShape =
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
} as const satisfies Record<string, readonly IconShape[]>;

export type IconName = keyof typeof ICONS;
