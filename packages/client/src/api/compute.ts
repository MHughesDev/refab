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

/**
 * The scan engine wanted on first need and the tray's download of it
 * (W-11, ADR-0060; desktop-app.md, "Automatic upkeep"): beside the status in
 * `GET /v1/compute`, absent from a server before W-11.
 */
export interface EngineNeed {
  wanted: boolean;
  adding: { step: 'downloading' | 'checking' | 'moving'; done: number; total: number } | null;
}

export interface ComputeResponse {
  compute: ComputeStatus;
  engine?: EngineNeed;
}

/** `312 MB` or `1.4 GB` (decimal units, as the server says it). */
export function sizeWords(bytes: number): string {
  if (bytes >= 1e9) return `${(bytes / 1e9).toFixed(1)} GB`;
  return `${Math.round(bytes / 1e6)} MB`;
}

/**
 * The scan engine's download in one line (`Adding the scan engine: 312 MB of
 * 1.4 GB`), or undefined when none runs.
 */
export function engineNeedWords(need: EngineNeed | undefined): string | undefined {
  const a = need?.adding;
  if (!a) return need?.wanted ? 'Adding the scan engine…' : undefined;
  if (a.step === 'downloading' && a.total > 0) return `Adding the scan engine: ${sizeWords(a.done)} of ${sizeWords(a.total)}`;
  return 'Adding the scan engine: checking the download…';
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
