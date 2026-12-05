// The remote link on the phone (remote-link.md, "Keys and secrets", "The
// phone", "Security requirements"): pairing with a link key, keeping the PC's
// link key and `S` in secure storage, the path choice (the local address
// first, 1.5 s; then the link on 127.0.0.1 with the same pin and credential),
// the connection status, and the bed-clear words over the link.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { RefabClient } from '../src/api/client.ts';
import { TransportError } from '../src/api/transport.ts';
import type { PinnedRequest, PinnedResponse, PinnedSocket, PinnedSocketRequest, PinnedTransport, PinnedUpload, SocketHandlers } from '../src/api/transport.ts';
import { AWAY_BED_CLEAR_TEXT } from '#a2ui';
import { LINK_UNREACHABLE_MESSAGE } from '../src/link/native.ts';
import type { LinkStartConfig, LinkStatus, RemoteLinkNative } from '../src/link/native.ts';
import { LOCAL_PROBE_MS, PathChooser, routedTransport } from '../src/link/path.ts';
import { joinByQr } from '../src/pairing/join.ts';
import { PairingStore } from '../src/pairing/store.ts';
import { mountApp } from '../testkit/app.ts';
import { CREDENTIAL, FakePc, LINK_SECRET, MemoryStorage, PC_FINGERPRINT, PC_LINK_KEY, PHONE_ID, QR } from '../testkit/fake-pc.ts';
import { flush, press, textOf } from '../testkit/render.ts';
import { PC_UNREACHABLE_MESSAGE } from '../src/api/client.ts';
import { FramePc } from './frame-pc.ts';
import { openPrinters } from './nav.ts';

const PHONE_SEED = 'bb'.repeat(32);
const PHONE_PUBLIC = 'cc'.repeat(32);
const LINK = { phoneSeed: PHONE_SEED, pcLinkKey: PC_LINK_KEY, linkSecret: LINK_SECRET };

class FakeLink implements RemoteLinkNative {
  readonly starts: LinkStartConfig[] = [];
  stops = 0;
  running = false;
  /** False: no path from this network. */
  reachable = true;
  readonly port = 40123;
  private readonly listeners = new Set<() => void>();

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
    if (!this.running) return { state: 'stopped' };
    return this.reachable ? { state: 'connected', path: 'ipv6' } : { state: 'unreachable' };
  }

  stop(): void {
    this.stops += 1;
    this.running = false;
  }

  addListener(_event: 'onNetworkChanged', listener: () => void): { remove(): void } {
    this.listeners.add(listener);
    return { remove: () => this.listeners.delete(listener) };
  }

  networkChanged(): void {
    for (const l of this.listeners) l();
  }
}

/** The phone's network: the PC's local address answers only at home; 127.0.0.1:<port> only while the link runs. */
class TwoPaths implements PinnedTransport {
  home = false;
  /** The local address neither answers nor fails (a dropped SYN on another network). */
  hangHome = false;
  readonly hosts: string[] = [];
  readonly urls: string[] = [];

  readonly pc: FakePc;
  readonly link: FakeLink;

  constructor(pc: FakePc, link: FakeLink) {
    this.pc = pc;
    this.link = link;
  }

  private async pass(url: string): Promise<void> {
    const u = new URL(url);
    this.hosts.push(u.host);
    this.urls.push(url);
    if (u.hostname === '192.168.1.20') {
      if (this.hangHome) await new Promise(() => undefined);
      if (!this.home) throw new TransportError('unreachable', 'no route to host');
      return;
    }
    if (u.hostname === '127.0.0.1' && this.link.running && u.port === String(this.link.port)) return;
    throw new TransportError('unreachable', 'connection refused');
  }

  async request(r: PinnedRequest): Promise<PinnedResponse> {
    await this.pass(r.url);
    return this.pc.request(r);
  }

  async upload(u: PinnedUpload): Promise<PinnedResponse> {
    await this.pass(u.url);
    return this.pc.upload(u);
  }

