// Settings → Assistant (ADR-0038; app-ui.md, app-socket.md "Usage meter",
// "Settings", "Check connection", "The model API keys"), shared by the phone
// and the Windows app: the shape of `GET /v1/assistant`, the form a person
// edits, what `Save` sends, the key's state for an address, and the plain
// words for every outcome. Platform-neutral: no UI, no transport.
//
// Everything here is a person's: the screens call the routes only from the
// person's own press (rule 6). A key never passes through this module: the
// server answers only whether one is set and for which origin (rule 5).

import type { AssistantProvider, AssistantReason } from './chat.ts';

/** The Anthropic model the form starts with (configuration.md, "Assistant"). */
export const DEFAULT_ANTHROPIC_MODEL = 'claude-sonnet-5-5';

/** `GET /v1/assistant`'s `settings`. */
export interface AssistantSettings {
  provider: AssistantProvider;
  /** The OpenAI-compatible address, kept (unused) under the other providers. */
  base_url: string | null;
  model: string;
  monthly_cap_tokens: number;
  retention_days: number;
  /** Raised by each change; `Save` sends it as `base_version`. */
  version: number;
}

/** `GET /v1/assistant`'s `keys`: whether each key is set, never a key. */
export interface AssistantKeys {
  model_api_key: { set: boolean };
  openai_compatible_api_key: { set: boolean; origin: string | null; matches: boolean };
}

/** This month's usage. */
export interface AssistantUsage {
  month: string;
  used_tokens: number;
  cap_tokens: number;
  /** Some of the month's count was estimated (an endpoint reported none). */
  estimated: boolean;
}

export type CheckOutcome = 'works' | 'no_tool_calls' | 'key_refused' | 'unreachable';

/** A Check connection's result (`POST /v1/assistant/check`, and `GET /v1/assistant`'s `check`). */
export interface AssistantCheck {
  outcome: CheckOutcome;
  detail?: string;
  /** One line for the person, shown as is. */
  message: string;
  at: string;
  provider: AssistantProvider;
  base_url: string | null;
  model: string;
}

/** `GET /v1/assistant` (and `PATCH /v1/assistant/settings`'s answer). */
export interface AssistantDocument {
  settings: AssistantSettings;
  keys: AssistantKeys;
  usage: AssistantUsage;
  status: { available: boolean; reason?: AssistantReason; message?: string; provider?: AssistantProvider };
  check: AssistantCheck | null;
}

/** `PATCH /v1/assistant/settings`: only the keys that changed, and the version the person saw. */
export interface AssistantSettingsChange {
  provider?: AssistantProvider;
  base_url?: string | null;
  model?: string;
  monthly_cap_tokens?: number;
  retention_days?: number;
  base_version: number;
  /** The person is saving this proposal (`spr_…`; app-socket.md, "Settings"). */
  proposal_id?: string;
}

/** `GET /v1/assistant/models`. */
export interface AssistantModelsResponse {
  models: string[];
}

/** The two model keys, by their secret names (`PUT /v1/secrets/{name}`). */
export type ModelKeyName = 'model-api-key' | 'openai-compatible-api-key';

/** The key the provider uses, or none under Off. */
export function keyNameFor(provider: AssistantProvider): ModelKeyName | null {
  if (provider === 'anthropic') return 'model-api-key';
  if (provider === 'openai_compatible') return 'openai-compatible-api-key';
  return null;
}

// --- The provider choice ---------------------------------------------------------

export interface ProviderChoice {
  provider: AssistantProvider;
  label: string;
  line: string;
}

/** The three choices, in order, as the spec words them. */
export const PROVIDER_CHOICES: readonly ProviderChoice[] = [
  { provider: 'anthropic', label: 'Anthropic', line: 'Claude, with your Anthropic API key.' },
  { provider: 'openai_compatible', label: 'OpenAI-compatible', line: 'A cloud provider, or a model on this PC or your network.' },
  { provider: 'none', label: 'Off', line: 'No built-in Assistant. Use an agent on your PC instead.' },
];

