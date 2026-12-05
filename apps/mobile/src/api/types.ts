// The REST types of the Refab server now live in @refab/client, shared with
// the Windows window (ADR-0035); this module keeps the app's import path.

export * from '@refab/client/api/types';

// --- The remote link at pairing (remote-link.md, "Keys and secrets") ---------
// The shared ClaimRequest/ClaimResponse (@refab/client) predate the link; the
// phone alone sends and reads these fields.

/** `POST /v1/pairing/claim` with the phone's link public key (64 lower-case hex). */
export interface LinkClaimRequest {
  code: string;
  name: string;
  link_key?: string;
}

/** The claim's answer from a PC with the remote link: its link key and `S` (secrets, once). */
export interface LinkClaimResponse {
  phone_id: string;
  credential: string;
  pc_link_key?: string;
  link_secret?: string;
  /** W-09: the PC turned this phone's remote access and the link on at pairing (the welcome screen's tick). */
  remote?: boolean;
}
