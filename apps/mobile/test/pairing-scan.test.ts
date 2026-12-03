// Scanning the pairing code without Google Play services or ML Kit
// (ADR-0051; app-ui.md, "The pairing screen"). The decoder itself is tested
// on the JVM with an image of a real pairing code
// (modules/refab-qr-scan/android/src/test: pairing_scan_decodes_a_refab_qr,
// run by `just mobile-qr-test` in the android-apk CI job); here, the payload
// that image holds, the scan loop and the build settings.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { parsePairingQr } from '../src/pairing/qr.ts';
import { chooseScanPictureSize, RESCAN_AFTER_MS, SCAN_INTERVAL_MS, startStillScan } from '../src/pairing/scan.ts';
import type { StillScanner } from '../src/pairing/scan.ts';

const app = new URL('../', import.meta.url);
const fixture = new URL('modules/refab-qr-scan/android/src/test/resources/', app);

test('pairing_scan_decodes_a_refab_qr: the test image holds a real pairing payload the app accepts', () => {
  const payload = readFileSync(new URL('pairing-qr.txt', fixture), 'utf8').trim();
  const invite = parsePairingQr(payload);
  assert.equal(invite.host, '192.168.1.20');
  assert.equal(invite.port, 47101);
  assert.match(invite.code, /^[0-9a-f]{32}$/);
  assert.match(invite.fingerprint, /^[0-9a-f]{64}$/);
  // The image's modules are one row per line, square, as the tray's encoder made them.
  const rows = readFileSync(new URL('pairing-qr.modules.txt', fixture), 'utf8').trim().split('\n');
  assert.ok(rows.length >= 21 && (rows.length - 17) % 4 === 0, 'a QR version size');
  for (const row of rows) assert.match(row, new RegExp(`^[01]{${rows.length}}$`));
});

/** A scripted camera and decoder: each still gives the next result; time moves only through `wait`. */
function fakeScanner(results: Array<string | null | Error | undefined>) {
  const log: string[] = [];
  const scanned: string[] = [];
  let stills = 0;
  let resume: (() => void) | undefined;
  const scanner: StillScanner = {
    takeStill: async () => {
      const i = stills++;
      const r = results[i];
      if (r instanceof Error) throw r;
      if (r === undefined && i >= results.length) return new Promise<string>(() => {}); // never: the script is over
      log.push(`still ${i}`);
      return r === undefined ? undefined : `file:///cache/Camera/${i}.jpg`;
    },
    decode: async uri => {
      log.push(`decode ${uri}`);
      const r = results[Number(/(\d+)\.jpg$/.exec(uri)?.[1])];
      return typeof r === 'string' ? r : null;
    },
    onScanned: text => {
      log.push(`scanned ${text}`);
      scanned.push(text);
    },
    wait: ms => {
      log.push(`wait ${ms}`);
      return new Promise<void>(r => {
        resume = r;
      });
    },
  };
  const tick = async (): Promise<void> => {
    for (let i = 0; i < 5; i++) await Promise.resolve();
    const r = resume;
    resume = undefined;
    r?.();
    for (let i = 0; i < 5; i++) await Promise.resolve();
  };
  return { scanner, log, scanned, tick };
}

test('pairing scan: stills without a code are skipped, the first code goes to the screen once, then it waits', async () => {
  const QR = 'refab://pair?v=1&a=192.168.1.20:47101&c=x&f=y';
  const fake = fakeScanner([null, null, QR, null]);
  const stop = startStillScan(fake.scanner);
  for (let i = 0; i < 4; i++) await fake.tick();
  stop();
  assert.deepEqual(fake.scanned, [QR]);
  assert.deepEqual(fake.log.slice(0, 11), [
    'still 0', 'decode file:///cache/Camera/0.jpg', `wait ${SCAN_INTERVAL_MS}`,
    'still 1', 'decode file:///cache/Camera/1.jpg', `wait ${SCAN_INTERVAL_MS}`,
    'still 2', 'decode file:///cache/Camera/2.jpg', `scanned ${QR}`, `wait ${RESCAN_AFTER_MS}`,
    'still 3',
  ]);
});

