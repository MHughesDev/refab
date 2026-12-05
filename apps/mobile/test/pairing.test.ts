// Pairing by the tray's QR code and the pinned certificate
// (safety-policy.md "Phone pairing and agent credentials").

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { CertificateMismatchError, RefabClient } from '../src/api/client.ts';
import { deviceModelName, joinByQr, PairingRefused } from '../src/pairing/join.ts';
import { parsePairingQr, QrError } from '../src/pairing/qr.ts';
import { PairingStore } from '../src/pairing/store.ts';
import { TransportError } from '../src/api/transport.ts';
import type { PinnedRequest, PinnedResponse, PinnedSocket, PinnedSocketRequest, PinnedTransport, PinnedUpload, SocketHandlers } from '../src/api/transport.ts';
import type { LinkStartConfig, LinkStatus, RemoteLinkNative } from '../src/link/native.ts';
import { PathChooser, routedTransport } from '../src/link/path.ts';
import { AWAY_FROM_HOME_CHAT_LINE, AWAY_FROM_HOME_WORDS, awayFromHomeLine } from '../src/pairing/away.ts';
import { mountApp, pairedStorage } from '../testkit/app.ts';
import { CREDENTIAL, FakePc, LINK_SECRET, MemoryStorage, OTHER_FINGERPRINT, PAIRING_CODE, PC_FINGERPRINT, PC_LINK_KEY, PHONE_ID, QR } from '../testkit/fake-pc.ts';
import { fire, flush, textOf } from '../testkit/render.ts';
import { openSettings } from './nav.ts';

