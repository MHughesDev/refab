// One Assistant conversation's A2UI state: the surfaces the Assistant put in
// the chat, their data models, and the two channels around them.
//
// - Inbound: A2UI v1.0 messages from the Assistant (they arrive on the app's
//   WebSocket to the API beside chat text, ADR-0022). Each is checked by
//   the Refab guard, then applied by @a2ui/web_core's MessageProcessor,
//   which validates it against the basic and Refab catalogs only.
// - Outbound to the agent: A2UI `action` events from agent cards, renderer
//   errors, and function-call messages (outbound.ts).
// - Human-only actions never use the agent channel: their cards call the
//   `HumanOnlyGate`, which calls the Refab API (human-only.ts).

import { MessageProcessor } from '@a2ui/web_core';
import type { ComponentApi, RendererCapabilities, SurfaceModel } from '@a2ui/web_core';
import { createBasicCatalog, createRefabCatalog } from './catalogs.ts';
import type { RendererCatalog } from './catalogs.ts';
import { checkAgentMessage } from './guard.ts';
import { HumanOnlyGate } from './human-only.ts';
import type { HumanOnlyApi } from './human-only.ts';
import type { DesignKit } from './design.ts';
import type { ComputeKit, ProjectKit } from './project.ts';
import { A2uiOutbound } from './outbound.ts';
import type { RendererToAgentMessage } from './outbound.ts';

export type { RendererToAgentMessage };

export const A2UI_VERSION = '1.0';

/** Transport metadata sent beside a message (A2UI "Metadata support"). */
export interface TransportMetadata {
  /** Data models of surfaces created with `sendDataModel: true`, on actions. */
  a2uiRendererDataModel?: Record<string, unknown>;
}

/** The app's channel to the Assistant (the chat WebSocket). */
export interface AgentChannel {
  send(message: RendererToAgentMessage, metadata?: TransportMetadata): void;
}

export interface RefabA2uiSessionOptions {
  agent: AgentChannel;
  humanOnlyApi: HumanOnlyApi;
  /** Opens a URL for the basic catalog's `openUrl` (React Native: Linking.openURL). */
  openUrl: (url: string) => void;
  locale?: string;
  now?: () => number;
  /** The design cards' API and device parts (P1); without them those cards say they are not available. */
  design?: DesignKit;
  /** The project cards' API and the share sheet (P1); without them those cards say they are not available. */
  projects?: ProjectKit;
  /** The scan tier card's API (P1); without it the card says it is not available. */
  compute?: ComputeKit;
}

function surfaceIdOf(body: unknown): string | undefined {
  if (body && typeof body === 'object' && typeof (body as { surfaceId?: unknown }).surfaceId === 'string') {
    return (body as { surfaceId: string }).surfaceId;
  }
  return undefined;
}

function messageKind(message: Record<string, unknown>): string | undefined {
  return Object.keys(message).find(k => k !== 'version');
}

/** Splits a payload into envelopes: one message, a list, or `{messages: [...]}`. */
function envelopes(payload: unknown): unknown[] {
  if (Array.isArray(payload)) return payload;
  if (payload && typeof payload === 'object' && Array.isArray((payload as { messages?: unknown }).messages)) {
    return (payload as { messages: unknown[] }).messages;
  }
  return [payload];
}

export class RefabA2uiSession {
  readonly processor: MessageProcessor<ComponentApi>;
  readonly humanOnly: HumanOnlyGate;
  readonly catalogs: readonly RendererCatalog[];
  private readonly agent: AgentChannel;
  private readonly outbound: A2uiOutbound;
  private disposed = false;

  constructor(options: RefabA2uiSessionOptions) {
    this.agent = options.agent;
    this.humanOnly = new HumanOnlyGate(options.humanOnlyApi, options.now, options.design, { projects: options.projects, compute: options.compute });
    this.catalogs = [
      createBasicCatalog({ openUrl: options.openUrl, locale: options.locale }),
      createRefabCatalog(),
    ];
    this.outbound = new A2uiOutbound(message => this.sendToAgent(message));
    this.processor = new MessageProcessor<ComponentApi>([...this.catalogs], undefined, {
      version: A2UI_VERSION,
      outboundListener: this.outbound.listener,
      unifiedOutbound: true,
      reportErrorsOnly: true,
    });
    this.outbound.attach(this.processor);
  }

  /** The capabilities to advertise to the Assistant: the two catalogs, nothing inline. */
  capabilities(): RendererCapabilities {
    return this.processor.getRendererCapabilities({ version: A2UI_VERSION });
  }

  getSurface(surfaceId: string): SurfaceModel<ComponentApi> | undefined {
    return this.processor.getSurface(surfaceId);
  }

  /** Applies one payload from the Assistant (a message, a list, or `{messages}`). */
  receive(payload: unknown): void {
    if (this.disposed) return;
    for (const envelope of envelopes(payload)) {
      this.receiveOne(envelope);
    }
  }

  private receiveOne(envelope: unknown): void {
    if (!envelope || typeof envelope !== 'object' || Array.isArray(envelope)) {
      this.sendError('INVALID_MESSAGE', 'An A2UI message must be a JSON object.', undefined);
      return;
    }
    const message = envelope as Record<string, unknown>;
    const kind = messageKind(message);
    const surfaceId = kind ? surfaceIdOf(message[kind]) : undefined;
    if (message.version !== A2UI_VERSION) {
      this.sendError('UNSUPPORTED_VERSION', `This renderer speaks A2UI ${A2UI_VERSION} only.`, surfaceId);
      return;
    }
    const violations = checkAgentMessage(message);
    if (violations.length > 0) {
      const first = violations[0];
      this.sendToAgent({
        version: '1.0',
        error: {
          code: 'VALIDATION_FAILED',
          surfaceId: surfaceId ?? '',
          path: first.path,
          message: `${first.message} The message was not applied.`,
        },
      });
      return;
    }
    this.outbound.process(this.processor, message);
  }

  private sendError(code: string, text: string, surfaceId: string | undefined): void {
    this.sendToAgent({ version: '1.0', error: { code, message: text, surfaceId: surfaceId ?? '' } });
  }

  private sendToAgent(message: RendererToAgentMessage): void {
    if (this.disposed) return;
    let metadata: TransportMetadata | undefined;
    if ('action' in message) {
      const dataModel = this.processor.getRendererDataModel(A2UI_VERSION);
      if (dataModel && Object.keys(dataModel).length > 0) {
        metadata = { a2uiRendererDataModel: dataModel };
      }
    }
    this.agent.send(message, metadata);
  }

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.outbound.dispose();
    this.processor.dispose();
  }
}
