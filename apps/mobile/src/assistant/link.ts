// The app's live link to the PC while it is open: one WebSocket (the app
// socket, src/api/pending.ts) for the Assistant chat, its A2UI cards and the
// in-app events (ADR-0022 "Transport"; ADR-0028: no push).
//
// Only conversation goes out on it: the person's chat text, uploaded file
// IDs, and A2UI events from agent cards. Human-only cards never use it: their
// taps go through the renderer's HumanOnlyGate to the HTTP API. The design,
// project and scan tier cards get their kits here (P1-11, P1-17); a
// `design.progress` frame goes straight to the open cards of its design.

import { DesignProgressHub, RefabA2uiSession } from '#a2ui';
import type { ComputeKit, DesignKit, HumanOnlyApi, ProjectKit, RendererToAgentMessage, TransportMetadata } from '#a2ui';
import type { RefabClient } from '../api/client.ts';
import type { AppEvent, AppFrame, AssistantProvider, AssistantUnavailableReason, ServerFrame } from '../api/pending.ts';
import type { PinnedSocket, TransportError } from '../api/transport.ts';

export type LinkState = 'connecting' | 'open' | 'unreachable' | 'certificate_mismatch' | 'closed';

export type ChatEntry =
  | { id: string; kind: 'me'; text: string }
  | { id: string; kind: 'assistant'; text: string }
  | { id: string; kind: 'file'; text: string }
  | { id: string; kind: 'surface'; surfaceId: string };

export interface AssistantStatus {
  /** `null` until the PC says. */
  available: boolean | null;
  reason?: AssistantUnavailableReason;
  message?: string;
  /** The model provider the PC uses (`none` when the Assistant is off), so the chat can word its notice. */
  provider?: AssistantProvider;
}

export interface LinkSnapshot {
  link: LinkState;
  assistant: AssistantStatus;
  chat: readonly ChatEntry[];
  /** Newest first. */
  events: readonly AppEvent[];
}

export interface AppLinkOptions {
  client: RefabClient;
  humanOnlyApi: HumanOnlyApi;
  openUrl: (url: string) => void;
  /** The design cards' kit (P1-11); without it they say they are not available. */
  design?: DesignKit;
  /** The project cards' kit (P1-17). */
  projects?: ProjectKit;
  /** The scan tier card's kit (P1-17). */
  compute?: ComputeKit;
  newId?: () => string;
  reconnectMs?: number;
  setTimer?: (fn: () => void, ms: number) => unknown;
  clearTimer?: (handle: unknown) => void;
}

const MAX_EVENTS = 30;

function surfaceIdsCreated(payload: unknown): string[] {
  const list = Array.isArray(payload)
    ? payload
    : payload && typeof payload === 'object' && Array.isArray((payload as { messages?: unknown }).messages)
      ? (payload as { messages: unknown[] }).messages
      : [payload];
  const out: string[] = [];
  for (const m of list) {
    const create = m && typeof m === 'object' ? (m as { createSurface?: { surfaceId?: unknown } }).createSurface : undefined;
    if (create && typeof create.surfaceId === 'string') out.push(create.surfaceId);
  }
  return out;
}

let counter = 0;
function defaultId(): string {
  counter += 1;
  return `m${Date.now().toString(36)}${counter.toString(36)}`;
}

export class AppLink {
  readonly session: RefabA2uiSession;
  /** The socket's `design.progress` frames, for the open design cards. */
  readonly designProgress = new DesignProgressHub();
  private readonly client: RefabClient;
  private readonly newId: () => string;
  private readonly reconnectMs: number;
  private readonly setTimer: (fn: () => void, ms: number) => unknown;
  private readonly clearTimer: (handle: unknown) => void;
  private socket: PinnedSocket | undefined;
  private timer: unknown;
  private disposed = false;
  private state: LinkSnapshot = { link: 'closed', assistant: { available: null }, chat: [], events: [] };
  private readonly listeners = new Set<() => void>();

  constructor(options: AppLinkOptions) {
    this.client = options.client;
    this.newId = options.newId ?? defaultId;
    this.reconnectMs = options.reconnectMs ?? 5000;
    this.setTimer = options.setTimer ?? ((fn, ms) => setTimeout(fn, ms));
    this.clearTimer = options.clearTimer ?? (h => clearTimeout(h as ReturnType<typeof setTimeout>));
    this.session = new RefabA2uiSession({
      agent: { send: (message, metadata) => this.sendA2ui(message, metadata) },
      humanOnlyApi: options.humanOnlyApi,
      openUrl: options.openUrl,
      design: options.design ? { ...options.design, progress: this.designProgress } : undefined,
      projects: options.projects,
      compute: options.compute,
    });
  }

  snapshot(): LinkSnapshot {
    return this.state;
  }

  subscribe(listener: () => void): () => void {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  }

  private update(change: Partial<LinkSnapshot>): void {
    this.state = { ...this.state, ...change };
    for (const l of [...this.listeners]) l();
  }

