// Shared pieces of the app's own screens. Like the A2UI renderer, the
// screens draw with injected host components (React Native's on the device,
// string host types under Node in tests), so every screen runs in tests.
// Colours, type and sizes come only from the theme (src/theme).

import { createContext, createElement, useContext } from 'react';
import type { ComponentType, ReactNode } from 'react';
import type { CaptureDevice, ExportedFile, NativePrimitives } from '#a2ui';
import type { PinnedFileDownloader } from '../api/file-download.ts';
import type { PinnedTransport } from '../api/transport.ts';
import type { RemoteLinkNative } from '../link/native.ts';
import type { SecureStorage } from '../pairing/store.ts';
import type { SystemBarsNative } from './system-bars.ts';
import { useInsets } from './system-bars.ts';
import type { StatusMark } from '../status/strip.ts';
import { pressable, SPACE, themeFor, TOUCH, useTheme } from '../theme/index.ts';
import type { Theme, ThemeStyles } from '../theme/index.ts';
import { Icon, Ring } from '../theme/icons.ts';
import type { IconName } from '../theme/icons.ts';

export const h = createElement;

/** A file the person picked to upload. */
export interface PickedFile {
  uri: string;
  name: string;
  mimeType: string;
}

/** The camera view that scans the pairing QR code. */
export interface QrScannerProps {
  onScanned: (data: string) => void;
  testID?: string;
}

/** Everything the app needs from the device. */
export interface Platform {
  primitives: NativePrimitives;
  /** The pinned HTTPS client: the only way to the PC. */
  transport: PinnedTransport;
  storage: SecureStorage;
  QrScanner: ComponentType<QrScannerProps>;
  pickFile: () => Promise<PickedFile | undefined>;
  openUrl: (url: string) => void;
  /**
   * The name the phone pairs under: its device model (W-11, ADR-0060 item
   * 6; `deviceModelName`). The pairing screen has no name field.
   */
  defaultPhoneName: string;
  /** Milliseconds since the epoch. */
  now: () => number;
  /** How often the frame (chips, approval card, Stop) reads the API again, in milliseconds; 0: never (tests). */
  refreshMs?: number;
  /** The pinned module's bounded downloads (P1-11; to a file from P1-17): pictures, 3D models, exports. Absent: none of them. */
  downloader?: PinnedFileDownloader;
  /** Android's share sheet for a downloaded file (a project's export). */
  share?: (file: ExportedFile) => Promise<void>;
  /** The camera, the 3D view and the print sheet for the design cards (P1-11). */
  captureDevice?: CaptureDevice;
  /** The remote link's native module (remote-link.md, "The phone"). Absent: the local network only. */
  link?: RemoteLinkNative;
  /** Where Android's status and navigation bars are (app-ui.md, "Look"). Absent: no padding. */
  systemBars?: SystemBarsNative;
}

export const PlatformContext = createContext<Platform | null>(null);

export function usePlatform(): Platform {
  const p = useContext(PlatformContext);
  if (!p) throw new Error('App screens render inside PlatformContext.');
  return p;
}

let activeTheme: Theme = themeFor('light');

/** Set by the app's root on each render, for `styles` below. */
export function setActiveTheme(theme: Theme): void {
  activeTheme = theme;
}

/**
 * The current theme's shared styles, for code that cannot call `useTheme()`
 * (the device's camera prompt in src/native/platform.ts). Screens use
 * `useTheme().styles`.
 */
export const styles: ThemeStyles = new Proxy({} as ThemeStyles, {
  get: (_target, key) => activeTheme.styles[key as keyof ThemeStyles],
});

/** The press event a React Native `Pressable` passes to `onPress`. */
export interface PressEvent {
  nativeEvent?: unknown;
}

export type Tone = 'primary' | 'secondary' | 'danger';

/**
 * A pill button: `primary` (accent, one per screen), `secondary` (outlined),
 * `danger` (red, only Stop and Stop everything). `compact` is 44 tall, for
 * rows and cards; otherwise primary and danger are 52.
 */
export function Button({
  testID,
  label,
  tone,
  icon,
  compact,
  disabled,
  accessibilityLabel,
  grow,
  onPress,
}: {
  testID: string;
  label: string;
  tone: Tone;
  icon?: IconName;
  compact?: boolean;
  disabled?: boolean;
  /** When the visible label leaves out what it acts on (`Stop` for `Stop Ender 3`). */
  accessibilityLabel?: string;
  /** Takes an equal share of its row. */
  grow?: boolean;
  onPress: (event: PressEvent) => void;
}): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const { styles: s, color } = useTheme();
  const base = tone === 'primary' ? (compact ? s.compactPrimary : s.primary) : tone === 'danger' ? (compact ? s.compactDanger : s.danger) : s.outlined;
  const text = tone === 'primary' ? s.primaryText : tone === 'danger' ? s.dangerText : s.secondaryText;
  const ink = tone === 'primary' ? color.onAccent : tone === 'danger' ? color.onStop : color.text;
  const style = { ...base, ...(grow ? { flex: 1 } : {}), ...(disabled ? { opacity: 0.45 } : {}) };
  return h(
    P.Pressable as never,
    {
      testID,
      role: 'button',
      accessibilityLabel: accessibilityLabel ?? label,
      accessibilityState: { disabled: !!disabled },
      disabled: !!disabled,
      style: pressable(style),
      onPress,
    },
    icon ? h(Icon, { primitives: P, name: icon, size: 18, color: ink }) : null,
    h(P.Text as never, { style: text }, label),
  );
}

