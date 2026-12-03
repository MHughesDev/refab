// The Assistant chat's state, shared by the phone and the Windows window
// (app-socket.md): the socket's frames, the stored conversation, and what
// the page shows when the Assistant cannot answer. Platform-neutral: no
// socket, no UI. Each app holds the socket its own way (the window's lives
// in Rust) and renders the cards with its own views.

import type { AppEvent, AssistantUnavailableReason } from '../api/pending.ts';

/** Why the Assistant cannot answer (app-socket.md, "Degraded states"), with ADR-0038's. */
export type AssistantReason = AssistantUnavailableReason | 'turned_off' | 'tools_unsupported';

/** The model provider (ADR-0038). */
export type AssistantProvider = 'anthropic' | 'openai_compatible' | 'none';

/** `assistant.status`. */
export interface AssistantStatusFrame {
  type: 'assistant.status';
  available: boolean;
  reason?: AssistantReason;
  message?: string;
  provider?: AssistantProvider;
}

/** Every server → app frame (app-socket.md, "Server → app"). */
export type AssistantServerFrame =
  | AssistantStatusFrame
  | { type: 'assistant.text'; message_id: string; text: string }
  | { type: 'assistant.a2ui'; payload: unknown }
  | { type: 'user.text'; message_id: string; text: string }
  | { type: 'event'; event: AppEvent }
  | { type: 'design.progress'; design_id: string; task?: string; stage?: string; fraction?: number; message?: string; queued?: boolean }
  | { type: 'error'; code: string; message: string; message_id?: string };

/** One message of `GET /v1/assistant/conversation`. */
export interface ConversationMessage {
  message_id: string;
  role: 'user' | 'assistant';
  text: string;
  at: string;
}

/** `GET /v1/assistant` (only what the chat reads). */
export interface AssistantOverview {
  status: { available: boolean; reason?: AssistantReason; message?: string; provider?: AssistantProvider };
}

/** One line of the chat. */
export type ChatItem =
  | { kind: 'me'; id: string; text: string }
  | { kind: 'assistant'; id: string; text: string }
  | { kind: 'card'; id: string; surfaceId: string }
  | { kind: 'refused'; id: string; text: string };

/** What the page knows about the Assistant. `available` is null until the server says. */
export interface AssistantState {
  available: boolean | null;
  reason?: AssistantReason;
  message?: string;
  provider?: AssistantProvider;
}

/** The stored conversation as chat lines, oldest first. */
export function chatFromHistory(messages: readonly ConversationMessage[]): ChatItem[] {
  return messages
    .filter(m => typeof m.text === 'string' && typeof m.message_id === 'string')
    .map(m => ({ kind: m.role === 'user' ? ('me' as const) : ('assistant' as const), id: m.message_id, text: m.text }));
}

/** `item` added once: a line already there (the same ID) is not repeated. */
export function addItem(items: readonly ChatItem[], item: ChatItem): ChatItem[] {
  return items.some(i => i.id === item.id) ? [...items] : [...items, item];
}

/** History read after frames arrived: the stored lines first, then any newer line not in it. */
export function mergeHistory(history: readonly ChatItem[], live: readonly ChatItem[]): ChatItem[] {
  let out = [...history];
  for (const item of live) out = addItem(out, item);
  return out;
}

/** The Assistant's state after a status frame. */
export function statusOf(frame: Pick<AssistantStatusFrame, 'available' | 'reason' | 'message' | 'provider'>): AssistantState {
  return { available: frame.available === true, reason: frame.reason, message: frame.message, provider: frame.provider };
}

/** The one fix a degraded state offers (desktop-app.md, "Assistant"). */
export type AssistantFix = 'off' | 'enter_key' | 'settings';

export interface AssistantNotice {
  fix: AssistantFix;
  /** The status's message, shown as is, or the app's own words when there is none. */
  message: string;
}

const FALLBACK: Record<AssistantReason, string> = {
  turned_off: 'The Assistant is off. Turn it on in Settings, or connect Claude or another agent on your PC.',
  not_available: "The Assistant isn't available.",
  suspended_by_kill_switch: 'Agents are paused by the kill switch.',
  no_api_key: 'Enter your API key in Settings.',
  usage_cap_reached: "This month's limit is reached.",
  tools_unsupported: "This model can't use Refab's tools. Choose another model in Settings.",
  model_unreachable: "Can't reach the model. Try again later.",
};

/**
 * What the page shows instead of answering, or null while the Assistant
 * works (or before the server says). The key's own field is offered only for
 * the Anthropic key; an OpenAI-compatible key is bound to its address and is
 * entered in Settings.
 */
export function assistantNotice(state: AssistantState): AssistantNotice | null {
  if (state.available !== false) return null;
  const reason = state.reason ?? 'not_available';
  const message = state.message && state.message.trim() !== '' ? state.message : (FALLBACK[reason] ?? FALLBACK.not_available);
  if (reason === 'turned_off' || state.provider === 'none') return { fix: 'off', message };
  if (reason === 'no_api_key' && (state.provider ?? 'anthropic') === 'anthropic') return { fix: 'enter_key', message };
  return { fix: 'settings', message };
}