export const OPENAI_COMPATIBLE_LINE = 'Smaller models may use tools less reliably.';
export const ADDRESS_HINT = 'http://127.0.0.1:11434/v1';
export const ADDRESS_LINE = 'http only for this PC or your local network; https for anything else.';
export const KEY_OPTIONAL_LINE = 'Most models on your own PC need no key.';
export const ESTIMATED_LINE = "This address doesn't report usage, so Refab estimates it.";
export const SAVE_ADDRESS_FIRST = 'Save the address first.';
export const ADDRESS_CHANGED = 'The address changed. Check it, then enter the key again.';

// --- Origins (safety-policy.md, "Keys bound to their origin") ---------------------

const DEFAULT_PORT: Record<string, string> = { http: '80', https: '443' };

/**
 * The origin of an address as the server writes it: scheme, host in lower
 * case, and the port with the scheme's default made explicit
 * (`https://openrouter.ai:443`). Null when it is not an http or https URL
 * with a host. A plain parser, since the phone's runtime has no full `URL`.
 */
export function originOf(address: string | null | undefined): string | null {
  if (typeof address !== 'string') return null;
  const m = /^([A-Za-z][A-Za-z0-9+.-]*):\/\/([^/?#]*)/.exec(address.trim());
  if (!m) return null;
  const scheme = m[1].toLowerCase();
  if (!(scheme in DEFAULT_PORT)) return null;
  const authority = m[2].slice(m[2].lastIndexOf('@') + 1);
  const hp = /^(\[[^\]]*\]|[^:]*)(?::(\d*))?$/.exec(authority);
  if (!hp || hp[1] === '' || hp[1] === '[]') return null;
  const host = hp[1].toLowerCase();
  const port = hp[2] && hp[2] !== '' ? String(Number(hp[2])) : DEFAULT_PORT[scheme];
  if (Number(port) > 65535) return null;
  return `${scheme}://${host}:${port}`;
}

/** An origin as a person reads it: the scheme's default port left out (`https://openrouter.ai`). */
export function displayOrigin(origin: string): string {
  const m = /^(https?):\/\/(.+):(\d+)$/.exec(origin);
  if (!m) return origin;
  return DEFAULT_PORT[m[1]] === m[3] ? `${m[1]}://${m[2]}` : origin;
}

// --- The form ------------------------------------------------------------------------

/** What the screen holds while the person edits: text, as typed. */
export interface AssistantForm {
  provider: AssistantProvider;
  baseUrl: string;
  model: string;
  cap: string;
  retention: string;
}

/** The form as the saved settings fill it. */
export function formFrom(settings: AssistantSettings): AssistantForm {
  return {
    provider: settings.provider,
    baseUrl: settings.base_url ?? '',
    model: settings.model,
    cap: String(settings.monthly_cap_tokens),
    retention: String(settings.retention_days),
  };
}

/**
 * The person picks a provider. Nothing is sent. Anthropic starts with its
 * default model when the field holds none that fits it; OpenAI-compatible
 * keeps the address and starts with an empty model when the field holds the
 * Anthropic default (the person types or picks one); Off keeps everything.
 */
export function chooseProvider(form: AssistantForm, provider: AssistantProvider): AssistantForm {
  if (provider === form.provider) return form;
  let model = form.model;
  if (provider === 'anthropic' && !ANTHROPIC_MODEL.test(model.trim())) model = DEFAULT_ANTHROPIC_MODEL;
  if (provider === 'openai_compatible' && model.trim() === DEFAULT_ANTHROPIC_MODEL) model = '';
  return { ...form, provider, model };
}

const ANTHROPIC_MODEL = /^[a-z0-9.-]{1,64}$/;
const OPENAI_MODEL = /^[A-Za-z0-9._\-:/@+]{1,128}$/;

function wholeNumber(text: string, min: number, max: number): number | null {
  const t = text.trim();
  if (!/^\d+$/.test(t)) return null;
  const n = Number(t);
  return Number.isSafeInteger(n) && n >= min && n <= max ? n : null;
}

/** Why `Save` is not offered yet, in plain words, or null when the form can be saved. */
export function formProblem(form: AssistantForm): string | null {
  if (form.provider === 'openai_compatible') {
    if (form.baseUrl.trim() === '') return 'Enter the address.';
    if (form.model.trim() === '') return 'Enter the model.';
    if (!OPENAI_MODEL.test(form.model.trim())) return 'The model is letters, numbers and . _ - : / @ +, without spaces.';
  }
  if (form.provider === 'anthropic') {
    if (form.model.trim() === '') return 'Enter the model.';
    if (!ANTHROPIC_MODEL.test(form.model.trim())) return 'The model is lower-case letters, numbers, . and -.';
  }
  if (wholeNumber(form.cap, 1, 1e12) === null) return 'The monthly limit is a whole number of tokens.';
  if (wholeNumber(form.retention, 1, 3650) === null) return 'Keep chat for 1 to 3650 days.';
  return null;
}

/**
 * The one change `Save` sends: only the keys that differ from the saved
 * settings, with `base_version`; null when nothing changed or the form
 * cannot be saved. Off sends only the provider (and what else the person
 * changed), keeping the address and model for later.
 */
export function changeFrom(saved: AssistantSettings, form: AssistantForm): AssistantSettingsChange | null {
  if (formProblem(form) !== null) return null;
  const change: AssistantSettingsChange = { base_version: saved.version };
  if (form.provider !== saved.provider) change.provider = form.provider;
  const baseUrl = form.baseUrl.trim();
  if (baseUrl !== (saved.base_url ?? '') && !(baseUrl === '' && form.provider !== 'openai_compatible')) {
    change.base_url = baseUrl === '' ? null : baseUrl;
  }
  const model = form.model.trim();
  if (model !== saved.model && !(form.provider === 'none' && model === '')) change.model = model;
  const cap = wholeNumber(form.cap, 1, 1e12);
  if (cap !== null && cap !== saved.monthly_cap_tokens) change.monthly_cap_tokens = cap;
  const retention = wholeNumber(form.retention, 1, 3650);
  if (retention !== null && retention !== saved.retention_days) change.retention_days = retention;
  return Object.keys(change).length > 1 ? change : null;
}

/** A saved change that moves where requests go (provider, address or model) runs Check connection after it. */
export function changesTarget(change: AssistantSettingsChange): boolean {
  return change.provider !== undefined || change.base_url !== undefined || change.model !== undefined;
}

/** Whether the saved settings moved where requests go: Check connection runs after the save, unless the Assistant is now off. */
export function checkAfterSave(before: AssistantSettings, after: AssistantSettings): boolean {
  if (after.provider === 'none') return false;
  return before.provider !== after.provider || (before.base_url ?? null) !== (after.base_url ?? null) || before.model !== after.model;
}

// --- A proposal of the Assistant's settings (app-socket.md, "Settings", "Proposals"; M1-32) ---

/** The Assistant's settings an agent may propose, by their keys. */
export const ASSISTANT_KEYS = [
  'assistant.provider',
  'assistant.base_url',
  'assistant.model',
  'assistant.monthly_cap_tokens',
  'assistant.retention_days',
] as const;
export type AssistantKey = (typeof ASSISTANT_KEYS)[number];

/** Whether a proposal is of the Assistant's settings: every key is one of them (a proposal never mixes them with others). */
export function isAssistantProposal(proposal: { scope: string; items: readonly { key: string }[] }): boolean {
  return proposal.scope === 'install' && proposal.items.length > 0 && proposal.items.every(i => (ASSISTANT_KEYS as readonly string[]).includes(i.key));
}

/** The saved settings as a proposal's keys see them (`assistant.model` → the model). */
export function assistantValues(settings: AssistantSettings): Record<AssistantKey, unknown> {
  return {
    'assistant.provider': settings.provider,
    'assistant.base_url': settings.base_url,
    'assistant.model': settings.model,
    'assistant.monthly_cap_tokens': settings.monthly_cap_tokens,
    'assistant.retention_days': settings.retention_days,
  };
}

/**
 * The person's `Save` on an Assistant proposal: the values on the card's
 * screen as one change with `base_version` and `proposal_id`
 * (`PATCH /v1/assistant/settings`). Only the address may be cleared; a key
 * that is not one of the Assistant's settings, or a value of the wrong type,
 * throws and nothing is sent.
 */
export function proposalChange(
  values: { set: Record<string, unknown>; unset: readonly string[] },
  baseVersion: number,
  proposalId: string,
): AssistantSettingsChange {
  const change: AssistantSettingsChange = { base_version: baseVersion, proposal_id: proposalId };
  for (const key of values.unset) {
    if (key !== 'assistant.base_url') throw new Error(`${key} needs a value.`);
    change.base_url = null;
  }
  for (const [key, value] of Object.entries(values.set)) {
    switch (key) {
      case 'assistant.provider':
        if (!PROVIDER_CHOICES.some(c => c.provider === value)) throw new Error('Choose a provider.');
        change.provider = value as AssistantProvider;
        break;
      case 'assistant.base_url':
      case 'assistant.model': {
        if (typeof value !== 'string') throw new Error(`${key} is text.`);
        if (key === 'assistant.base_url') change.base_url = value.trim();
        else change.model = value.trim();
        break;
      }
      case 'assistant.monthly_cap_tokens':
      case 'assistant.retention_days':
        if (typeof value !== 'number' || !Number.isSafeInteger(value)) throw new Error(`${key} is a whole number.`);
        if (key === 'assistant.monthly_cap_tokens') change.monthly_cap_tokens = value;
        else change.retention_days = value;
        break;
      default:
        throw new Error(`${key} is not one of the Assistant's settings.`);
    }
  }
  return change;
}

// --- The key ------------------------------------------------------------------------------

/**
 * The key field's state:
 * - `none`: Off, no key field;
 * - `set` / `not_set`: as the server says (Anthropic, or OpenAI-compatible
 *   for the address the key was entered for, with `origin` to show);
 * - `enter_again`: an OpenAI-compatible key is stored for another origin
 *   than the address on the screen (typed or saved): the server will not
 *   send it there, so the person enters it again (or removes it).
 */
export type KeyState =
  | { kind: 'none' }
  | { kind: 'not_set' }
  | { kind: 'set'; origin?: string }
  | { kind: 'enter_again'; origin: string | null };

export function keyState(doc: Pick<AssistantDocument, 'keys' | 'settings'>, form: Pick<AssistantForm, 'provider' | 'baseUrl'>): KeyState {
  if (form.provider === 'none') return { kind: 'none' };
  if (form.provider === 'anthropic') return doc.keys.model_api_key.set ? { kind: 'set' } : { kind: 'not_set' };
  const key = doc.keys.openai_compatible_api_key;
  if (!key.set) return { kind: 'not_set' };
  // What happens once this screen is saved: the key goes only to its own origin.
  if (!key.origin || originOf(form.baseUrl) !== key.origin) return { kind: 'enter_again', origin: key.origin };
  return { kind: 'set', origin: key.origin };
}

/** The key's one status line. */
export function keyStatusText(state: KeyState): string {
  switch (state.kind) {
    case 'none':
      return '';
    case 'not_set':
      return 'Not set';
    case 'set':
      return state.origin ? `Set for ${displayOrigin(state.origin)}` : 'Set';
    case 'enter_again':
      return 'Enter it again for the new address';
  }
}

/**
 * The origin an OpenAI-compatible key would be stored for: the saved
 * address's, and only while the address on the screen is that same address
 * (the key is always entered for the address the person sees). Null: save
 * the address first.
 */
export function keyOrigin(saved: AssistantSettings, form: Pick<AssistantForm, 'baseUrl'>): string | null {
  if (saved.base_url === null || form.baseUrl.trim() !== saved.base_url) return null;
  return originOf(saved.base_url);
}

// --- Words ------------------------------------------------------------------------------

/** A refused address (`422 invalid_value`, `detail.reason`), in the words of the address rule. */
export function addressRefusal(reason: string | undefined): string {
  switch (reason) {
    case 'http_needs_local_address':
      return 'Use https for this address.';
    case 'credentials_in_url':
      return 'Remove the name and password from the address.';
    case 'query_or_fragment':
      return 'Remove the part after ? or #.';
    case 'own_address':
      return "That's Refab's own address.";
    case 'address_not_allowed':
      return "Refab can't send anything to that address.";
    default:
      return 'Use an address that starts with https:// or http://.';
  }
}

export interface CheckView {
  /** The mark's word. */
  label: string;
  /** Green for works, amber for the rest. */
  tone: 'ok' | 'attention';
  /** The server's one line, shown as is. */
  message: string;
}

const CHECK_LABEL: Record<CheckOutcome, string> = {
  works: 'Works',
  no_tool_calls: "Can't use tools",
  key_refused: 'Key refused',
  unreachable: "Can't reach it",
};

const CHECK_FALLBACK: Record<CheckOutcome, string> = {
  works: "Works. The model can use Refab's tools.",
  no_tool_calls: "Reached, but this model can't use tools. Choose a model that supports tool calling.",
  key_refused: 'The key was refused.',
  unreachable: "Can't reach the address.",
};

/** A check's outcome as the screen shows it: a mark and one line. */
export function checkView(check: Pick<AssistantCheck, 'outcome' | 'message'>): CheckView {
  const outcome: CheckOutcome = check.outcome in CHECK_LABEL ? check.outcome : 'unreachable';
  const message = typeof check.message === 'string' && check.message.trim() !== '' ? check.message : CHECK_FALLBACK[outcome];
  return { label: CHECK_LABEL[outcome], tone: outcome === 'works' ? 'ok' : 'attention', message };
}

/** Why a check did not run (`409`, `429`), in plain words. */
export function checkRefusal(code: string): string {
  switch (code) {
    case 'check_running':
      return 'A check is already running.';
    case 'rate_limited':
      return 'Wait a minute, then check again.';
    case 'usage_cap_reached':
      return "This month's limit is reached.";
    case 'turned_off':
      return 'The Assistant is off: there is nothing to check.';
    default:
      return "The check didn't run. Try again.";
  }
}

/** Tokens in few characters: `1.2 M`, `350 k`, `999`. */
export function tokens(n: number): string {
  const one = (x: number): string => (Math.round(x * 10) / 10).toString();
  if (n >= 1e6) return `${one(n / 1e6)} M`;
  if (n >= 1e3) return `${one(n / 1e3)} k`;
  return String(Math.max(0, Math.round(n)));
}

/** This month's use under the limit: `1.2 M of 5 M tokens this month`, `about` when estimated. */
export function usageLine(usage: AssistantUsage): string {
  return `${usage.estimated ? 'about ' : ''}${tokens(usage.used_tokens)} of ${tokens(usage.cap_tokens)} tokens this month`;
}

// --- The chat's notice (app-ui.md, the conversation) ----------------------------------------

/**
 * The one button the phone's chat offers under a degraded notice, or null:
 * `Enter your API key` for `no_api_key`; `Assistant settings` for
 * `tools_unsupported`, and for `model_unreachable` when the message is about
 * the address (`app-socket.md`, "Degraded states").
 */
export function chatNoticeButton(reason: string | undefined, message: string | undefined): 'enter_key' | 'settings' | null {
  if (reason === 'no_api_key') return 'enter_key';
  if (reason === 'tools_unsupported') return 'settings';
  if (reason === 'model_unreachable' && typeof message === 'string' && /\baddress\b/i.test(message)) return 'settings';
  return null;
}

/** The chat when the Assistant is off (`turned_off`): its heading and its one muted line. */
export const ASSISTANT_OFF_HEADING = 'The Assistant is off';
export const ASSISTANT_OFF_LINE = 'Use Claude or another agent on your PC: open the Windows app, then Phones & agents.';
