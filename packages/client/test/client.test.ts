// The shared API client over an injected transport: the requests it makes,
// the errors it maps, and that it never holds the address or the credential.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  CertificateMismatchError,
  LINK_UNREACHABLE_MESSAGE,
  PC_UNREACHABLE_MESSAGE,
  PcUnreachableError,
  RefabApi,
  RefabApiError,
  requestJson,
} from '../src/api/client.ts';
import { createFetchTransport, TransportError } from '../src/api/transport.ts';
import type { ApiRequest, ApiResponse, ApiTransport, FetchLike } from '../src/api/transport.ts';

/** A transport that records each request and answers from a function. */
function recorder(answer: (r: ApiRequest) => ApiResponse | Promise<ApiResponse> = () => ({ status: 200, body: '{}' })) {
  const sent: ApiRequest[] = [];
  const transport: ApiTransport = {
    async request(r) {
      sent.push(r);
      return answer(r);
    },
  };
  return { sent, transport };
}

test('client: reads go to their path with no body', async () => {
  const { sent, transport } = recorder(r =>
    r.path === '/v1/printers'
      ? { status: 200, body: JSON.stringify({ printers: [{ printer_id: 'prn_a' }] }) }
      : r.path.endsWith('/profile')
        ? { status: 200, body: JSON.stringify({ profile: { printer_id: 'prn_a', catalog_profile: null } }) }
        : { status: 200, body: JSON.stringify({ jobs: [], kill_switch: { engaged: false } }) },
  );
  const api = new RefabApi(transport);
  assert.deepEqual((await api.listPrinters()).map(p => p.printer_id), ['prn_a']);
  await api.listActiveJobs();
  await api.listJobs({ printerId: 'prn a/b', activeOnly: true });
  await api.getKillSwitch();
  assert.equal((await api.getPrinterProfile('prn_a')).printer_id, 'prn_a');
  assert.deepEqual(
    sent.map(r => `${r.method} ${r.path}`),
    [
      'GET /v1/printers',
      'GET /v1/jobs?active_only=true',
      'GET /v1/jobs?printer_id=prn%20a%2Fb&active_only=true&limit=100',
      'GET /v1/kill-switch',
      'GET /v1/printers/prn_a/profile',
    ],
  );
  for (const r of sent) {
    assert.deepEqual(r.headers, { Accept: 'application/json' });
    assert.equal(r.body, undefined);
  }
});

test('client: Rename and the slicer routes (G-01)', async () => {
  const slicer = { found: null, how: null, chosen: null, override: false };
  const { sent, transport } = recorder(r =>
    r.path.startsWith('/v1/printers/')
      ? { status: 200, body: JSON.stringify({ printer: { printer_id: 'prn_a', name: 'Workshop' } }) }
      : { status: 200, body: JSON.stringify({ slicer }) },
  );
  const api = new RefabApi(transport);
  assert.equal((await api.renamePrinter('prn a', 'Workshop')).name, 'Workshop');
  assert.deepEqual(await api.getSlicer(), slicer);
  assert.deepEqual(await api.findSlicer(), slicer);
  assert.deepEqual(
    sent.map(r => [r.method, r.path, r.body]),
    [
      ['PATCH', '/v1/printers/prn%20a', '{"name":"Workshop"}'],
      ['GET', '/v1/slicer', undefined],
      ['POST', '/v1/slicer/find', '{}'],
    ],
  );
});

test('client: actions send their JSON body; IDs in the path are encoded', async () => {
  const { sent, transport } = recorder(() => ({ status: 202, body: '' }));
  const api = new RefabApi(transport);
  await api.stopPrinter('prn_a');
  await api.cancelJob('job/1');
  await api.approveJob('job_1', { approval_request_id: 'apr_1', bed_clear_confirmed: true });
  await api.changePrinterSettings('prn_a', { set: { approval_mode: 'always_ask' }, base_version: 3 });
  await api.releaseKillSwitch();
  assert.deepEqual(
    sent.map(r => [r.method, r.path, r.body]),
    [
      ['POST', '/v1/printers/prn_a/stop', undefined],
      ['POST', '/v1/jobs/job%2F1/cancel', '{}'],
      ['POST', '/v1/jobs/job_1/approve', '{"approval_request_id":"apr_1","bed_clear_confirmed":true}'],
      ['PATCH', '/v1/settings/printer/prn_a', '{"set":{"approval_mode":"always_ask"},"base_version":3}'],
      ['POST', '/v1/kill-switch/release', '{}'],
    ],
  );
  assert.equal(sent[1].headers['Content-Type'], 'application/json');
  assert.equal(sent[0].headers['Content-Type'], undefined);
});