  openSocket(r: PinnedSocketRequest, handlers: SocketHandlers): PinnedSocket {
    const u = new URL(r.url);
    const ok = (u.hostname === '192.168.1.20' && this.home) || (u.hostname === '127.0.0.1' && this.link.running);
    this.hosts.push(u.host);
    if (!ok) {
      setImmediate(() => handlers.onClose(1006, new TransportError('unreachable', 'no route')));
      return { send: () => undefined, close: () => undefined };
    }
    return this.pc.openSocket(r, handlers);
  }
}

const SERVER = { host: '192.168.1.20', port: 47101, fingerprint: PC_FINGERPRINT, credential: CREDENTIAL };

function setup(): { pc: FramePc; link: FakeLink; net: TwoPaths } {
  const pc = new FramePc();
  // A print waiting for this person's approval, with the bed-clear tick (the card pinned above the composer).
  pc.jobList = pc.jobList.filter(j => j.state !== 'awaiting_approval');
  pc.jobList.unshift({ job_id: 'job_x', name: 'Spool clip', printer_id: 'prn_ender3', printer_name: 'Ender 3', state: 'awaiting_approval', approval_request_id: 'apr_ender' });
  pc.paired = true;
  const link = new FakeLink();
  return { pc, link, net: new TwoPaths(pc, link) };
}

async function pairedWithLink(pc: FakePc): Promise<MemoryStorage> {
  const storage = new MemoryStorage();
  await new PairingStore(storage).save({ host: '192.168.1.20', port: 47101, fingerprint: PC_FINGERPRINT, phoneId: PHONE_ID, credential: CREDENTIAL, link: LINK });
  pc.paired = true;
  return storage;
}

test('link_pairing_sends_the_link_key_and_keeps_the_answer_in_secure_storage', async () => {
  const pc = new FakePc();
  const storage = new MemoryStorage();
  const paired = await joinByQr(QR, 'Ana’s phone', { transport: pc, store: new PairingStore(storage), link: new FakeLink() });
  const claim = pc.requests.find(r => r.path === '/v1/pairing/claim');
  assert.deepEqual(JSON.parse(claim?.body ?? '{}'), { code: '0123456789abcdef0123456789abcdef', name: 'Ana’s phone', link_key: PHONE_PUBLIC });
  assert.equal(pc.phoneLinkKey, PHONE_PUBLIC, 'only the public key leaves the phone');
  assert.ok(!claim?.body?.includes(PHONE_SEED), 'the seed never leaves the phone');
  assert.deepEqual(paired.link, LINK);
  assert.deepEqual((await new PairingStore(storage).load())?.link, LINK);
});

test('link_pairing_with_a_pc_without_the_link: paired without remote access', async () => {
  const pc = new FakePc();
  pc.remoteLink = false;
  const storage = new MemoryStorage();
  const paired = await joinByQr(QR, 'phone', { transport: pc, store: new PairingStore(storage), link: new FakeLink() });
  assert.equal(paired.link, undefined);
  assert.equal((await new PairingStore(storage).load())?.link, undefined);
});

test('link_pairing_when_the_key_cannot_be_made: no link_key, paired as before', async () => {
  const pc = new FakePc();
  const link = new FakeLink();
  link.generateKey = async () => {
    throw new Error('ERR_LINK_UNAVAILABLE');
  };
  const paired = await joinByQr(QR, 'phone', { transport: pc, store: new PairingStore(new MemoryStorage()), link });
  assert.deepEqual(Object.keys(JSON.parse(pc.requests[0].body ?? '{}')).sort(), ['code', 'name']);
  assert.equal(paired.link, undefined);
});

test('link_store_drops_a_damaged_link_record_but_keeps_the_pairing', async () => {
  const storage = new MemoryStorage();
  await storage.setItemAsync(
    'refab.pairing.v1',
    JSON.stringify({ host: '192.168.1.20', port: 47101, fingerprint: PC_FINGERPRINT, phoneId: PHONE_ID, credential: CREDENTIAL, link: { ...LINK, linkSecret: 'nope' } }),
  );
  const loaded = await new PairingStore(storage).load();
  assert.equal(loaded?.phoneId, PHONE_ID);
  assert.equal(loaded?.link, undefined);
  await assert.rejects(new PairingStore(new MemoryStorage()).save({ ...loaded!, link: { ...LINK, phoneSeed: 'x' } }));
});

