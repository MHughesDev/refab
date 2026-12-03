// The PC's compute tier for scans as the server's API shows it
// (photos-to-cad.md, "Compute tiers"; mcp-tools.md `ComputeStatus`;
// jobs-api.md, "Designs": `GET /v1/compute`). Reading takes `view`; the pin
// and `Detect again` are a person's own routes (an agent gets `403 human_only`).

export type ComputeTier = 'cuda' | 'other_gpu' | 'cpu';

/** A person's ceiling: `null` for none. */
export type PinnedTier = 'other_gpu' | 'cpu' | null;

export interface ComputeGpu {
  vendor: 'nvidia' | 'amd' | 'intel' | 'other';
  name: string;
  vram_mb: number | null;
  cuda_compute_capability: string | null;
  driver_cuda_version: string | null;
}

export interface ComputeStatus {
  detecting: boolean;
  detected_tier: ComputeTier;
  pinned_tier: PinnedTier;
  effective_tier: ComputeTier;
  scan_quality: 'full' | 'draft' | 'unavailable';
  /** What the tier means for a scan, for the person. */
  message?: string;
  gpu: ComputeGpu | null;
  engine_pack: { installed: boolean; name: string | null; version: string | null; build: 'refab' | null };
  workers?: { running: number; queued: number };
  /**
   * Whether Windows Firewall's inbound rule for paired phones is in place
   * (ADR-0048; G-06): `missing` also when it is there but not as Refab makes
   * it; `unknown` off Windows and when it cannot be read. Read-only. Absent
   * from a server before G-06 (read as `unknown`).
   */
  firewall?: ComputeFirewall;
}

export type ComputeFirewall = 'ok' | 'missing' | 'unknown';

/**
 * The compute status's firewall in one line for the person
 * (app-socket.md, ComputeTierCard), or undefined when it is not known (no
 * line). Nothing here changes the firewall: the fix is the tray's own.
 */
export function firewallWords(firewall: ComputeFirewall | undefined): string | undefined {
  if (firewall === 'ok') return 'Windows Firewall lets phones in on your private network.';
  if (firewall === 'missing') return "Windows Firewall's rule for phones is missing, so phones may not connect. Fix it in the Refab app on the PC: Home › This PC.";
  return undefined;
}

export interface ComputeResponse {
  compute: ComputeStatus;
}

/** Highest first. */
export const COMPUTE_TIERS: readonly ComputeTier[] = ['cuda', 'other_gpu', 'cpu'];

/**
 * The pins a person may choose (photos-to-cad.md, "A pinned lower tier"):
 * none, each tier below the detected one, and the pin in force even when it
 * is not below (so the screen always shows it).
 */
export function pinChoices(status: Pick<ComputeStatus, 'detected_tier' | 'pinned_tier'>): PinnedTier[] {
  const rank = COMPUTE_TIERS.indexOf(status.detected_tier);
  const below = (['other_gpu', 'cpu'] as const).filter(t => COMPUTE_TIERS.indexOf(t) > rank);
  const out: PinnedTier[] = [null, ...below];
  if (status.pinned_tier !== null && !out.includes(status.pinned_tier)) out.push(status.pinned_tier);
  return out;
}