test('client: errors from the server and from the transport', async () => {
  const refused = new RefabApi(recorder(() => ({ status: 409, body: '{"error":{"code":"printer_busy","message":"The printer is busy."}}' })).transport);
  await assert.rejects(refused.stopPrinter('prn_a'), (e: unknown) => e instanceof RefabApiError && e.code === 'printer_busy' && e.status === 409 && !e.unpaired);
  const garbled = new RefabApi(recorder(() => ({ status: 500, body: 'oops' })).transport);
  await assert.rejects(garbled.me(), (e: unknown) => e instanceof RefabApiError && e.code === 'http_500');
  const removed = new RefabApi(recorder(() => ({ status: 401, body: '{"error":{"code":"unauthorized","message":"No."}}' })).transport);
  await assert.rejects(removed.me(), (e: unknown) => e instanceof RefabApiError && e.unpaired);

  const failing = (e: unknown): ApiTransport => ({ request: async () => Promise.reject(e) });
  await assert.rejects(requestJson(failing(new TransportError('timeout', 'x')), 'GET', '/v1/me'), (e: unknown) => e instanceof PcUnreachableError && e.kind === 'timeout' && e.message === PC_UNREACHABLE_MESSAGE);
  await assert.rejects(requestJson(failing(new TransportError('certificate_mismatch', 'x')), 'GET', '/v1/me'), CertificateMismatchError);
  await assert.rejects(requestJson(failing(new Error('anything')), 'GET', '/v1/me'), (e: unknown) => e instanceof PcUnreachableError && e.kind === 'failed');
});

test('no_path_is_the_link_message', async () => {
  // remote-link.md, "The phone": a failed away-from-home link never says "same Wi-Fi".
  const failing = (e: unknown): ApiTransport => ({ request: async () => Promise.reject(e) });
  await assert.rejects(
    requestJson(failing(new TransportError('no_path', 'x')), 'GET', '/v1/me'),
    (e: unknown) => e instanceof PcUnreachableError && e.kind === 'no_path' && e.message === LINK_UNREACHABLE_MESSAGE,
  );
  assert.notEqual(LINK_UNREACHABLE_MESSAGE, PC_UNREACHABLE_MESSAGE);
  assert.ok(!LINK_UNREACHABLE_MESSAGE.includes('same'));
});

test('client: never holds the address or the credential', async () => {
  const credential = `rfp.pho_X.${'c0'.repeat(32)}`;
  const calls: { url: string; headers: Record<string, string> }[] = [];
  const fetch: FetchLike = async (url, init) => {
    calls.push({ url, headers: init.headers });
    return { status: 200, text: async () => '{"printers":[]}' };
  };
  const api = new RefabApi(createFetchTransport({ fetch, baseUrl: 'https://192.168.1.20:47101', credential }));
  await api.listPrinters();
  assert.deepEqual(calls, [{ url: 'https://192.168.1.20:47101/v1/printers', headers: { Accept: 'application/json', Authorization: `Bearer ${credential}` } }]);
  assert.equal(JSON.stringify(api), '{}');
  assert.ok(!JSON.stringify({ api }).includes(credential));

  // A failed fetch becomes a TransportError that names neither the URL nor the credential.
  const down = createFetchTransport({ fetch: async () => Promise.reject(new Error(`ECONNREFUSED https://192.168.1.20:47101 ${credential}`)), baseUrl: 'https://192.168.1.20:47101', credential });
  await assert.rejects(down.request({ method: 'GET', path: '/v1/me', headers: {} }), (e: unknown) => {
    assert.ok(e instanceof TransportError && e.kind === 'unreachable');
    assert.ok(!e.message.includes(credential) && !e.message.includes('192.168'));
    return true;
  });
  // Without a credential (pairing's claim), no Authorization header.
  const open = createFetchTransport({ fetch, baseUrl: 'https://pc' });
  await open.request({ method: 'POST', path: '/v1/pairing/claim', headers: { Accept: 'application/json' } });
  assert.deepEqual(calls.at(-1)?.headers, { Accept: 'application/json' });
});