test('join_by_qr_pins_certificate: scanning the tray code pairs, stores the pin and uses only it', async () => {
  const { view, pc, storage } = await mountApp({ paired: false });
  await fire(view.find('pairing:scanner'), 'onScanned', QR);
  await flush();

  // The claim went to the address in the code, pinned to the code's fingerprint, with no credential.
  const claim = pc.requests.find(r => r.path === '/v1/pairing/claim');
  assert.ok(claim, 'the claim was sent');
  assert.equal(claim.fingerprint, PC_FINGERPRINT);
  assert.equal(claim.headers.Authorization, undefined);
  // W-11: the phone's device model (the test platform's), no typed name.
  assert.deepEqual(JSON.parse(claim.body ?? '{}'), { code: PAIRING_CODE, name: 'Test phone' });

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

test('pairing_screen_points_to_the_welcome_screen: no switch to find since ADR-0058', async () => {
  const { view } = await mountApp({ paired: false });
  const text = textOf(view.find('pairing'));
  assert.match(text, /Welcome to Refab screen/);
  assert.doesNotMatch(text, /Turn on phone access/);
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

// --- Away from home (W-09, ADR-0058; app-ui.md, "Away from home") -------------

const PHONE_SEED = 'bb'.repeat(32);
const PHONE_PUBLIC = 'cc'.repeat(32);

/** The link module: makes the phone's key; starts on the link's loopback port. */
class OneLink implements RemoteLinkNative {
  readonly starts: LinkStartConfig[] = [];
  running = false;
  readonly port = 40123;
  async generateKey(): Promise<{ seed: string; publicKey: string }> {
    return { seed: PHONE_SEED, publicKey: PHONE_PUBLIC };
  }
  async start(config: LinkStartConfig): Promise<number> {
    this.starts.push(config);
    this.running = true;
    return this.port;
  }
  async awaitSettled(): Promise<LinkStatus> {
    return this.status();
  }
  status(): LinkStatus {
    return this.running ? { state: 'connected', path: 'ipv6' } : { state: 'stopped' };
  }
  stop(): void {
    this.running = false;
  }
  addListener(): { remove(): void } {
    return { remove: () => undefined };
  }
}

/** Away from home: the PC's local address does not answer; the link's loopback port does while it runs. */
class Away implements PinnedTransport {
  readonly pc: FakePc;
  readonly link: OneLink;
  constructor(pc: FakePc, link: OneLink) {
    this.pc = pc;
    this.link = link;
  }
  private pass(url: string): void {
    const u = new URL(url);
    if (u.hostname === '127.0.0.1' && this.link.running && u.port === String(this.link.port)) return;
    throw new TransportError('unreachable', 'no route to host');
  }
  async request(r: PinnedRequest): Promise<PinnedResponse> {
    this.pass(r.url);
    return this.pc.request(r);
  }
  async upload(u: PinnedUpload): Promise<PinnedResponse> {
    this.pass(u.url);
    return this.pc.upload(u);
  }
  openSocket(r: PinnedSocketRequest, handlers: SocketHandlers): PinnedSocket {
    return this.pc.openSocket(r, handlers);
  }
}

test('pairing_with_remote_keeps_away_from_home_and_sets_up_the_link', async () => {
  const pc = new FakePc();
  pc.pairingRemote = true;
  const storage = new MemoryStorage();
  const link = new OneLink();
  const paired = await joinByQr(QR, 'Ana’s phone', { transport: pc, store: new PairingStore(storage), link });
  assert.equal(paired.awayFromHome, true);
  const stored = await new PairingStore(storage).load();
  assert.equal(stored?.awayFromHome, true);
  assert.ok(stored?.link, 'kept with the link keys');
  // The claim asked for nothing more: the phone never turns remote access on.
  const claim = pc.requests.find(r => r.path === '/v1/pairing/claim');
  assert.deepEqual(Object.keys(JSON.parse(claim?.body ?? '{}')).sort(), ['code', 'link_key', 'name']);
  assert.ok(!pc.requests.some(r => r.path.startsWith('/v1/remote-link') || r.path.startsWith('/v1/phones')));

  // Away from home, the first call sets the link up by itself: no tap.
  const net = new Away(pc, link);
  const chooser = new PathChooser({ transport: net, server: stored!, link: { native: link, keys: stored!.link! } });
  const client = new RefabClient(routedTransport(net, chooser), stored!);
  await client.listPrinters();
  assert.equal(chooser.state(), 'remote');
  assert.equal(link.starts.length, 1);
  // The secrets stay out of the client and the chooser.
  assert.ok(!JSON.stringify({ client, chooser }).includes(PHONE_SEED));

  // `false` or absent: kept off.
  for (const remote of [false, undefined]) {
    const other = new FakePc();
    other.pairingRemote = remote;
    const s = new MemoryStorage();
    const p = await joinByQr(QR, 'phone', { transport: other, store: new PairingStore(s), link: new OneLink() });
    assert.equal(p.awayFromHome, false);
    assert.equal((await new PairingStore(s).load())?.awayFromHome, false);
  }
  // A damaged flag costs only the line, never the pairing.
  const damaged = new MemoryStorage();
  await damaged.setItemAsync('refab.pairing.v1', JSON.stringify({ ...stored, awayFromHome: 'yes' }));
  const loaded = await new PairingStore(damaged).load();
  assert.equal(loaded?.phoneId, PHONE_ID);
  assert.equal(loaded?.awayFromHome, undefined);
});

test('settings_shows_away_from_home', async () => {
  const LINK = { phoneSeed: PHONE_SEED, pcLinkKey: PC_LINK_KEY, linkSecret: LINK_SECRET };
  assert.equal(awayFromHomeLine({ link: LINK, awayFromHome: true }), AWAY_FROM_HOME_WORDS.on);
  assert.equal(awayFromHomeLine({ link: LINK, awayFromHome: false }), AWAY_FROM_HOME_WORDS.off);
  assert.equal(awayFromHomeLine({ link: LINK }), AWAY_FROM_HOME_WORDS.off);
  assert.equal(awayFromHomeLine({}), AWAY_FROM_HOME_WORDS.noKeys);
  assert.match(AWAY_FROM_HOME_WORDS.off, /Phones & agents/);

  // In the app: the chat's first screen and Settings, for a phone paired with it.
  const pc = new FakePc();
  const storage = new MemoryStorage();
  await new PairingStore(storage).save({ host: '192.168.1.20', port: 47101, fingerprint: PC_FINGERPRINT, phoneId: PHONE_ID, credential: CREDENTIAL, link: LINK, awayFromHome: true });
  pc.paired = true;
  const { view } = await mountApp({ paired: true, pc, storage });
  assert.equal(textOf(view.find('chat:away')), AWAY_FROM_HOME_CHAT_LINE);
  await openSettings(view);
  assert.equal(textOf(view.find('settings:away:line')), AWAY_FROM_HOME_WORDS.on);
  await view.unmount();

  // Paired without link keys: no chat line, and Settings says to pair again.
  const plain = await mountApp({ paired: true });
  assert.equal(plain.view.find('chat:away'), undefined);
  await openSettings(plain.view);
  assert.equal(textOf(plain.view.find('settings:away:line')), AWAY_FROM_HOME_WORDS.noKeys);
  await plain.view.unmount();
});

test('pairing_screen_has_no_name_field_and_sends_the_model', async () => {
  // W-11 (ADR-0060 item 6): the heading, the paragraph and the camera; the
  // phone pairs under its device model and the server keeps names apart.
  const { view, pc } = await mountApp({ paired: false });
  assert.equal(view.find('pairing:name'), undefined);
  assert.deepEqual(
    view.findAll(n => typeof n.props.onChangeText === 'function').map(n => String(n.props.testID)),
    [],
    'no text input on the pairing screen',
  );
  assert.doesNotMatch(view.text(), /Name this phone/);
  await fire(view.find('pairing:scanner'), 'onScanned', QR);
  await flush();
  const claim = pc.requests.find(r => r.path === '/v1/pairing/claim');
  assert.ok(claim);
  assert.equal((JSON.parse(claim.body ?? '{}') as { name: string }).name, 'Test phone');
  await view.unmount();

  // The device model, as Android reports it (`Build.MODEL`).
  assert.equal(deviceModelName({ Model: 'Pixel 8' }), 'Pixel 8');
  assert.equal(deviceModelName({ Model: '  SM-S918B\n' }), 'SM-S918B');
  assert.equal(deviceModelName({ Model: '' }), 'Android phone');
  assert.equal(deviceModelName({}), 'Android phone');
  assert.equal(deviceModelName(undefined), 'Android phone');
  assert.equal(deviceModelName({ Model: 'x'.repeat(80) }).length, 64);
});
