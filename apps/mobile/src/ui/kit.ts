// Shared pieces of the app's own screens. Like the A2UI renderer, the
// screens draw with injected host components (React Native's on the device,
// string host types under Node in tests), so every screen runs in tests.

import { createContext, createElement, useContext } from 'react';
import type { ComponentType, ReactNode } from 'react';
import type { NativePrimitives } from '#a2ui';
import type { PinnedTransport } from '../api/transport.ts';
import type { SecureStorage } from '../pairing/store.ts';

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
  /** The name the tray lists this phone under, before the person edits it. */
  defaultPhoneName: string;
  /** Milliseconds since the epoch. */
  now: () => number;
  /** How often the frame (chips, banner, Stop) reads the API again, in milliseconds; 0: never (tests). */
  refreshMs?: number;
}

export const PlatformContext = createContext<Platform | null>(null);

export function usePlatform(): Platform {
  const p = useContext(PlatformContext);
  if (!p) throw new Error('App screens render inside PlatformContext.');
  return p;
}

// The look (app-ui.md, "Look"): the system font in two sizes, one accent for
// the single primary action on a screen, red only for Stop and the kill
// switch, everything else neutral grey; hairline dividers, no card borders,
// shadows, gradients, icons or images.
export const colors = {
  text: '#101828',
  muted: '#667085',
  divider: '#EAECF0',
  fill: '#F2F4F7',
  page: '#FFFFFF',
  accent: '#1D4ED8',
  danger: '#B42318',
};

const BODY = 16;
const HEADING = 20;
const HAIRLINE = 0.5;

export const styles = {
  page: { flex: 1, backgroundColor: colors.page, paddingHorizontal: 16, paddingVertical: 12, gap: 12 },
  /** A block of content: separated by a hairline, never boxed. */
  section: { paddingVertical: 12, gap: 12, borderBottomWidth: HAIRLINE, borderColor: colors.divider },
  heading: { fontSize: HEADING, fontWeight: '600', color: colors.text },
  body: { fontSize: BODY, color: colors.text },
  strong: { fontSize: BODY, fontWeight: '600', color: colors.text },
  detail: { fontSize: BODY, color: colors.muted },
  /** Something went wrong: plain text, said in words, not in red. */
  error: { fontSize: BODY, fontWeight: '600', color: colors.text },
  notice: { padding: 12, borderRadius: 8, backgroundColor: colors.fill },
  row: { flexDirection: 'row', alignItems: 'center', gap: 12 },
  input: { borderBottomWidth: HAIRLINE, borderColor: colors.muted, paddingVertical: 8, fontSize: BODY, color: colors.text },
  primary: { paddingVertical: 12, paddingHorizontal: 16, borderRadius: 8, backgroundColor: colors.accent, alignItems: 'center' },
  secondary: { paddingVertical: 12, paddingHorizontal: 16, borderRadius: 8, backgroundColor: colors.fill, alignItems: 'center' },
  danger: { paddingVertical: 12, paddingHorizontal: 16, borderRadius: 8, backgroundColor: colors.danger, alignItems: 'center' },
  /** A row that opens something: text only, a hairline under it. */
  link: { paddingVertical: 14, borderBottomWidth: HAIRLINE, borderColor: colors.divider },
  buttonText: { fontSize: BODY, color: '#FFFFFF', fontWeight: '600' },
  secondaryText: { fontSize: BODY, color: colors.text, fontWeight: '600' },
} as const;

/** The press event a React Native `Pressable` passes to `onPress`. */
export interface PressEvent {
  nativeEvent?: unknown;
}

export function Button({
  testID,
  label,
  tone,
  disabled,
  onPress,
}: {
  testID: string;
  label: string;
  tone: 'primary' | 'secondary' | 'danger';
  disabled?: boolean;
  onPress: (event: PressEvent) => void;
}): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  return h(
    P.Pressable as never,
    {
      testID,
      role: 'button',
      accessibilityLabel: label,
      accessibilityState: { disabled: !!disabled },
      disabled: !!disabled,
      style: styles[tone],
      onPress,
    },
    h(P.Text as never, { style: tone === 'secondary' ? styles.secondaryText : styles.buttonText }, label),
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
  return h(
    P.Pressable as never,
    { testID, role: 'checkbox', accessibilityLabel: label, accessibilityState: { checked }, style: styles.row, onPress: () => onChange(!checked) },
    h(P.Text as never, { accessible: false, style: styles.body }, checked ? '☑' : '☐'),
    h(P.Text as never, { accessible: false, style: styles.body }, label),
  );
}

export function Notice({ testID, text, tone }: { testID: string; text: string; tone?: 'warn' | 'error' }): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  return h(
    P.View as never,
    { testID, style: styles.notice, accessibilityLiveRegion: 'polite', role: 'alert' },
    h(P.Text as never, { style: tone === 'error' ? styles.error : styles.body }, text),
  );
}

/** A row that opens a screen or a sheet (a menu entry, a printer, a licence link). */
export function LinkRow({
  testID,
  label,
  detail,
  onPress,
}: {
  testID: string;
  label: string;
  detail?: string;
  onPress: () => void;
}): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  return h(
    P.Pressable as never,
    { testID, role: 'button', accessibilityLabel: detail ? `${label}, ${detail}` : label, style: styles.link, onPress },
    h(P.Text as never, { style: styles.body }, label),
    detail ? h(P.Text as never, { style: styles.detail }, detail) : null,
  );
}

/** A screen or sheet under the header: a heading and Back. */
export function Sheet({
  testID,
  title,
  onBack,
  children,
}: {
  testID: string;
  title: string;
  onBack: () => void;
  children?: ReactNode;
}): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  return h(
    P.ScrollView as never,
    { testID, style: { flex: 1 }, contentContainerStyle: { gap: 12, paddingBottom: 24 } },
    h(
      P.View as never,
      { style: styles.row },
      h(Button, { testID: 'back', label: 'Back', tone: 'secondary', onPress: onBack }),
      h(P.Text as never, { style: styles.heading, role: 'header' }, title),
    ),
    children,
  );
}
