// Everything the renderer tells the agent, as A2UI v1.0 renderer-to-agent
// messages: actions, errors, and function-call traffic.
//
// web_core's `unifiedOutbound` mode already frames actions, RPC messages and
// errors raised while a message is processed. Errors raised later, while
// the surface renders or a function runs (UNKNOWN_COMPONENT_TYPE,
// CYCLIC_REFERENCE, EXPRESSION_ERROR, ...), are only emitted on
// `surface.onError`; this module frames and forwards those too, without
// sending an error that processing already reported a second time.

import type { A2uiErrorPayload, ComponentApi, MessageProcessor, ProcessableMessagePayload } from '@a2ui/web_core';

/** A renderer-to-agent message (renderer_to_agent.json). */
export type RendererToAgentMessage = { version: '1.0' } & Record<string, unknown>;

export type OutboundSend = (message: RendererToAgentMessage) => void;

const VALIDATION_CODES = new Set(['VALIDATION_FAILED', 'UNALLOWED_PARENT', 'UNALLOWED_CHILD']);

/** Frames a surface error payload as a v1.0 `error` message. */
export function frameSurfaceError(error: A2uiErrorPayload, fallbackSurfaceId: string): RendererToAgentMessage {
  const body: Record<string, unknown> = { code: error.code, message: error.message };
  if (typeof error.functionCallId === 'string') {
    body.functionCallId = error.functionCallId;
  } else {
    body.surfaceId = typeof error.surfaceId === 'string' ? error.surfaceId : fallbackSurfaceId;
  }
  if (VALIDATION_CODES.has(error.code)) {
    body.path = typeof error.path === 'string' ? error.path : '/';
  }
  return { version: '1.0', error: body };
}

function errorKey(code: unknown, message: unknown): string {
  return `${String(code)}\u0000${String(message)}`;
}

/**
 * Connects a MessageProcessor to the agent. Create it first, pass `listener`
 * as the processor's `outboundListener` with `unifiedOutbound: true`, then
 * `attach` the processor and send every inbound payload through `process`.
 */
export class A2uiOutbound {
  readonly listener: (message: unknown) => void;
  private readonly send: OutboundSend;
  private processing = 0;
  private reportedWhileProcessing: string[] = [];
  private pendingSurfaceErrors: RendererToAgentMessage[] = [];
  private disposed = false;
  private readonly unsubscribe: (() => void)[] = [];

  constructor(send: OutboundSend) {
    this.send = send;
    this.listener = message => {
      let m = message as RendererToAgentMessage;
      if (m && typeof m === 'object' && m.action && typeof m.action === 'object' && 'catalogId' in m.action) {
        // ActionPayload.catalogId is renderer-local; the wire action omits it.
        const { catalogId: _local, ...action } = m.action as Record<string, unknown>;
        m = { ...m, action };
      }
      if (this.processing > 0 && m && typeof m === 'object' && 'error' in m) {
        const e = m.error as { code?: unknown; message?: unknown };
        this.reportedWhileProcessing.push(errorKey(e.code, e.message));
      }
      this.emit(m);
    };
  }

  attach(processor: MessageProcessor<ComponentApi>): void {
    const sub = processor.model.onError.subscribe(error => {
      const framed = frameSurfaceError(error, typeof error.surfaceId === 'string' ? error.surfaceId : '');
      if (this.processing > 0) {
        this.pendingSurfaceErrors.push(framed);
      } else {
        this.emit(framed);
      }
    });
    this.unsubscribe.push(() => sub.unsubscribe());
  }

  /** Applies inbound messages, forwarding any error exactly once. */
  process(processor: MessageProcessor<ComponentApi>, payload: unknown): void {
    this.processing++;
    try {
      processor.processMessages(payload as ProcessableMessagePayload);
    } finally {
      this.processing--;
      if (this.processing === 0) this.flush();
    }
  }

  private flush(): void {
    const reported = this.reportedWhileProcessing;
    const pending = this.pendingSurfaceErrors;
    this.reportedWhileProcessing = [];
    this.pendingSurfaceErrors = [];
    for (const framed of pending) {
      const e = framed.error as { code?: unknown; message?: unknown };
      const i = reported.indexOf(errorKey(e.code, e.message));
      if (i >= 0) {
        reported.splice(i, 1);
      } else {
        this.emit(framed);
      }
    }
  }

  private emit(message: RendererToAgentMessage): void {
    if (!this.disposed) this.send(message);
  }

  dispose(): void {
    this.disposed = true;
    for (const u of this.unsubscribe.splice(0)) u();
  }
}
