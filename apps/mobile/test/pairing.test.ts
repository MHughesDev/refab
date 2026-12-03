// Pairing by the tray's QR code and the pinned certificate
// (safety-policy.md "Phone pairing and agent credentials").

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { CertificateMismatchError, RefabClient } from '../src/api/client.ts';
import { joinByQr, PairingRefused } from '../src/pairing/join.ts';
import { parsePairingQr, QrError } from '../src/pairing/qr.ts';
import { PairingStore } from '../src/pairing/store.ts';
import { mountApp, pairedStorage } from '../testkit/app.ts';
import { CREDENTIAL, FakePc, MemoryStorage, OTHER_FINGERPRINT, PAIRING_CODE, PC_FINGERPRINT, PHONE_ID, QR } from '../testkit/fake-pc.ts';
import { fire, flush } from '../testkit/render.ts';

test('join_by_qr_pins_certificate: scanning the tray code pairs, stores the pin and uses only it', async () => {
  const { view, pc, storage } = await mountApp({ paired: false });
  await fire(view.find('pairing:name'), 'onChangeText', 'Ana’s phone');
  await fire(view.find('pairing:scanner'), 'onScanned', QR);
  await flush();

  // The claim went to the address in the code, pinned to the code's fingerprint, with no credential.
  const claim = pc.requests.find(r => r.path === '/v1/pairing/claim');
  assert.ok(claim, 'the claim was sent');
  assert.equal(claim.fingerprint, PC_FINGERPRINT);
  assert.equal(claim.headers.Authorization, undefined);
  assert.deepEqual(JSON.parse(claim.body ?? '{}'), { code: PAIRING_CODE, name: 'Ana’s phone' });

  // The credential and the pin are in secure storage.
  const stored = await new PairingStore(storage).load();
  assert.deepEqual(stored, { host: '192.168.1.20', port: 47101, fingerprint: PC_FINGERPRINT, phoneId: PHONE_ID, credential: CREDENTIAL });

  // The app moved on to the paired screens, and every later call is pinned and authenticated.
  assert.ok(view.find('home'), 'paired screens shown');
  assert.equal(view.find('pairing'), undefined);
  const later = pc.requests.filter(r => r.path !== '/v1/pairing/claim');
  assert.ok(later.length > 0);
  for (const r of later) {
    assert.equal(r.fingerprint, PC_FINGERPRINT, r.path);
    assert.equal(r.headers.Authorization, `Bearer ${CREDENTIAL}`, r.path);
  }
  assert.ok(pc.sockets.length > 0);
  for (const s of pc.sockets) {
    assert.equal(s.fingerprint, PC_FINGERPRINT);
    assert.match(s.url, /^wss:\/\/192\.168\.1\.20:47101\/v1\/app\/socket$/);
  }
  await view.unmount();
});

test('pinned_certificate_mismatch_refuses: pairing with a server whose certificate is not in the code', async () => {
  const pc = new FakePc();
  pc.certificate = OTHER_FINGERPRINT; // someone else answers at that address
  const storage = new MemoryStorage();
  await assert.rejects(joinByQr(QR, 'phone', { transport: pc, store: new PairingStore(storage) }), CertificateMismatchError);
  assert.equal(pc.requests.length, 0, 'nothing was sent past the handshake');
  assert.equal(storage.items.size, 0, 'nothing stored');

  const { view } = await mountApp({ paired: false, pc });
  await fire(view.find('pairing:scanner'), 'onScanned', QR);
  assert.match(view.find('pairing:error') ? view.text() : '', /different certificate/);
  assert.equal(view.find('home'), undefined);
  await view.unmount();
});

test('pinned_certificate_mismatch_refuses: a paired phone never talks to a server with another certificate', async () => {
  const pc = new FakePc();
  const storage = await pairedStorage(pc);
  pc.certificate = OTHER_FINGERPRINT; // the PC's certificate changed, or an impostor
  const { view } = await mountApp({ paired: true, pc, storage });
  assert.equal(pc.requests.length, 0, 'no request reached the server');
  assert.match(view.text(), /different certificate/);
  assert.equal(view.byTestId(/^strip:prn_/).length, 0, 'no printer data shown');

  // The client itself refuses too.
  const client = new RefabClient(pc, (await new PairingStore(storage).load())!);
  await assert.rejects(client.listPrinters(), CertificateMismatchError);
  await view.unmount();
});

