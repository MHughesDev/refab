// PENDING: request and response shapes for server routes that do not exist
// yet, or that answer `501` until another work package builds them. Each is
// defined from the spec named beside it, in this one file, so the server
// packages can match them (or change them here) when they build the route.
//
// - Approve, deny, bed-clear, cancel, the job view and the kill switch:
//   M1-10. The routes exist in services/api/src/http/mod.rs but answer
//   `501 not_implemented`; the job read and the approval-request read do not
//   exist.
// - The app socket (Assistant chat, A2UI and in-app events): M1-14 (chat),
//   M1-10 (events).
// - The printer access code for an existing printer: no route yet
//   (`POST /v1/printers` takes it only when a printer is added).
// - `user_id` on `GET /v1/me`: the phone needs its person ID to sign the
//   standing bed-clear acknowledgment (configuration.md, Approval mode).
//
// Every route here is on the local-network listener, with the phone's
// device credential, like every other `/v1/…` route.

import type { JobId, PrinterId } from '@refab/protocol';

// --- Approval requests (safety-policy.md "Approval modes"; ADR-0015, ADR-0022)

export type ApprovalStatus = 'pending' | 'approved' | 'denied' | 'expired';

/**
 * PENDING (M1-10). `GET /v1/approvals/{approval_request_id}` →
 * `{approval_request}`. Everything an approval card shows comes from here,
 * never from the agent (ADR-0022).
 */
export interface ApprovalRequestRecord {
  approval_request_id: string;
  job_id: JobId;
  status: ApprovalStatus;
  job_name: string;
  printer_id: PrinterId;
  printer_name: string;
  material: string;
  nozzle_c: number;
  bed_c: number;
  estimated_s: number;
  /** Who asked: an agent grant's name (`Refab Assistant`, `Claude Desktop`) or a person. */
  requested_by: { kind: 'agent' | 'person'; name: string };
  /** The printer's `safety.require_bed_clear`, resolved. */
  bed_clear_required: boolean;
  /** M2: the G-code this request approves; with `printer_id`, what the approval is bound to (ADR-0046). */
  gcode_sha256?: string | null;
  /** M2: the router chose the printer: the card says `Picked for you`. */
  routed?: boolean;
}

export interface ApprovalRequestResponse {
  approval_request: ApprovalRequestRecord;
}

/**
 * PENDING (M1-10; the route answers 501). `POST /v1/jobs/{job_id}/approve`.
 * `bed_clear_confirmed` is the person's tick on the card. Whether it is
 * fresh enough at start time is the server's decision (ADR-0015): a job that
 * waits in the queue asks again with `job.awaiting_bed_clear`.
 */
export interface ApproveRequest {
  approval_request_id: string;
  bed_clear_confirmed: boolean;
}

/** PENDING (M1-10; the route answers 501). `POST /v1/jobs/{job_id}/deny`. */
export interface DenyRequest {
  approval_request_id: string;
}

/** PENDING (M1-10; the route answers 501). `POST /v1/jobs/{job_id}/bed-clear`: a person confirms at start time. */
export interface BedClearRequest {
  confirmed: true;
}

/** PENDING (M1-10; the route answers 501). `POST /v1/jobs/{job_id}/cancel`, body `{}`. */
export type CancelRequest = Record<string, never>;

/** `POST /v1/kill-switch` and `POST /v1/kill-switch/release`, body `{}`. */
export type KillSwitchRequest = Record<string, never>;

/** PENDING (M1-10). `GET /v1/jobs/{job_id}` → `{job}`. */
export interface JobRecord {
  job_id: JobId;
  name: string;
  printer_id: PrinterId | null;
  printer_name: string | null;
  /** A print job state (job-lifecycle.md). */
  state: string;
  /** For `paused`: `command`, or `fault:<reason>`. */
  pause_reason?: string | null;
  /** The open approval request (`apr_…`), while `awaiting_approval`. */
  approval_request_id?: string | null;
  /** 1 = next on its printer; only while `queued`. */
  queue_position?: number | null;
  /** M2 (jobs-api.md, "Routing (M2)"): it named its printer, or the router chose it. */
  routing?: 'fixed' | 'best';
  /** M2: the last time the router placed or moved it. */
  routed?: JobRouted | null;
  /** M2: `printer` while a job to re-route finds no other printer. */
  waiting_for?: 'printer' | null;
  /** M2: the slicer profile its G-code was made with; `null` for uploaded G-code. */
  slice_profile_sha256?: string | null;
  /** M2: the name of the printer it was moved from, for `Moved from <printer>`. */
  routed_from_name?: string | null;
  /** RFC 3339. */
  created_at?: string;
  /** RFC 3339. */
  updated_at?: string;
}

