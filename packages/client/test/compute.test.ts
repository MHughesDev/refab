// The compute tier reads and the person's two routes (jobs-api.md, "Designs").

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { RefabApi } from '../src/api/client.ts';
import { engineNeedWords, firewallWords, pinChoices } from '../src/api/compute.ts';
import type { ComputeStatus } from '../src/api/compute.ts';
import type { ApiRequest } from '../src/api/transport.ts';

const STATUS: ComputeStatus = {
  detecting: false,
  detected_tier: 'cuda',
  pinned_tier: null,
  effective_tier: 'cuda',
  scan_quality: 'full',
  gpu: { vendor: 'nvidia', name: 'GeForce RTX 3060', vram_mb: 12288, cuda_compute_capability: '8.6', driver_cuda_version: '12.4' },
  engine_pack: { installed: true, name: 'refab-scan', version: '3.3.0', build: 'refab' },
};

test('compute: read, pin and detect are one request each', async () => {
  const sent: ApiRequest[] = [];
  const api = new RefabApi({
    async request(r) {
      sent.push(r);
      return { status: r.method === 'POST' ? 202 : 200, body: JSON.stringify({ compute: STATUS }) };
    },
  });
  assert.equal((await api.getCompute()).detected_tier, 'cuda');
  await api.setComputePin('cpu');
  await api.setComputePin(null);
  await api.detectCompute();
  assert.deepEqual(
    sent.map(r => [r.method, r.path, r.body === undefined ? undefined : JSON.parse(r.body)]),
    [
      ['GET', '/v1/compute', undefined],
      ['PUT', '/v1/compute/pin', { tier: 'cpu' }],
      ['PUT', '/v1/compute/pin', { tier: null }],
      ['POST', '/v1/compute/detect', {}],
    ],
  );
});

test('compute: the firewall line says whether phones can get in, and nothing when unknown (G-06)', () => {
  assert.equal(firewallWords('ok'), 'Windows Firewall lets phones in on your private network.');
  assert.match(firewallWords('missing') ?? '', /rule for phones is missing.*Home › This PC/);
  assert.equal(firewallWords('unknown'), undefined);
  assert.equal(firewallWords(undefined), undefined);
  const status: ComputeStatus = { ...STATUS, firewall: 'missing' };
  assert.equal(firewallWords(status.firewall), firewallWords('missing'));
});

test('compute: the pin choices are none and the tiers below the detected one', () => {
  assert.deepEqual(pinChoices({ detected_tier: 'cuda', pinned_tier: null }), [null, 'other_gpu', 'cpu']);
  assert.deepEqual(pinChoices({ detected_tier: 'other_gpu', pinned_tier: null }), [null, 'cpu']);
  assert.deepEqual(pinChoices({ detected_tier: 'cpu', pinned_tier: null }), [null]);
  // A pin in force stays a choice after the PC's graphics changed.
  assert.deepEqual(pinChoices({ detected_tier: 'cpu', pinned_tier: 'other_gpu' }), [null, 'other_gpu']);
});

test('compute: the scan engine download in one line (W-11)', () => {
  assert.equal(engineNeedWords(undefined), undefined);
  assert.equal(engineNeedWords({ wanted: false, adding: null }), undefined);
  assert.equal(engineNeedWords({ wanted: true, adding: null }), 'Adding the scan engine…');
  assert.equal(
    engineNeedWords({ wanted: true, adding: { step: 'downloading', done: 312_000_000, total: 1_400_000_000 } }),
    'Adding the scan engine: 312 MB of 1.4 GB',
  );
});
