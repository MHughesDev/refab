// The fake PC's Assistant routes (app-socket.md "Usage meter", "Settings",
// "Check connection", "The model API keys"; safety-policy.md "The
// Assistant's model"), answering as services/api does: the settings with
// their version, whether each key is set and for which origin (never a
// key), the last check of the saved settings, the list of models, and the
// keys' PUT and DELETE. The fake never keeps a key's value: tests read what
// was sent from the recorded requests.

import type { AssistantCheck, AssistantDocument, AssistantSettings, CheckOutcome } from '@refab/client/assistant/settings';
import { originOf } from '@refab/client/assistant/settings';
import { TransportError } from '../src/api/transport.ts';
import type { PinnedRequest, PinnedResponse } from '../src/api/transport.ts';
import { CREDENTIAL } from '../testkit/fake-pc.ts';
import type { FakePc } from '../testkit/fake-pc.ts';

function json(status: number, value: unknown): PinnedResponse {
  return { status, body: JSON.stringify(value) };
}

function refused(status: number, code: string, message: string, extra: Record<string, unknown> = {}): PinnedResponse {
  return json(status, { error: { code, message, ...extra } });
}

/** Recorded Check connection answers, as the server words them. */
export const RECORDED_CHECKS: Record<CheckOutcome, Pick<AssistantCheck, 'outcome' | 'detail' | 'message'>> = {
  works: { outcome: 'works', message: "Works. The model can use Refab's tools." },
  no_tool_calls: { outcome: 'no_tool_calls', detail: 'no_tool_call', message: "Reached, but this model can't use tools. Choose a model that supports tool calling." },
  key_refused: { outcome: 'key_refused', detail: 'unauthorized', message: 'The key was refused.' },
  unreachable: { outcome: 'unreachable', detail: 'connect', message: "Can't reach the address. Nothing answered." },
};

const ROUTE = /^\/v1\/(assistant(\/settings|\/check|\/models)?|secrets\/(model-api-key|openai-compatible-api-key))$/;

export class AssistantServer {
  settings: AssistantSettings = {
    provider: 'anthropic',
    base_url: null,
    model: 'claude-sonnet-5-5',
    monthly_cap_tokens: 5_000_000,
    retention_days: 90,
    version: 1,
  };
  anthropicKey = true;
  /** The origin the OpenAI-compatible key was entered for, or null with none. */
  openaiKeyOrigin: string | null = null;
  usage = { month: '2030-03', used_tokens: 1_200_000, estimated: false };
  lastCheck: AssistantCheck | null = null;
  /** The next checks' answers, in order (then `works`). */
  checks: CheckOutcome[] = [];
  /** A check refused instead (`409 check_running`, `429 rate_limited`, …). */
  checkRefused?: { status: number; code: string };
  /** What `GET {base_url}/models` lists. */
  models: string[] = ['llama3.1:8b', 'qwen2.5:7b'];
  /** Addresses the address rules refuse, with the reason. */
  refuse: Record<string, string> = {};

  handles(method: string, path: string): boolean {
    return ROUTE.test(path) && ['GET', 'PATCH', 'POST', 'PUT', 'DELETE'].includes(method);
  }

  document(): AssistantDocument {
    const origin = originOf(this.settings.base_url);
    const status =
      this.settings.provider === 'none'
        ? { available: false, reason: 'turned_off' as const, message: 'The Assistant is off. Turn it on in Settings, or connect Claude or another agent on your PC.', provider: this.settings.provider }
        : { available: true, provider: this.settings.provider };
    return {
      settings: { ...this.settings },
      keys: {
        model_api_key: { set: this.anthropicKey },
        openai_compatible_api_key: { set: this.openaiKeyOrigin !== null, origin: this.openaiKeyOrigin, matches: this.openaiKeyOrigin !== null && this.openaiKeyOrigin === origin },
      },
      usage: { ...this.usage, cap_tokens: this.settings.monthly_cap_tokens },
      status,
      check: this.lastCheck,
    };
  }

