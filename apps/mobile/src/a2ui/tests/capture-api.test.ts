// The design cards' API in the app (src/capture/api.ts) over the real pinned
// transport and downloader, against a fake native module: photos go only to
// the paired PC, over the pinned connection, with the phone's credential.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createPinnedTransport } from '../../api/native-transport.ts';
import type { NativeSocketEvent, PinnedHttpNative } from '../../api/native-transport.ts';
import { TransportError } from '../../api/transport.ts';
import { RefabDesignApi } from '../../capture/api.ts';
import { base64ToBytes } from '../../capture/base64.ts';
import { createPinnedDownloader } from '../../capture/downloader.ts';
import { createDesignKit } from '../../capture/index.ts';
import type { PinnedDownloadNative } from '../../capture/downloader.ts';
import { HumanOnlyGate, userActivationFromPress } from '../core/human-only.ts';
import { RecordingHumanOnlyApi } from './support/mocks.ts';
import { photoAt } from './support/design-fixtures.ts';

const FINGERPRINT = '5e'.repeat(32);
const CREDENTIAL = `rfp.ph_1.${'ab'.repeat(32)}`;
const PAIRED = { host: '192.168.1.20', port: 47101, fingerprint: FINGERPRINT, phoneId: 'ph_1', credential: CREDENTIAL };
const BASE = 'https://192.168.1.20:47101';

type Answer = { status: number; body: string };

class FakeNative implements PinnedHttpNative, PinnedDownloadNative {
  calls: unknown[][] = [];
  answers: Answer[] = [];
  downloads: { status: number; body: string; base64: string | null }[] = [];
  reject?: { code: string };

  private next(): Answer {
    return this.answers.shift() ?? { status: 200, body: '{}' };
  }
  async request(...args: [string, string, Record<string, string>, string | null, string]) {
    this.calls.push(['request', ...args]);
    return this.next();
  }
  async upload(...args: [string, Record<string, string>, string, string, string]) {
    this.calls.push(['upload', ...args]);
    return this.next();
  }
  async download(...args: [string, Record<string, string>, string, number]) {
    this.calls.push(['download', ...args]);
    if (this.reject) throw Object.assign(new Error(`failed ${args[0]}`), this.reject);
    return this.downloads.shift() ?? { status: 200, body: '', base64: '' };
  }
  openSocket(...args: unknown[]) {
    this.calls.push(['openSocket', ...args]);
  }
  sendSocket(...args: unknown[]) {
    this.calls.push(['sendSocket', ...args]);
    return true;
  }
  closeSocket(socketId: string) {
    this.calls.push(['closeSocket', socketId]);
  }
  addListener(_event: 'onSocketEvent', _listener: (e: NativeSocketEvent) => void) {
    return { remove: () => undefined };
  }
}

function setup(): { native: FakeNative; api: RefabDesignApi } {
  const native = new FakeNative();
  const api = new RefabDesignApi(createPinnedTransport(native), createPinnedDownloader(native), PAIRED);
  return { native, api };
}

test('photos_upload_over_paired_connection_only: a photo is streamed from its local file to the paired PC, pinned, with the credential', async () => {
  const { native, api } = setup();
  native.answers.push({ status: 201, body: JSON.stringify({ photo: { file_id: 'fil_ph1', index: 1, width_px: 4000, height_px: 3000 }, photos: 1 }) });
  const photo = await api.uploadPhoto('dsn_1', photoAt(1, 0, 30));
  assert.deepEqual(photo, { file_id: 'fil_ph1', index: 1, width_px: 4000, height_px: 3000 });
  assert.deepEqual(native.calls, [
    [
      'upload',
      `${BASE}/v1/designs/dsn_1/photos`,
      { Accept: 'application/json', Authorization: `Bearer ${CREDENTIAL}` },
      'file:///cache/photo-1.jpg',
      'image/jpeg',
      FINGERPRINT,
    ],
  ]);
  // Nothing else: no socket, no other host, the bytes never in JS.
  assert.equal(native.calls.some(c => c[0] === 'openSocket' || c[0] === 'sendSocket'), false);
});