test('unpaired_app_shows_only_pairing: no chat, strip, controls or network until paired', async () => {
  const { view, pc } = await mountApp({ paired: false });
  assert.ok(view.find('pairing'));
  for (const id of ['home', 'strip', 'chat', 'safety', 'kill-switch', 'settings', 'notices', 'assistant-settings']) {
    assert.equal(view.find(id), undefined, `${id} must not show before pairing`);
  }
  assert.equal(view.byTestId(/^tab:/).length, 0);
  assert.equal(pc.requests.length, 0, 'an unpaired app sends nothing');
  assert.equal(pc.sockets.length, 0);
  await view.unmount();
});

test('unpaired_app_shows_only_pairing: a phone removed in the tray goes back to pairing and forgets the PC', async () => {
  const pc = new FakePc();
  const storage = await pairedStorage(pc);
  pc.paired = false; // removed in the tray: the credential is refused
  const { view } = await mountApp({ paired: true, pc, storage });
  assert.ok(view.find('pairing'));
  assert.equal(view.find('home'), undefined);
  assert.match(view.text(), /no longer paired/);
  assert.equal(storage.items.size, 0);
  await view.unmount();
});

test('pairing: a used code is refused with a new-code hint', async () => {
  const pc = new FakePc();
  const store = new PairingStore(new MemoryStorage());
  await joinByQr(QR, 'one', { transport: pc, store });
  await assert.rejects(joinByQr(QR, 'two', { transport: pc, store }), (e: unknown) => e instanceof PairingRefused && e.code === 'invalid_code');
});

test('pairing QR: exactly the spec payload', () => {
  assert.deepEqual(parsePairingQr(QR), { host: '192.168.1.20', port: 47101, code: PAIRING_CODE, fingerprint: PC_FINGERPRINT });
  assert.deepEqual(parsePairingQr(`refab://pair?v=1&a=[fd12::1]:47101&c=${PAIRING_CODE}&f=${PC_FINGERPRINT}`).host, 'fd12::1');
  const bad: [string, QrError['problem']][] = [
    ['https://example.com', 'not_refab'],
    [QR.replace('v=1', 'v=2'), 'unsupported_version'],
    [`${QR}&x=1`, 'malformed'],
    [`refab://pair?v=1&c=${PAIRING_CODE}&a=192.168.1.20:47101&f=${PC_FINGERPRINT}`, 'malformed'],
    [QR.replace(PC_FINGERPRINT, PC_FINGERPRINT.toUpperCase()), 'malformed'],
    [QR.replace(PAIRING_CODE, PAIRING_CODE.slice(1)), 'malformed'],
    [QR.replace('192.168.1.20', '8.8.8.8'), 'not_local_network'],
    [QR.replace('192.168.1.20', '127.0.0.1'), 'not_local_network'],
    [QR.replace('192.168.1.20', '169.254.1.1'), 'not_local_network'],
    [QR.replace('192.168.1.20', '100.64.0.1'), 'not_local_network'],
    [QR.replace('192.168.1.20:47101', '[2001:db8::1]:47101'), 'not_local_network'],
    [QR.replace(':47101', ':99999'), 'malformed'],
  ];
  for (const [text, problem] of bad) {
    assert.throws(() => parsePairingQr(text), (e: unknown) => e instanceof QrError && e.problem === problem, text);
  }
});

test('pairing: the credential never appears in logs', async () => {
  const logged: string[] = [];
  const original = { log: console.log, info: console.info, warn: console.warn, error: console.error, debug: console.debug };
  for (const k of Object.keys(original) as (keyof typeof original)[]) {
    console[k] = (...args: unknown[]) => logged.push(args.map(a => (typeof a === 'string' ? a : JSON.stringify(a) ?? String(a))).join(' '));
  }
  try {
    const { view, pc } = await mountApp({ paired: false });
    await fire(view.find('pairing:scanner'), 'onScanned', QR);
    pc.unreachable = true;
    await flush();
    await view.unmount();
    const client = new RefabClient(pc, { host: '192.168.1.20', port: 47101, fingerprint: PC_FINGERPRINT, phoneId: PHONE_ID, credential: CREDENTIAL });
    assert.doesNotMatch(JSON.stringify(client), /rfp\./);
    await client.listPrinters().catch((e: Error) => logged.push(String(e), e.message, String(e.stack)));
  } finally {
    Object.assign(console, original);
  }
  for (const line of logged) assert.doesNotMatch(line, new RegExp(CREDENTIAL.split('.')[2]));
});