  handle(method: string, path: string, body: string | undefined): PinnedResponse {
    const s = this.settings;
    if (method === 'GET' && path === '/v1/assistant') return json(200, this.document());
    if (method === 'PATCH' && path === '/v1/assistant/settings') {
      const change = JSON.parse(body ?? '{}') as Record<string, unknown>;
      const allowed = ['provider', 'base_url', 'model', 'monthly_cap_tokens', 'retention_days', 'base_version'];
      if (Object.keys(change).some(k => !allowed.includes(k))) return refused(400, 'bad_request', 'unknown field');
      if (change.base_version !== undefined && change.base_version !== s.version) {
        return refused(409, 'version_conflict', 'the settings changed since they were read; nothing changed');
      }
      const next = { ...s, ...(change as Partial<AssistantSettings>) };
      delete (next as Record<string, unknown>).base_version;
      if (typeof next.base_url === 'string' && this.refuse[next.base_url]) {
        return refused(422, 'invalid_value', `the address is refused (${this.refuse[next.base_url]})`, { key: 'assistant.base_url', detail: { reason: this.refuse[next.base_url] } });
      }
      if (next.provider === 'openai_compatible' && !next.base_url) {
        return refused(422, 'invalid_value', 'an OpenAI-compatible endpoint needs an address', { key: 'assistant.base_url' });
      }
      const target = next.provider !== s.provider || next.base_url !== s.base_url || next.model !== s.model;
      this.settings = { ...next, version: s.version + 1 };
      if (target) this.lastCheck = null;
      return json(200, this.document());
    }
    if (method === 'POST' && path === '/v1/assistant/check') {
      if (s.provider === 'none') return refused(409, 'turned_off', 'the Assistant is off: there is no model to check');
      if (this.checkRefused) return refused(this.checkRefused.status, this.checkRefused.code, 'not now');
      const outcome = this.checks.shift() ?? 'works';
      this.lastCheck = { ...RECORDED_CHECKS[outcome], at: '2030-03-17T17:46:40Z', provider: s.provider, base_url: s.provider === 'openai_compatible' ? s.base_url : null, model: s.model };
      return json(200, this.lastCheck);
    }
    if (method === 'GET' && path === '/v1/assistant/models') {
      if (s.provider !== 'openai_compatible') return refused(409, 'not_openai_compatible', 'the list of models is for an OpenAI-compatible endpoint');
      return json(200, { models: this.models });
    }
    const secret = /^\/v1\/secrets\/(.+)$/.exec(path)![1];
    if (method === 'DELETE') {
      if (secret === 'model-api-key') this.anthropicKey = false;
      else this.openaiKeyOrigin = null;
      return { status: 204, body: '' };
    }
    if (method === 'PUT') {
      const { value, origin } = JSON.parse(body ?? '{}') as { value?: string; origin?: string };
      if (typeof value !== 'string' || value.trim() === '') return refused(400, 'bad_request', 'the value must be 1 to 4096 characters');
      if (secret === 'model-api-key') {
        if (origin !== undefined) return refused(400, 'bad_request', "this key takes no 'origin'");
        this.anthropicKey = true;
        return { status: 204, body: '' };
      }
      const saved = originOf(s.base_url);
      if (!saved) return refused(409, 'no_base_url', 'there is no saved address to enter a key for');
      if (originOf(origin) !== saved) return refused(409, 'origin_changed', 'the saved address is not the one the key was entered for; nothing was stored', { origin: saved });
      this.openaiKeyOrigin = saved;
      return { status: 204, body: '' };
    }
    return refused(404, 'not_found', `${method} ${path}`);
  }
}

/** Serves the Assistant routes on `pc` (its other routes as before), with the PC's own checks of the pin and the credential. */
export function withAssistant<T extends FakePc>(pc: T, server: AssistantServer = new AssistantServer()): T & { assistant: AssistantServer } {
  const inner = pc.request.bind(pc);
  const served = pc as T & { assistant: AssistantServer };
  served.assistant = server;
  served.request = async (r: PinnedRequest): Promise<PinnedResponse> => {
    const url = new URL(r.url);
    if (!server.handles(r.method, url.pathname)) return inner(r);
    if (pc.unreachable) throw new TransportError('unreachable', 'no route to host');
    if (r.fingerprint !== pc.certificate) throw new TransportError('certificate_mismatch', 'pin');
    pc.requests.push({ method: r.method, path: url.pathname + url.search, headers: { ...r.headers }, body: r.body, fingerprint: r.fingerprint });
    if (!pc.paired || r.headers.Authorization !== `Bearer ${CREDENTIAL}`) return refused(401, 'unauthenticated', 'no');
    return server.handle(r.method, url.pathname, r.body);
  };
  return served;
}
