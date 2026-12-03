// The BedClearCard's confirm (G-09; app-socket.md, "Bed-clear in the chat"):
// `POST /v1/jobs/{job_id}/bed-clear` `{confirmed: true}` over the phone's own
// client, run only by the renderer's HumanOnlyGate from the person's press.

import type { HumanOnlyApi } from '#a2ui';
import type { RefabClient } from '../api/client.ts';

/** `api` with `confirmBedClear` over `client`, unless it already has one. */
export function withBedClear<T extends HumanOnlyApi>(api: T, client: Pick<RefabClient, 'confirmBedClear'>): T {
  if (!api.confirmBedClear) {
    api.confirmBedClear = async (jobId: string): Promise<void> => {
      await client.confirmBedClear(jobId as never);
    };
  }
  return api;
}
