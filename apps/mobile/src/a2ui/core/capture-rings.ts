// The capture card's two rings (photos-to-cad.md, "Taking the photos"): 24
// segments at about 30° above the table and 24 at about 60°, each filled
// once a photo was taken from that heading and height, so the person sees
// what is missing. Plus the photos from straight above.

import type { PhotoPose } from './design.ts';

export const RING_SEGMENTS = 24;

export interface RingCoverage {
  /** The ring about 30° above the table: one flag per 15° of heading. */
  low: boolean[];
  /** The ring about 60° above the table. */
  high: boolean[];
  /** Photos from about straight above. */
  above: number;
}

/** Which ring a photo's height belongs to, if any: 15–45° low, 45–75° high, 75° and up above. */
export function ringOf(elevationDeg: number): 'low' | 'high' | 'above' | undefined {
  if (!Number.isFinite(elevationDeg)) return undefined;
  if (elevationDeg >= 75) return 'above';
  if (elevationDeg >= 45) return 'high';
  if (elevationDeg >= 15) return 'low';
  return undefined;
}

/** The segment (0–23) of a compass heading. */
export function segmentOf(headingDeg: number): number {
  const h = ((headingDeg % 360) + 360) % 360;
  return Math.min(RING_SEGMENTS - 1, Math.floor(h / (360 / RING_SEGMENTS)));
}

export function ringCoverage(poses: readonly PhotoPose[]): RingCoverage {
  const out: RingCoverage = { low: new Array(RING_SEGMENTS).fill(false), high: new Array(RING_SEGMENTS).fill(false), above: 0 };
  for (const pose of poses) {
    const ring = ringOf(pose.elevationDeg);
    if (ring === 'above') out.above += 1;
    else if (ring && Number.isFinite(pose.headingDeg)) out[ring][segmentOf(pose.headingDeg)] = true;
  }
  return out;
}
