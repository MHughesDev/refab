// The JS side of the pinned HTTPS module, against a fake native module.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createPinnedTransport } from '../src/api/native-transport.ts';
import type { NativeSocketEvent, PinnedHttpNative } from '../src/api/native-transport.ts';
import { TransportError } from '../src/api/transport.ts';
const PC_FINGERPRINT = '5e'.repeat(32);

class FakeNative implements PinnedHttpNative {
  calls: unknown[][] = [];
  reject: { code: string } | undefined;
  private listener: ((e: NativeSocketEvent) => void) | undefined;

  async request(...args: [string, string, Record<string, string>, string | null, string]) {
    this.calls.push(['request', ...args]);
    if (this.reject) throw Object.assign(new Error('native failure with https://192.168.1.20/v1/secrets'), this.reject);
    return { status: 200, body: '{"ok":true}' };
  }
  async upload(...args: [string, Record<string, string>, string, string, string]) {
    this.calls.push(['upload', ...args]);
    return { status: 201, body: '{}' };
  }
  openSocket(...args: [string, string, Record<string, string>, string]) {
    this.calls.push(['openSocket', ...args]);
  }
  sendSocket(...args: [string, string]) {
    this.calls.push(['sendSocket', ...args]);
    return true;
  }
  closeSocket(socketId: string) {
    this.calls.push(['closeSocket', socketId]);
  }
  addListener(_event: 'onSocketEvent', listener: (e: NativeSocketEvent) => void) {
    this.listener = listener;
    return { remove: () => undefined };
  }
  emit(e: NativeSocketEvent) {
    this.listener?.(e);
  }
}

test('pinned transport: every request carries the pinned fingerprint to the native client', async () => {
  const native = new FakeNative();
  const t = createPinnedTransport(native);
  const res = await t.request({ method: 'GET', url: 'https://192.168.1.20:47101/v1/printers', headers: { A: 'b' }, fingerprint: PC_FINGERPRINT });
  assert.deepEqual(res, { status: 200, body: '{"ok":true}' });
  assert.deepEqual(native.calls[0], ['request', 'GET', 'https://192.168.1.20:47101/v1/printers', { A: 'b' }, null, PC_FINGERPRINT]);
  await t.upload({ url: 'https://192.168.1.20:47101/v1/files?kind=gcode&name=a.gcode', headers: {}, fileUri: 'content://x', contentType: 'text/x.gcode', fingerprint: PC_FINGERPRINT });
  assert.equal(native.calls[1][5], PC_FINGERPRINT);
});

test('pinned transport: refuses to call without a pin, or over plain HTTP', async () => {
  const native = new FakeNative();
  const t = createPinnedTransport(native);
  for (const fingerprint of ['', 'abc', PC_FINGERPRINT.toUpperCase(), `${PC_FINGERPRINT}0`]) {
    await assert.rejects(t.request({ method: 'GET', url: 'https://192.168.1.20:47101/v1/me', headers: {}, fingerprint }), TransportError);
  }
  await assert.rejects(t.request({ method: 'GET', url: 'http://192.168.1.20:47101/v1/me', headers: {}, fingerprint: PC_FINGERPRINT }), TransportError);
  assert.throws(() => t.openSocket({ url: 'ws://192.168.1.20:47101/v1/app/socket', headers: {}, fingerprint: PC_FINGERPRINT }, { onOpen() {}, onMessage() {}, onClose() {} }));
  assert.equal(native.calls.length, 0, 'nothing reached the native client');
});

test('pinned transport: native error codes become transport errors without the request in the message', async () => {
  const native = new FakeNative();
  const t = createPinnedTransport(native);
  for (const [code, kind] of [['ERR_CERT_MISMATCH', 'certificate_mismatch'], ['ERR_UNREACHABLE', 'unreachable'], ['ERR_TIMEOUT', 'timeout'], ['ERR_WHATEVER', 'failed']]) {
    native.reject = { code };
    await assert.rejects(
      t.request({ method: 'GET', url: 'https://192.168.1.20:47101/v1/me', headers: { Authorization: 'Bearer rfp.x.y' }, fingerprint: PC_FINGERPRINT }),
      (e: unknown) => e instanceof TransportError && e.kind === kind && !e.message.includes('rfp.') && !e.message.includes('/v1/'),
    );
  }
});

test('pinned transport: socket events reach the right socket', async () => {
  const native = new FakeNative();
  const t = createPinnedTransport(native);
  const seen: string[] = [];
  const s1 = t.openSocket({ url: 'wss://192.168.1.20:47101/v1/app/socket', headers: {}, fingerprint: PC_FINGERPRINT }, {
    onOpen: () => seen.push('open1'),
    onMessage: m => seen.push(`msg1:${m}`),
    onClose: (code, failure) => seen.push(`close1:${code}:${failure?.kind ?? ''}`),
  });
  t.openSocket({ url: 'wss://192.168.1.20:47101/v1/app/socket', headers: {}, fingerprint: PC_FINGERPRINT }, {
    onOpen: () => seen.push('open2'),
    onMessage: () => seen.push('msg2'),
    onClose: () => seen.push('close2'),
  });
  native.emit({ socketId: 's1', type: 'open' });
  native.emit({ socketId: 's1', type: 'message', text: 'hi' });
  s1.send('out');
  native.emit({ socketId: 's2', type: 'failed', error: 'ERR_CERT_MISMATCH' });
  native.emit({ socketId: 's1', type: 'failed', error: 'ERR_UNREACHABLE', code: 1006 });
  native.emit({ socketId: 's1', type: 'message', text: 'late' });
  assert.deepEqual(seen, ['open1', 'msg1:hi', 'close2', 'close1:1006:unreachable']);
  assert.deepEqual(native.calls.filter(c => c[0] === 'sendSocket'), [['sendSocket', 's1', 'out']]);
});
