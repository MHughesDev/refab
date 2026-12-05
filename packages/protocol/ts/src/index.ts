// @refab/protocol: TypeScript types for the bridge <-> hub protocol v0.
// The types are generated from the Rust crate refab-protocol (`just schema`);
// the spec is docs/specs/bridge-hub-protocol.md.
export type * from "./generated.ts";

/** Protocol major version (envelope `v`). */
export const PROTOCOL_VERSION = 0;
/** Longest allowed command lifetime, `expires_at - ts`, in seconds (ADR-0016). */
export const MAX_COMMAND_LIFETIME_S = 600;
/** Default command lifetime in seconds (ADR-0003, ADR-0016). */
export const DEFAULT_COMMAND_LIFETIME_S = 60;
