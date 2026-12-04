// The remote link's two routes and its status words (remote-link.md,
// "The Windows app"; ADR-0055).

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { RefabApi } from '../src/api/client.ts';
import { REMOTE_LINK_WORDS, remoteLinkOf, remoteLinkWords, remotePhonesWords } from '../src/api/remote-link.ts';
import type { RemoteLinkStatus } from '../src/api/remote-link.ts';
import type { ApiRequest } from '../src/api/transport.ts';

const ON: RemoteLinkStatus = {
  enabled: true,
  port: 47102,
  addresses: [{ kind: 'ipv4', addr: '203.0.113.5:47102' }],
  nat: 'cone',
  phones_connected: 0,
};

test('remote link: read and switch are one request each, on the spec routes', async () => {
  const sent: ApiRequest[] = [];
  const api = new RefabApi({
    async request(r) {
      sent.push(r);
      const enabled = r.body ? (JSON.parse(r.body) as { enabled: boolean }).enabled : true;
      return { status: 200, body: JSON.stringify({ ...ON, enabled }) };
    },
  });
  assert.equal((await api.getRemoteLink()).enabled, true);
  assert.equal((await api.setRemoteLink(false)).enabled, false);
  assert.equal((await api.setRemoteLink(true)).enabled, true);
  assert.deepEqual(
    sent.map(r => [r.method, r.path, r.body]),
    [
      ['GET', '/v1/remote-link', undefined],
      ['POST', '/v1/remote-link', '{"enabled":false}'],
      ['POST', '/v1/remote-link', '{"enabled":true}'],
    ],
  );
});

test('remote link: a phone or agent is refused with the server’s code', async () => {
  const api = new RefabApi({
    async request() {
      return { status: 403, body: JSON.stringify({ error: { code: 'tray_only', message: 'Only the Windows app can do that.' } }) };
    },
  });
  await assert.rejects(api.setRemoteLink(true), (e: { code: string; status: number }) => e.code === 'tray_only' && e.status === 403);
});

test('remote link: the status object bare or wrapped', () => {
  assert.equal(remoteLinkOf(ON).port, 47102);
  assert.equal(remoteLinkOf({ remote_link: { ...ON, port: 50000 } }).port, 50000);
});

test('remote link: each status line in the spec’s plain words', () => {
  assert.equal(remoteLinkWords({ ...ON, enabled: false }), REMOTE_LINK_WORDS.off);
  assert.equal(
    remoteLinkWords({ ...ON, addresses: [...ON.addresses, { kind: 'ipv6', addr: '[2001:db8::5]:47102' }], nat: 'symmetric' }),
    'Reachable directly (IPv6)',
  );
  assert.equal(
    remoteLinkWords({ ...ON, addresses: [...ON.addresses, { kind: 'mapped', addr: '203.0.113.5:47102' }], nat: 'symmetric' }),
    'Reachable through your router',
  );
  assert.equal(remoteLinkWords(ON), 'Phones connect by hole punching');
  assert.equal(remoteLinkWords({ ...ON, nat: 'symmetric' }), 'Your network may block phones on mobile data (strict NAT and no IPv6)');
  assert.equal(remoteLinkWords({ ...ON, addresses: [], nat: 'unknown' }), REMOTE_LINK_WORDS.finding);
  assert.equal(remotePhonesWords(0), undefined);
  assert.equal(remotePhonesWords(1), '1 phone connected remotely now');
  assert.equal(remotePhonesWords(3), '3 phones connected remotely now');
});
