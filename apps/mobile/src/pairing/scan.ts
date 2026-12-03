// Scanning the pairing QR code without Google (ADR-0051; app-ui.md, "The
// pairing screen"): the camera takes a small still now and then, our ZXing
// module (modules/refab-qr-scan) reads it on the phone and deletes it, and
// the first text found goes to the pairing screen. Pure: the camera, the
// decoder and the clock come in, so tests drive it with fakes;
// src/native/platform.ts gives it the real ones.

/** How long the loop waits between two stills that held no code. */
export const SCAN_INTERVAL_MS = 400;
/** How long it waits after passing a code on, before scanning again (a refused code is not retried at once). */
export const RESCAN_AFTER_MS = 2500;
/** The shortest long edge a scan still is taken at: enough for the tray's code across a room's width of screen. */
export const SCAN_MIN_LONG_EDGE = 1280;

export interface StillScanner {
  /** Takes a still: its `file://` URI, or undefined when the camera is not ready. */
  takeStill(): Promise<string | undefined>;
  /** The QR code's text in the still, or null; the still is deleted either way. */
  decode(uri: string): Promise<string | null>;
  /** A code was read. */
  onScanned(text: string): void;
  wait(ms: number): Promise<void>;
}

/** Starts scanning; the function it returns stops it (the camera closed). */
export function startStillScan(scanner: StillScanner): () => void {
  let running = true;
  void (async () => {
    while (running) {
      let found: string | null = null;
      try {
        const uri = await scanner.takeStill();
        if (uri !== undefined) found = await scanner.decode(uri);
      } catch {
        // A still that fails (the camera busy or closing, an unreadable picture) is skipped.
      }
      if (!running) break;
      if (found !== null) {
        scanner.onScanned(found);
        await scanner.wait(RESCAN_AFTER_MS);
      } else {
        await scanner.wait(SCAN_INTERVAL_MS);
      }
    }
  })();
  return () => {
    running = false;
  };
}

/**
 * The picture size for scan stills (`"1280x960"`, as expo-camera lists
 * them): the smallest whose long edge is at least `SCAN_MIN_LONG_EDGE`, so
 * each still is quick to take and read; else the largest offered; none when
 * the camera lists no size (it then takes its default).
 */
export function chooseScanPictureSize(sizes: readonly string[]): string | undefined {
  let smallest: { size: string; pixels: number } | undefined;
  let largest: { size: string; pixels: number } | undefined;
  for (const size of sizes) {
    const m = /^(\d+)x(\d+)$/.exec(size.trim());
    if (!m) continue;
    const w = Number(m[1]);
    const h = Number(m[2]);
    const pixels = w * h;
    if (!largest || pixels > largest.pixels) largest = { size: m[0], pixels };
    if (Math.max(w, h) >= SCAN_MIN_LONG_EDGE && (!smallest || pixels < smallest.pixels)) smallest = { size: m[0], pixels };
  }
  return (smallest ?? largest)?.size;
}
