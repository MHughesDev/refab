// The camera's side of a photo, as pure functions the device module uses
// (photos-to-cad.md, "Taking the photos" and "Photo rules").

import type { PhotoPose } from '#a2ui';

/** The long edge the app takes photos at: 1600–4096 px (the server takes up to 8192). */
export const PHOTO_MIN_LONG_EDGE = 1600;
export const PHOTO_MAX_LONG_EDGE = 4096;

/**
 * The largest picture size (`"4032x3024"`, as expo-camera lists them) whose
 * long edge is 1600–4096 px, so no photo is ever scaled or re-encoded; none
 * when the camera offers no such size (it then takes its default).
 */
export function choosePictureSize(sizes: readonly string[]): string | undefined {
  let best: { size: string; pixels: number } | undefined;
  for (const size of sizes) {
    const m = /^(\d+)x(\d+)$/.exec(size.trim());
    if (!m) continue;
    const w = Number(m[1]);
    const h = Number(m[2]);
    const long = Math.max(w, h);
    if (long < PHOTO_MIN_LONG_EDGE || long > PHOTO_MAX_LONG_EDGE) continue;
    if (!best || w * h > best.pixels) best = { size: m[0], pixels: w * h };
  }
  return best?.size;
}

/**
 * Where the back camera points, from the phone's orientation (W3C device
 * orientation angles in radians, as expo-sensors' DeviceMotion `rotation`
 * gives them: alpha about Z, beta about X, gamma about Y, applied Z-X'-Y'').
 *
 * `elevationDeg` is how far the camera looks down from level: 0 held
 * upright, 90 flat above the object. `headingDeg` is the compass direction
 * it looks along, 0–360; only differences between photos matter to the rings.
 */
export function poseFromRotation(rotation: { alpha: number; beta: number; gamma: number }): PhotoPose | undefined {
  const { alpha, beta, gamma } = rotation;
  if (![alpha, beta, gamma].every(Number.isFinite)) return undefined;
  const ca = Math.cos(alpha);
  const sa = Math.sin(alpha);
  const cb = Math.cos(beta);
  const sb = Math.sin(beta);
  const cg = Math.cos(gamma);
  const sg = Math.sin(gamma);
  // The device's Z axis (out of the screen) in the world frame; the back camera looks the other way.
  const zx = cg * sa * sb + ca * sg;
  const zy = sa * sg - ca * cg * sb;
  const zz = cb * cg;
  const cam = { x: -zx, y: -zy, z: -zz };
  const elevationDeg = (Math.asin(Math.max(-1, Math.min(1, -cam.z))) * 180) / Math.PI;
  const headingDeg = ((((Math.atan2(cam.x, cam.y) * 180) / Math.PI) % 360) + 360) % 360;
  return { headingDeg, elevationDeg };
}