/** A round button with only an icon; its label is for screen readers. */
export function IconButton({
  testID,
  icon,
  label,
  variant = 'plain',
  disabled,
  onPress,
}: {
  testID: string;
  icon: IconName;
  label: string;
  /** `plain`: no fill; `outlined`; `tile`: a soft fill (a sheet's ×); `accent`: filled (Send). */
  variant?: 'plain' | 'outlined' | 'tile' | 'accent';
  disabled?: boolean;
  onPress: (event: PressEvent) => void;
}): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const { styles: s, color } = useTheme();
  const fill =
    variant === 'accent'
      ? { backgroundColor: color.accent }
      : variant === 'tile'
        ? { backgroundColor: color.tile }
        : variant === 'outlined'
          ? { borderWidth: 1, borderColor: color.outline, backgroundColor: color.surface }
          : {};
  return h(
    P.Pressable as never,
    {
      testID,
      role: 'button',
      accessibilityLabel: label,
      accessibilityState: { disabled: !!disabled },
      disabled: !!disabled,
      style: pressable({ ...s.iconButton, ...fill, ...(disabled ? { opacity: 0.45 } : {}) }),
      onPress,
    },
    h(Icon, { primitives: P, name: icon, size: 20, color: variant === 'accent' ? color.onAccent : color.text }),
  );
}

export function Checkbox({
  testID,
  label,
  checked,
  onChange,
}: {
  testID: string;
  label: string;
  checked: boolean;
  onChange: (checked: boolean) => void;
}): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const { styles: s } = useTheme();
  return h(
    P.Pressable as never,
    {
      testID,
      role: 'checkbox',
      accessibilityLabel: label,
      accessibilityState: { checked },
      style: pressable({ ...s.inline, gap: SPACE.m, minHeight: TOUCH.min }),
      onPress: () => onChange(!checked),
    },
    h(P.View as never, { accessible: false, style: checked ? s.boxOn : s.box }, checked ? h(P.Text as never, { style: { ...s.primaryText, lineHeight: 18, fontSize: 14 } }, '✓') : null),
    h(P.Text as never, { accessible: false, style: s.body }, label),
  );
}

/** A notice in a soft tile; something wrong says so in words, with at most one button under it. */
export function Notice({ testID, text, tone, children }: { testID: string; text: string; tone?: 'warn' | 'error'; children?: ReactNode }): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const { styles: s } = useTheme();
  return h(
    P.View as never,
    { testID, style: s.notice, accessibilityLiveRegion: 'polite', role: 'alert' },
    h(P.Text as never, { style: tone === 'error' ? s.error : s.body }, text),
    children,
  );
}

/** A status mark: a ring while printing, else a dot in the status colour. */
export function Mark({ mark, progressPct, testID }: { mark: StatusMark; progressPct?: number; testID?: string }): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const { color } = useTheme();
  if (mark === 'printing') {
    return h(P.View as never, { testID, accessible: false }, h(Ring, { primitives: P, progress: (progressPct ?? 0) / 100, color: color.accent, track: color.track }));
  }
  const fill = mark === 'ready' ? color.ready : mark === 'needs_you' ? color.needsYou : mark === 'offline' ? color.offline : color.accent;
  return h(P.View as never, { testID, accessible: false, style: { width: 8, height: 8, borderRadius: 4, backgroundColor: fill } });
}

/** A row that opens something: an icon in a soft square, a title, one muted line, then a badge or a chevron. */
export function LinkRow({
  testID,
  label,
  detail,
  icon,
  mark,
  badge,
  last,
  onPress,
}: {
  testID: string;
  label: string;
  detail?: string;
  icon?: IconName;
  /** A status mark before the line (Printers). */
  mark?: { mark: StatusMark; progressPct?: number };
  /** A number that needs this person (Jobs). */
  badge?: number;
  /** No hairline under the last row. */
  last?: boolean;
  onPress: () => void;
}): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const { styles: s, color } = useTheme();
  return h(
    P.Pressable as never,
    {
      testID,
      role: 'button',
      accessibilityLabel: [label, detail, badge ? `${badge} need you` : undefined].filter(Boolean).join(', '),
      style: pressable({ ...s.row, minHeight: 64, ...(last ? { borderBottomWidth: 0 } : {}) }),
      onPress,
    },
    icon
      ? h(
          P.View as never,
          { accessible: false, style: { width: 40, height: 40, borderRadius: 12, backgroundColor: color.tile, alignItems: 'center', justifyContent: 'center' } },
          h(Icon, { primitives: P, name: icon, size: 22, color: color.text, strokeWidth: 1.8 }),
        )
      : null,
    h(
      P.View as never,
      { style: { flex: 1, gap: 2 } },
      h(P.Text as never, { style: s.strong }, label),
      detail
        ? h(
            P.View as never,
            { style: s.inline },
            mark ? h(Mark, { mark: mark.mark, progressPct: mark.progressPct }) : null,
            h(P.Text as never, { testID: `${testID}:detail`, style: s.secondary }, detail),
          )
        : null,
    ),
    badge && badge > 0
      ? h(
          P.View as never,
          { testID: `${testID}:badge`, style: { minWidth: 24, height: 24, paddingHorizontal: 7, borderRadius: 12, backgroundColor: color.accent, alignItems: 'center', justifyContent: 'center' } },
          h(P.Text as never, { style: { ...s.meta, color: color.onAccent, fontWeight: '600' } }, String(badge)),
        )
      : h(Icon, { primitives: P, name: 'forward', size: 18, color: color.chevron }),
  );
}

