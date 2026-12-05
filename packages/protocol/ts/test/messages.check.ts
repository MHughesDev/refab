// Compile-time checks (run by `tsc --noEmit`): spec examples type-check
// against the generated types, and wrong shapes do not.
import type { Ack, BridgeMessage, Command, HubMessage } from "../src/index.ts";
import { DEFAULT_COMMAND_LIFETIME_S, MAX_COMMAND_LIFETIME_S } from "../src/index.ts";

const ulid = "01JD7X8K3M5N6P7Q8R9S0T1V2W";

export const start: Command = {
  v: 0,
  type: "job.start",
  id: `cmd_${ulid}`,
  ts: "2026-12-02T15:31:00Z",
  expires_at: "2026-12-02T15:32:00Z",
  printer_id: `prn_${ulid}`,
  payload: {
    job_id: `job_${ulid}`,
    token: {
      claims: {
        token_id: `tok_${ulid}`,
        account_id: `acc_${ulid}`,
        device_id: `dev_${ulid}`,
        printer_id: `prn_${ulid}`,
        job_id: `job_${ulid}`,
        gcode_sha256: "ab".repeat(32),
        approval: { kind: "human", by_user: `usr_${ulid}`, at: "2026-12-02T15:30:00Z" },
        bed_clear: { kind: "confirmed", by_user: `usr_${ulid}`, at: "2026-12-02T15:30:30Z" },
        issued_at: "2026-12-02T15:31:00Z",
        expires_at: "2026-12-02T15:41:00Z",
      },
      kid: "cloud-1",
      sig: "00".repeat(64),
    },
  },
};

export const rejected: Ack = {
  command_id: `cmd_${ulid}`,
  status: "rejected",
  reason: "lifetime_too_long",
};

export const fromHub: HubMessage = start;

export const ack: BridgeMessage = {
  v: 0,
  type: "ack",
  id: `evt_${ulid}`,
  ts: "2026-12-02T15:31:01Z",
  payload: rejected,
};

// @ts-expect-error an unknown reason is not a RejectReason
export const badReason: Ack = { command_id: `cmd_${ulid}`, status: "rejected", reason: "because" };

// @ts-expect-error a command needs expires_at
export const noExpiry: Command = { ...start, expires_at: undefined };

export const lifetimes: [number, number] = [DEFAULT_COMMAND_LIFETIME_S, MAX_COMMAND_LIFETIME_S];