test('pairing scan: a failed still or a camera that is not ready is skipped, and scanning goes on', async () => {
  const fake = fakeScanner([new Error('camera busy'), undefined, 'code']);
  const stop = startStillScan(fake.scanner);
  for (let i = 0; i < 3; i++) await fake.tick();
  stop();
  assert.deepEqual(fake.scanned, ['code']);
  assert.ok(!fake.log.includes('decode file:///cache/Camera/1.jpg'), 'nothing to decode without a still');
});

test('pairing scan: once the camera closes, a code read in flight is not passed on and no still is taken', async () => {
  let release: ((uri: string) => void) | undefined;
  const scanned: string[] = [];
  let stills = 0;
  const stop = startStillScan({
    takeStill: () => {
      stills++;
      return new Promise<string>(r => {
        release = r;
      });
    },
    decode: async () => 'code',
    onScanned: text => scanned.push(text),
    wait: async () => {},
  });
  await Promise.resolve();
  stop();
  release?.('file:///cache/Camera/0.jpg');
  for (let i = 0; i < 10; i++) await Promise.resolve();
  assert.deepEqual(scanned, []);
  assert.equal(stills, 1);
});

test('pairing scan: stills at the smallest size with a long edge of 1280 px or more, else the largest', () => {
  assert.equal(chooseScanPictureSize(['4032x3024', '1920x1080', '1280x960', '640x480']), '1280x960');
  assert.equal(chooseScanPictureSize(['4032x3024', '1920x1080', '1600x1200']), '1600x1200');
  assert.equal(chooseScanPictureSize(['640x480', '1024x768', 'junk']), '1024x768');
  assert.equal(chooseScanPictureSize([]), undefined);
});

test('no Google scanners in the build: expo-camera\'s barcode and document scanners are off', () => {
  const config = JSON.parse(readFileSync(new URL('app.json', app), 'utf8')) as {
    expo: { plugins: Array<string | [string, Record<string, unknown>]> };
  };
  const camera = config.expo.plugins.find(p => Array.isArray(p) && p[0] === 'expo-camera') as [string, Record<string, unknown>];
  assert.equal(camera[1].barcodeScannerEnabled, false);
  assert.ok(config.expo.plugins.includes('./plugins/with-no-google-scanners.cjs'));
  // expo-camera's prebuilt package (its local-maven-repo POM) lists ML Kit and
  // Play services as runtime dependencies whatever the Gradle properties say;
  // only a build from source reads them, so autolinking must build it.
  const pkg = JSON.parse(readFileSync(new URL('package.json', app), 'utf8')) as {
    expo?: { autolinking?: { android?: { buildFromSource?: string[] } } };
  };
  assert.ok(
    pkg.expo?.autolinking?.android?.buildFromSource?.some(r => new RegExp(`^(?:${r})$`).test('expo-camera')),
    'expo-camera must be built from source on Android',
  );

  const require = createRequire(import.meta.url);
  const plugin = require('../plugins/with-no-google-scanners.cjs') as {
    setNoGoogleScanners(entries: Array<{ type: string; key?: string; value?: string }>): Array<{ type: string; key?: string; value?: string }>;
  };
  const out = plugin.setNoGoogleScanners([
    { type: 'comment', value: 'kept' },
    { type: 'property', key: 'hermesEnabled', value: 'true' },
    { type: 'property', key: 'expo.camera.barcode-scanner-enabled', value: 'true' },
  ]);
  const props = Object.fromEntries(out.filter(e => e.type === 'property').map(e => [e.key, e.value]));
  assert.deepEqual(props, {
    hermesEnabled: 'true',
    'expo.camera.barcode-scanner-enabled': 'false',
    'expo.camera.document-scanner-enabled': 'false',
  });
  assert.equal(out.filter(e => e.key === 'expo.camera.barcode-scanner-enabled').length, 1);
  assert.ok(out.some(e => e.type === 'comment'));
});

test('no Google scanners in the app code: nothing uses expo-camera\'s barcode or document scanning', () => {
  for (const file of ['src/native/platform.ts', 'src/capture/device.ts']) {
    const source = readFileSync(new URL(file, app), 'utf8');
    assert.doesNotMatch(source, /onBarcodeScanned|barcodeScannerSettings|scanFromURLAsync|scanDocumentAsync|launchScanner/, file);
  }
});