test('link_secrets_stay_out_of_the_client_and_the_chooser', () => {
  const { link, net } = setup();
  const client = new RefabClient(net, { host: '192.168.1.20', port: 47101, fingerprint: PC_FINGERPRINT, phoneId: PHONE_ID, credential: CREDENTIAL, link: LINK });
  const chooser = new PathChooser({ transport: net, server: SERVER, link: { native: link, keys: LINK } });
  const text = JSON.stringify({ client, chooser, server: client.server });
  for (const secret of [PHONE_SEED, LINK_SECRET, CREDENTIAL]) assert.ok(!text.includes(secret), 'no secret in JSON');
});

test('link_path_local_first: the PC at home answers, the link never starts', async () => {
  const { pc, link, net } = setup();
  net.home = true;
  const chooser = new PathChooser({ transport: net, server: SERVER, link: { native: link, keys: LINK } });
  const client = new RefabClient(routedTransport(net, chooser), { ...SERVER, phoneId: PHONE_ID });
  await client.listPrinters();
  assert.equal(chooser.state(), 'local');
  assert.equal(link.starts.length, 0);
  assert.ok(net.hosts.every(h => h === '192.168.1.20:47101'));
  assert.ok(pc.requests.every(r => r.headers.Authorization === `Bearer ${CREDENTIAL}`));
});

test('link_path_falls_back_to_the_link_with_the_same_pin_and_credential', async () => {
  const { pc, link, net } = setup();
  const chooser = new PathChooser({ transport: net, server: SERVER, link: { native: link, keys: LINK } });
  const client = new RefabClient(routedTransport(net, chooser), { ...SERVER, phoneId: PHONE_ID });
  const printers = await client.listPrinters();
  assert.ok(printers.length > 0);
  assert.equal(chooser.state(), 'remote');
  assert.deepEqual(link.starts, [{ ...LINK, stunServers: ['stun.cloudflare.com:3478', 'stun.l.google.com:19302'] }]);
  const last = pc.requests.at(-1)!;
  assert.equal(last.path, '/v1/printers');
  assert.equal(last.fingerprint, PC_FINGERPRINT, 'the same pin');
  assert.equal(last.headers.Authorization, `Bearer ${CREDENTIAL}`, 'the same credential');
  assert.equal(net.urls.at(-1), 'https://127.0.0.1:40123/v1/printers');
});

test('link_path_gives_the_local_address_1_5_s', async () => {
  const { link, net } = setup();
  net.hangHome = true;
  const waits: number[] = [];
  const chooser = new PathChooser({
    transport: net,
    server: SERVER,
    link: { native: link, keys: LINK },
    sleep: async ms => {
      waits.push(ms);
    },
  });
  const route = await chooser.routeNow();
  assert.deepEqual(route, { kind: 'remote', port: 40123 });
  assert.deepEqual(waits, [LOCAL_PROBE_MS]);
  assert.equal(LOCAL_PROBE_MS, 1500);
});

test('link_path_unreachable: neither path, the spec message, the link stopped', async () => {
  const { link, net } = setup();
  link.reachable = false;
  const chooser = new PathChooser({ transport: net, server: SERVER, link: { native: link, keys: LINK } });
  await assert.rejects(chooser.routeNow(), (e: unknown) => e instanceof TransportError && e.kind === 'no_path');
  assert.equal(chooser.state(), 'link_unreachable');
  assert.equal(link.stops, 1);
  assert.equal(link.running, false);
});

test('link_path_without_link_keys_is_the_local_network_only', async () => {
  const { link, net } = setup();
  const chooser = new PathChooser({ transport: net, server: SERVER });
  await assert.rejects(chooser.routeNow());
  assert.equal(chooser.state(), 'unreachable');
  assert.equal(link.starts.length, 0);
});

test('link_path_network_change_tries_home_again', async () => {
  const { link, net } = setup();
  const chooser = new PathChooser({ transport: net, server: SERVER, link: { native: link, keys: LINK } });
  assert.equal((await chooser.routeNow()).kind, 'remote');
  net.home = true;
  chooser.networkChanged();
  assert.equal((await chooser.routeNow()).kind, 'local');
  assert.equal(chooser.state(), 'local');
  assert.equal(link.running, false, 'the link stops once home answers');
});