test('photos_upload_over_paired_connection_only: only a photo file on this phone is sent', async () => {
  const { native, api } = setup();
  for (const uri of ['https://example.com/a.jpg', 'http://192.168.1.20/a.jpg', 'data:image/jpeg;base64,AAAA', '/sdcard/a.jpg']) {
    await assert.rejects(api.uploadPhoto('dsn_1', { uri, width: 4000, height: 3000 }), /taken on this phone/);
  }
  assert.deepEqual([...native.calls], []);
});

test('photos_upload_over_paired_connection_only: the upload refuses a missing pin or plain HTTP, and says why the PC refused', async () => {
  const native = new FakeNative();
  const unpinned = new RefabDesignApi(createPinnedTransport(native), createPinnedDownloader(native), { ...PAIRED, fingerprint: 'not-a-pin' });
  await assert.rejects(unpinned.uploadPhoto('dsn_1', photoAt(1, 0, 30)), /reach your PC/);
  await assert.rejects(unpinned.fileBytes('fil_glb', 1000), /reach your PC/);
  assert.deepEqual([...native.calls], []);

  const { native: n2, api } = setup();
  n2.answers.push({ status: 409, body: JSON.stringify({ error: { code: 'not_capturing', message: 'The design is not capturing.' } }) });
  await assert.rejects(api.uploadPhoto('dsn_1', photoAt(1, 0, 30)), { code: 'not_capturing', status: 409 });
});

test('photos_upload_over_paired_connection_only: the gate runs the camera then the pinned upload, from a tap only', async () => {
  const native = new FakeNative();
  native.answers.push({ status: 201, body: JSON.stringify({ photo: { file_id: 'fil_ph1', index: 1, width_px: 4000, height_px: 3000 }, photos: 1 }) });
  const gate = new HumanOnlyGate(new RecordingHumanOnlyApi(), Date.now, createDesignKit({ transport: createPinnedTransport(native), downloader: createPinnedDownloader(native), paired: PAIRED }));
  let taken = 0;
  const take = async () => {
    taken += 1;
    return photoAt(1, 0, 30);
  };
  await assert.rejects(gate.run('uploadPhoto', { designId: 'dsn_1', take }, undefined));
  assert.equal(taken, 0);
  assert.deepEqual([...native.calls], []);
  await gate.run('uploadPhoto', { designId: 'dsn_1', take }, userActivationFromPress({ nativeEvent: {} }));
  assert.equal(taken, 1);
  assert.equal(native.calls.length, 1);
  assert.equal(native.calls[0][0], 'upload');
});