/** A small muted heading over a group (`Up next`, `Waiting for approval`). */
export function GroupLabel({ text, testID }: { text: string; testID?: string }): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const { styles: s } = useTheme();
  return h(P.Text as never, { testID, style: { ...s.label, marginTop: SPACE.s }, role: 'header' }, text);
}

/**
 * A full screen under the header (the menu's screens, a printer's page):
 * Back and a title on top, the content scrolling, and an optional footer
 * (the one primary action) at the bottom within thumb reach.
 */
export function Screen({
  testID,
  title,
  onBack,
  backLabel = 'Back',
  right,
  footer,
  children,
  onTitle,
}: {
  testID: string;
  title: string;
  onBack: () => void;
  backLabel?: string;
  /** Beside the title (a printer page's Stop). */
  right?: ReactNode;
  footer?: ReactNode;
  children?: ReactNode;
  /** A tap on the title (a printer page's name opens Rename). */
  onTitle?: { testID: string; label: string; onPress: () => void };
}): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const { styles: s, color } = useTheme();
  const heading = h(P.Text as never, { style: onTitle ? s.title : { ...s.title, flex: 1 }, role: 'header', numberOfLines: 1 }, title);
  return h(
    P.View as never,
    { testID: `${testID}:screen`, style: { flex: 1, backgroundColor: color.surface } },
    h(
      P.View as never,
      { style: { ...s.inline, paddingHorizontal: SPACE.m, paddingTop: SPACE.s, paddingBottom: SPACE.xs } },
      h(IconButton, { testID: 'back', icon: 'back', label: backLabel, onPress: onBack }),
      onTitle
        ? h(
            P.Pressable as never,
            {
              testID: onTitle.testID,
              role: 'button',
              accessibilityLabel: onTitle.label,
              style: pressable({ flex: 1, minHeight: TOUCH.min, justifyContent: 'center' }),
              onPress: onTitle.onPress,
            },
            heading,
          )
        : heading,
      right ?? null,
    ),
    h(
      P.ScrollView as never,
      { testID, style: { flex: 1 }, contentContainerStyle: { gap: SPACE.l, paddingHorizontal: SPACE.xl, paddingTop: SPACE.s, paddingBottom: SPACE.xxl } },
      children,
    ),
    footer ? h(P.View as never, { style: { paddingHorizontal: SPACE.xl, paddingTop: SPACE.s, paddingBottom: SPACE.xl, gap: SPACE.s } }, footer) : null,
  );
}

/**
 * A sheet that slides up from the bottom over a scrim (the Stop sheet). ×,
 * a tap on the scrim or Android's Back closes it.
 */
export function BottomSheet({
  testID,
  title,
  onClose,
  children,
}: {
  testID: string;
  title: string;
  onClose: () => void;
  children?: ReactNode;
}): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const { styles: s, color } = useTheme();
  // The Modal is its own window: keep the sheet above the navigation bar.
  const insets = useInsets();
  return h(
    P.Modal as never,
    { visible: true, transparent: true, animationType: 'slide', onRequestClose: onClose, statusBarTranslucent: true },
    h(
      P.View as never,
      { testID: `${testID}:sheet`, style: { flex: 1, justifyContent: 'flex-end', backgroundColor: color.scrim } },
      h(P.Pressable as never, { testID: `${testID}:scrim`, accessibilityLabel: 'Close', style: { flex: 1, minHeight: TOUCH.min, minWidth: TOUCH.min }, onPress: onClose }),
      h(
        P.View as never,
        { style: { ...s.sheet, paddingBottom: SPACE.xxl + insets.bottom }, accessibilityViewIsModal: true },
        h(P.View as never, { style: s.handle, accessible: false }),
        h(
          P.View as never,
          { style: { ...s.inline, justifyContent: 'space-between' } },
          h(P.Text as never, { style: s.title, role: 'header' }, title),
          h(IconButton, { testID: 'back', icon: 'close', label: 'Close', variant: 'tile', onPress: onClose }),
        ),
        h(P.ScrollView as never, { testID, contentContainerStyle: { gap: SPACE.m } }, children),
      ),
    ),
  );
}