test('link_path_link_stopped_in_the_background_restarts_on_the_next_call', async () => {
  const { link, net } = setup();
  const chooser = new PathChooser({ transport: net, server: SERVER, link: { native: link, keys: LINK } });
  const transport = routedTransport(net, chooser);
  await transport.request({ method: 'GET', url: 'https://192.168.1.20:47101/v1/printers', headers: { Authorization: `Bearer ${CREDENTIAL}` }, fingerprint: PC_FINGERPRINT });
  link.stop(); // the app went to the background
  const res = await transport.request({ method: 'GET', url: 'https://192.168.1.20:47101/v1/printers', headers: { Authorization: `Bearer ${CREDENTIAL}` }, fingerprint: PC_FINGERPRINT });
  assert.equal(res.status, 200);
  assert.equal(link.starts.length, 2);
});

test('link_path_never_sends_another_host_over_the_link', async () => {
  const { link, net } = setup();
  const chooser = new PathChooser({ transport: net, server: SERVER, link: { native: link, keys: LINK } });
  const transport = routedTransport(net, chooser);
  await assert.rejects(
    transport.request({ method: 'GET', url: 'https://192.168.1.99:47101/v1/printers', headers: {}, fingerprint: PC_FINGERPRINT }),
    (e: unknown) => e instanceof TransportError,
  );
  assert.ok(!net.hosts.includes('192.168.1.99:47101'));
});

test('link_app_shows_remote_and_the_away_bed_clear_words', async () => {
  const { pc, link, net } = setup();
  const storage = await pairedWithLink(pc);
  const { view } = await mountApp({ paired: true, pc, storage, link, transport: net });
  await flush();
  await flush();
  assert.equal(view.find('connection:remote') ? 'shown' : 'missing', 'shown');
  assert.match(view.text(), /Remote/);
  // The pinned approval card needs the bed-clear tick: over the link it says the person is away.
  assert.ok(view.byTestId(/:away$/).length > 0, 'the away line is on the bed-clear confirmation');
  assert.ok(view.text().includes(AWAY_BED_CLEAR_TEXT));
  await view.unmount();
});

test('link_app_at_home_shows_no_remote_status_and_no_away_words', async () => {
  const { pc, link, net } = setup();
  net.home = true;
  const storage = await pairedWithLink(pc);
  const { view } = await mountApp({ paired: true, pc, storage, link, transport: net });
  await flush();
  assert.equal(view.find('connection:remote'), undefined);
  assert.ok(view.byTestId(/:bed-clear$/).length > 0, 'the bed-clear tick is there');
  assert.equal(view.byTestId(/:away$/).length, 0);
  assert.ok(!view.text().includes(AWAY_BED_CLEAR_TEXT));
  assert.equal(link.starts.length, 0);
  await view.unmount();
});

test('link_app_unreachable_says_so_in_the_spec_words', async () => {
  const { pc, link, net } = setup();
  link.reachable = false;
  const storage = await pairedWithLink(pc);
  const { view } = await mountApp({ paired: true, pc, storage, link, transport: net });
  await flush();
  await flush();
  assert.ok(view.text().includes(LINK_UNREACHABLE_MESSAGE), view.text());
  await view.unmount();
});

test('a_failed_link_says_so_on_every_screen', async () => {
  // Found in the hardware test: on mobile data the notice had the link's
  // words, while Add printer under it said the phone must be on the same Wi-Fi.
  const { pc, link, net } = setup();
  link.reachable = false;
  const storage = await pairedWithLink(pc);
  const { view } = await mountApp({ paired: true, pc, storage, link, transport: net });
  await flush();
  await flush();
  await openPrinters(view);
  await press(view.find('printers:add'));
  await press(view.find('add-printer:scan'));
  await flush();
  assert.equal(textOf(view.find('add-printer:error')), LINK_UNREACHABLE_MESSAGE);
  assert.ok(!view.text().includes(PC_UNREACHABLE_MESSAGE), view.text());
  await view.unmount();
});