test('design api: reads, the person\'s changes and the downloads go to the right routes', async () => {
  const { native, api } = setup();
  native.answers.push(
    { status: 200, body: JSON.stringify({ design: { design_id: 'dsn_1' }, version: null }) },
    { status: 200, body: JSON.stringify({ version: { version_id: 'dsv_3' } }) },
    { status: 200, body: JSON.stringify({ photos: [] }) },
    { status: 200, body: JSON.stringify({ designs: [{ source: 'photos', capture: { scale_bar_mm: null } }, { source: 'description', capture: null }] }) },
    { status: 200, body: JSON.stringify({ designs: [{ source: 'photos', capture: { scale_bar_mm: 99.5 } }] }) },
    { status: 200, body: JSON.stringify({ photos: 3 }) },
    { status: 202, body: JSON.stringify({ design: {} }) },
    { status: 200, body: JSON.stringify({ design: {}, version: {} }) },
  );
  native.downloads.push(
    { status: 200, body: '', base64: 'Z2xURgI=' },
    { status: 200, body: '', base64: 'iVBORw==' },
    { status: 200, body: '', base64: 'JVBERi0=' },
    { status: 404, body: JSON.stringify({ error: { code: 'not_found', message: 'No such file.' } }), base64: null },
  );
  await api.getDesign('dsn_1');
  assert.equal((await api.getDesignVersion('dsv_3')).version_id, 'dsv_3');
  await api.listPhotos('dsn_1');
  assert.equal(await api.hasFinishedCapture(), false);
  assert.equal(await api.hasFinishedCapture(), true);
  await api.removePhoto('dsn_1', 'fil_ph1');
  await api.finishCapture('dsn_1', 99.5);
  await api.approveDesign('dsv_3');
  assert.deepEqual(new TextDecoder().decode(await api.fileBytes('fil_glb', 32 * 1024 * 1024)), 'glTF\u0002');
  assert.equal(await api.renderUri('fil_iso'), 'data:image/png;base64,iVBORw==');
  assert.equal(await api.scaleCardPdf('letter'), 'JVBERi0=');
  await assert.rejects(api.fileBytes('fil_gone', 1000), { code: 'not_found' });
  const requests = native.calls.filter(c => c[0] === 'request').map(c => [c[1], c[2], c[4]]);
  assert.deepEqual(requests, [
    ['GET', `${BASE}/v1/designs/dsn_1`, null],
    ['GET', `${BASE}/v1/design-versions/dsv_3`, null],
    ['GET', `${BASE}/v1/designs/dsn_1/photos`, null],
    ['GET', `${BASE}/v1/designs?state=all&limit=200`, null],
    ['GET', `${BASE}/v1/designs?state=all&limit=200`, null],
    ['DELETE', `${BASE}/v1/designs/dsn_1/photos/fil_ph1`, null],
    ['POST', `${BASE}/v1/designs/dsn_1/capture/finish`, '{"scale_bar_mm":99.5}'],
    ['POST', `${BASE}/v1/design-versions/dsv_3/approve`, '{}'],
  ]);
  for (const c of native.calls) {
    assert.equal(c[c[0] === 'download' ? 3 : 5], FINGERPRINT, 'every call is pinned');
    assert.equal((c[c[0] === 'request' ? 3 : 2] as Record<string, string>).Authorization, `Bearer ${CREDENTIAL}`);
  }
  const downloads = native.calls.filter(c => c[0] === 'download').map(c => [c[1], c[4]]);
  assert.deepEqual(downloads, [
    [`${BASE}/v1/files/fil_glb/content`, 32 * 1024 * 1024],
    [`${BASE}/v1/files/fil_iso/content`, 8 * 1024 * 1024],
    [`${BASE}/v1/scale-card.pdf?paper=letter`, 8 * 1024 * 1024],
    [`${BASE}/v1/files/fil_gone/content`, 1000],
  ]);
  // The credential stays out of anything printed.
  assert.equal(JSON.stringify(api).includes(CREDENTIAL), false);
});

test('design api: a download needs a pin, https and a limit; a native failure never carries the URL', async () => {
  const native = new FakeNative();
  const d = createPinnedDownloader(native);
  await assert.rejects(d.download({ url: `${BASE}/x`, headers: {}, fingerprint: 'nope', maxBytes: 10 }), TransportError);
  await assert.rejects(d.download({ url: 'http://192.168.1.20:47101/x', headers: {}, fingerprint: FINGERPRINT, maxBytes: 10 }), TransportError);
  await assert.rejects(d.download({ url: `${BASE}/x`, headers: {}, fingerprint: FINGERPRINT, maxBytes: 0 }), TransportError);
  assert.deepEqual([...native.calls], []);
  native.reject = { code: 'ERR_CERT_MISMATCH' };
  await assert.rejects(d.download({ url: `${BASE}/v1/files/x/content`, headers: {}, fingerprint: FINGERPRINT, maxBytes: 10 }), (e: TransportError) => {
    assert.equal(e.kind, 'certificate_mismatch');
    assert.equal(e.message.includes('/v1/files'), false);
    return true;
  });
});

test('base64 decoding', () => {
  assert.deepEqual([...base64ToBytes('')], []);
  assert.deepEqual([...base64ToBytes('AA==')], [0]);
  assert.deepEqual([...base64ToBytes('AAE=')], [0, 1]);
  assert.deepEqual([...base64ToBytes('/+8A')], [255, 239, 0]);
  assert.equal(new TextDecoder().decode(base64ToBytes(Buffer.from('Refab scale card v1').toString('base64'))), 'Refab scale card v1');
  assert.throws(() => base64ToBytes('A'));
  assert.throws(() => base64ToBytes('A*=='));
});
