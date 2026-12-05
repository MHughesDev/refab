// @refab/client: what the phone and the Windows window share (ADR-0035,
// desktop-app.md): the typed API client over an injected transport, the
// status words and the frame's logic, the projects reader, and the design
// tokens. Platform-neutral: no React Native, no Tauri, no DOM
// (tools/check_boundaries.py, B7). Each
// module is also importable on its own: `@refab/client/status/frame`.

export * from './api/transport.ts';
export * from './api/types.ts';
export * from './api/pending.ts';
export * from './api/projects.ts';
export * from './api/compute.ts';
export * from './api/remote-link.ts';
export * from './api/logbook.ts';
export * from './api/client.ts';
export * from './api/auto-approve.ts';
export * from './api/address.ts';
export * from './status/strip.ts';
export * from './status/frame.ts';
export * from './status/profile.ts';
export * from './status/catalog.ts';
export * from './status/slicer.ts';
export * from './status/logbook.ts';
export * from './theme/tokens.ts';
export * from './theme/icons.ts';
export * from './assistant/chat.ts';
export * from './assistant/settings.ts';
