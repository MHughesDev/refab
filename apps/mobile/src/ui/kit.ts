// Shared pieces of the app's own screens. Like the A2UI renderer, the
// screens draw with injected host components (React Native's on the device,
// string host types under Node in tests), so every screen runs in tests.

import { createContext, createElement, useContext } from 'react';
import type { ComponentType } from 'react';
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
  /** How often the status strip refreshes, in milliseconds. */
  refreshMs?: number;
}

export const PlatformContext = createContext<Platform | null>(null);

export function usePlatform(): Platform {
  const p = useContext(PlatformContext);
  if (!p) throw new Error('App screens render inside PlatformContext.');
  return p;
}

export const colors = {
  text: '#101828',
  muted: '#475467',
  border: '#D0D5DD',
  surface: '#FFFFFF',
  page: '#F2F4F7',
  primary: '#1D4ED8',
  danger: '#B42318',
  warn: '#B54708',
  warnBg: '#FFFAEB',
  ok: '#067647',
};

export const styles = {
  page: { flex: 1, backgroundColor: colors.page, padding: 16, gap: 12 },
  card: { padding: 12, borderRadius: 12, borderWidth: 1, borderColor: colors.border, backgroundColor: colors.surface, gap: 8 },
  title: { fontSize: 20, fontWeight: '700', color: colors.text },
  heading: { fontSize: 16, fontWeight: '600', color: colors.text },
  body: { fontSize: 15, color: colors.text },
  detail: { fontSize: 13, color: colors.muted },
  error: { fontSize: 14, color: colors.danger },
  notice: { padding: 12, borderRadius: 8, backgroundColor: colors.warnBg, borderWidth: 1, borderColor: '#FEC84B' },
  row: { flexDirection: 'row', alignItems: 'center', gap: 8 },
  input: { borderWidth: 1, borderColor: colors.border, borderRadius: 8, padding: 10, fontSize: 16, backgroundColor: colors.surface },
  primary: { padding: 12, borderRadius: 8, backgroundColor: colors.primary, alignItems: 'center' },
  secondary: { padding: 12, borderRadius: 8, borderWidth: 1, borderColor: colors.border, alignItems: 'center', backgroundColor: colors.surface },
  danger: { padding: 12, borderRadius: 8, backgroundColor: colors.danger, alignItems: 'center' },
  buttonText: { color: '#FFFFFF', fontWeight: '600' },
  secondaryText: { color: colors.text, fontWeight: '600' },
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