/** M2: where the router placed or moved a job (jobs-api.md, "Job"). */
export interface JobRouted {
  /** RFC 3339. */
  at: string;
  /** The printer it was on before, when it was moved. */
  from_printer_id?: PrinterId | null;
  /** `picked`, or why it was moved (`printer_offline`, `printer_disabled`, …). */
  reason: string;
}

/** `GET /v1/kill-switch` → `{kill_switch}` (jobs-api.md, "Kill switch"). */
export interface KillSwitchState {
  engaged: boolean;
  /** RFC 3339. */
  engaged_at?: string | null;
  engaged_by?: unknown;
}

export interface KillSwitchResponse {
  kill_switch: KillSwitchState;
}

export interface JobResponse {
  job: JobRecord;
}

// --- Secrets ------------------------------------------------------------------

/**
 * `PUT /v1/printers/{printer_id}/access-code` (M2) → `200 {relayed, check}`.
 * The value goes once to the bridge's DPAPI store and is never read back.
 */
export interface AccessCodeRequest {
  value: string;
}

/** PENDING: the field `GET /v1/me` should add for a phone: its person ID (`usr_…`). */
export interface MePendingFields {
  user_id?: string;
}

// --- The app socket (ADR-0022 "Transport"; architecture "Notifications") ------

/**
 * PENDING (M1-14, M1-10). `GET /v1/app/socket`: a WebSocket on the
 * local-network listener, opened with the device credential. It carries
 * the Assistant chat, its A2UI messages, and the in-app events while the
 * app is open (there is no push, ADR-0028). It never carries a human-only
 * action: those are HTTP requests (safety-policy.md "Human-only actions").
 */
export const APP_SOCKET_PATH = '/v1/app/socket';

/**
 * Why the Assistant cannot answer (app-socket.md, "Degraded states"): the
 * app shows a degraded-mode notice. `turned_off` and `tools_unsupported`
 * are ADR-0038's.
 */
export type AssistantUnavailableReason =
  | 'turned_off'
  | 'not_available'
  | 'suspended_by_kill_switch'
  | 'no_api_key'
  | 'usage_cap_reached'
  | 'tools_unsupported'
  | 'model_unreachable';

/** The model provider (ADR-0038; `assistant.provider`): `none` is the Assistant turned off. */
export type AssistantProvider = 'anthropic' | 'openai_compatible' | 'none';

/** An event shown in the app while it is open. */
export interface AppEvent {
  event_id: string;
  /** RFC 3339. */
  at: string;
  kind:
    | 'job.awaiting_approval'
    | 'job.awaiting_bed_clear'
    | 'job.started'
    | 'job.completed'
    | 'job.failed'
    | 'job.cancelled'
    | 'job.needs_attention'
    | 'job.rerouted'
    | 'printer.changed'
    | 'settings.changed'
    | 'kill_switch.engaged'
    | 'auto_approve.off'
    | 'design.needs_photos'
    | 'design.ready_for_intake'
    | 'design.version_built'
    | 'design.approved'
    | 'design.failed';
  title: string;
  detail?: string;
  job_id?: JobId;
  printer_id?: PrinterId;
  approval_request_id?: string;
  /** `dsn_…`, for the `design.*` kinds. */
  design_id?: string;
  /** The design's project, `prj_…`, for the `design.*` kinds. */
  project_id?: string;
}

/** Server → app frames. */
export type ServerFrame =
  | { type: 'assistant.text'; message_id: string; text: string }
  | { type: 'assistant.a2ui'; payload: unknown }
  | { type: 'assistant.status'; available: boolean; reason?: AssistantUnavailableReason; message?: string; provider?: AssistantProvider }
  | { type: 'event'; event: AppEvent }
  | DesignProgressFrame;

/**
 * A design's worker run in progress (app-socket.md, "Server → app"), as
 * `get_design`'s `progress`. Not stored; the app hands it to the open design
 * cards, which also read the design again every 3 s.
 */
export interface DesignProgressFrame {
  type: 'design.progress';
  design_id: string;
  task: string;
  stage: string;
  /** 0–1. */
  fraction: number;
  message?: string | null;
  queued: boolean;
}

/**
 * App → server frames. Only conversation goes this way: the person's chat
 * text, an uploaded file's ID, and A2UI messages from agent cards. Never a
 * secret, never a human-only action.
 */
export type AppFrame =
  | { type: 'user.text'; message_id: string; text: string }
  | { type: 'user.file'; file_id: string; name: string }
  | { type: 'a2ui'; message: unknown; metadata?: unknown };