  connect(): void {
    if (this.disposed || this.socket) return;
    this.update({ link: 'connecting' });
    let opened = false;
    const socket = this.client.openAppSocket({
      onOpen: () => {
        opened = true;
        if (this.socket === socket) this.update({ link: 'open' });
      },
      onMessage: text => {
        if (this.socket === socket) this.receive(text);
      },
      onClose: (_code: number, failure?: TransportError) => {
        if (this.socket !== socket) return;
        this.socket = undefined;
        if (this.disposed) return;
        let link: LinkState = 'closed';
        let assistant = this.state.assistant;
        if (failure?.kind === 'certificate_mismatch') {
          link = 'certificate_mismatch';
        } else if (failure && (failure.kind === 'unreachable' || failure.kind === 'no_path' || failure.kind === 'timeout')) {
          link = 'unreachable';
        } else if (!opened) {
          // The PC answered but would not open the socket: no Assistant here (yet).
          assistant = { available: false, reason: 'not_available' };
        }
        this.update({ link, assistant });
        if (link !== 'certificate_mismatch') this.timer = this.setTimer(() => this.connect(), this.reconnectMs);
      },
    });
    this.socket = socket;
  }

  private receive(text: string): void {
    let frame: ServerFrame;
    try {
      frame = JSON.parse(text) as ServerFrame;
    } catch {
      return;
    }
    if (!frame || typeof frame !== 'object') return;
    switch (frame.type) {
      case 'assistant.text':
        if (typeof frame.text === 'string') {
          this.update({ chat: [...this.state.chat, { id: String(frame.message_id ?? this.newId()), kind: 'assistant', text: frame.text }] });
        }
        return;
      case 'assistant.a2ui': {
        const created = surfaceIdsCreated(frame.payload);
        this.session.receive(frame.payload);
        const shown = new Set(this.state.chat.flatMap(e => (e.kind === 'surface' ? [e.surfaceId] : [])));
        // Only surfaces the renderer accepted are shown; a rejected message never appears.
        const added = created.filter(id => !shown.has(id) && this.session.getSurface(id));
        const kept = this.state.chat.filter(e => e.kind !== 'surface' || this.session.getSurface(e.surfaceId));
        this.update({ chat: [...kept, ...added.map(surfaceId => ({ id: `surface:${surfaceId}`, kind: 'surface' as const, surfaceId }))] });
        return;
      }
      case 'assistant.status':
        this.update({ assistant: { available: frame.available === true, reason: frame.reason, message: frame.message, provider: frame.provider } });
        return;
      case 'design.progress':
        this.designProgress.publish(frame);
        return;
      case 'event':
        if (frame.event && typeof frame.event.event_id === 'string') {
          const events = [frame.event, ...this.state.events.filter(e => e.event_id !== frame.event.event_id)].slice(0, MAX_EVENTS);
          this.update({ events });
        }
        return;
      default:
        return;
    }
  }

  private sendFrame(frame: AppFrame): boolean {
    if (!this.socket || this.state.link !== 'open') return false;
    this.socket.send(JSON.stringify(frame));
    return true;
  }

  private sendA2ui(message: RendererToAgentMessage, metadata?: TransportMetadata): void {
    this.sendFrame(metadata ? { type: 'a2ui', message, metadata } : { type: 'a2ui', message });
  }

  /** Sends the person's chat text to the Assistant; false when it cannot be sent now. */
  sendText(text: string): boolean {
    const trimmed = text.trim();
    if (trimmed.length === 0 || this.state.assistant.available === false) return false;
    const id = this.newId();
    if (!this.sendFrame({ type: 'user.text', message_id: id, text: trimmed })) return false;
    this.update({ chat: [...this.state.chat, { id, kind: 'me', text: trimmed }] });
    return true;
  }

  /** Tells the Assistant about a file the person uploaded. */
  sendFile(fileId: string, name: string): boolean {
    if (!this.sendFrame({ type: 'user.file', file_id: fileId, name })) return false;
    this.update({ chat: [...this.state.chat, { id: this.newId(), kind: 'file', text: name }] });
    return true;
  }

  dismissEvent(eventId: string): void {
    this.update({ events: this.state.events.filter(e => e.event_id !== eventId) });
  }

  dispose(): void {
    this.disposed = true;
    if (this.timer !== undefined) this.clearTimer(this.timer);
    const s = this.socket;
    this.socket = undefined;
    s?.close();
    this.session.dispose();
    this.listeners.clear();
  }
}

/** The degraded-mode notice, or `undefined` while the Assistant works. */
export function degradedNotice(snapshot: LinkSnapshot): string | undefined {
  if (snapshot.link === 'unreachable' || snapshot.link === 'certificate_mismatch') return undefined; // shown by the connection notice
  const keep = 'Printer status, approvals, Stop and the kill switch still work.';
  if (snapshot.assistant.available === false) {
    const why: Record<AssistantUnavailableReason, string> = {
      // W-11 (ADR-0060 item 8): calm, not an error.
      no_api_key: 'Use Claude on this PC, or add a key. Claude Code and Claude Desktop on your PC already use Refab. Or add an Anthropic API key here to chat in Refab.',
      model_unreachable: "The Refab Assistant can't reach its model right now.",
      usage_cap_reached: 'The Refab Assistant has reached the monthly usage cap you set.',
      suspended_by_kill_switch: 'Agents are paused by the kill switch until you turn them back on.',
      not_available: 'The Refab Assistant is not available on this PC right now.',
      // app-socket.md, "Degraded states": the PC's own sentences.
      turned_off: 'The Assistant is off. Turn it on in Settings, or connect Claude or another agent on your PC.',
      tools_unsupported: "This model can't use Refab's tools. Choose another model in Settings.",
    };
    return `${why[snapshot.assistant.reason ?? 'not_available'] ?? why.not_available} ${keep}`;
  }
  if (snapshot.link === 'closed') return `Reconnecting to the Refab Assistant… ${keep}`;
  return undefined;
}
