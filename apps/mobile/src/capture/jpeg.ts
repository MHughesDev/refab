// Removes location from a JPEG before it leaves the phone (photos-to-cad.md,
// "Photo rules"): the Exif GPS directory is emptied in place, so every other
// offset in the Exif block stays valid and the camera fields (focal length,
// the camera model), which help the reconstruction, are kept; any XMP
// segment, which can carry location too, is dropped whole. An Exif block
// that cannot be read safely is dropped whole as well: privacy first.
//
// Pure: bytes in, bytes out. src/capture/device.ts reads and writes the file.

const SOI = 0xd8;
const SOS = 0xda;
const EOI = 0xd9;
const APP1 = 0xe1;
const GPS_IFD_POINTER = 0x8825;

const TYPE_SIZE: Record<number, number> = { 1: 1, 2: 1, 3: 2, 4: 4, 5: 8, 6: 1, 7: 1, 8: 2, 9: 4, 10: 8, 11: 4, 12: 8 };

const EXIF_HEADER = [0x45, 0x78, 0x69, 0x66, 0x00, 0x00]; // "Exif\0\0"
const XMP_HEADERS = ['http://ns.adobe.com/xap/1.0/\u0000', 'http://ns.adobe.com/xmp/extension/\u0000'];

export class NotAJpegError extends Error {}

function startsWith(bytes: Uint8Array, at: number, prefix: readonly number[]): boolean {
  if (at + prefix.length > bytes.length) return false;
  return prefix.every((b, i) => bytes[at + i] === b);
}

function startsWithText(bytes: Uint8Array, at: number, text: string): boolean {
  return startsWith(
    bytes,
    at,
    Array.from(text, c => c.charCodeAt(0)),
  );
}

/**
 * Empties the GPS directory of an Exif block (its TIFF data starts at
 * `tiff`, ends before `end`), in place. Returns false when the block cannot
 * be read safely, so the caller drops it.
 */
function emptyGps(b: Uint8Array, tiff: number, end: number): boolean {
  if (tiff + 8 > end) return false;
  const little = b[tiff] === 0x49 && b[tiff + 1] === 0x49;
  const big = b[tiff] === 0x4d && b[tiff + 1] === 0x4d;
  if (!little && !big) return false;
  const u16 = (o: number): number => (little ? b[o] | (b[o + 1] << 8) : (b[o] << 8) | b[o + 1]);
  const u32 = (o: number): number =>
    (little ? (b[o] | (b[o + 1] << 8) | (b[o + 2] << 16) | (b[o + 3] << 24)) : ((b[o] << 24) | (b[o + 1] << 16) | (b[o + 2] << 8) | b[o + 3])) >>> 0;
  const inside = (offset: number, length: number): boolean => offset >= 0 && length >= 0 && tiff + offset + length <= end;
  if (u16(tiff + 2) !== 42) return false;
  const ifd0 = u32(tiff + 4);
  if (!inside(ifd0, 2)) return false;
  const count0 = u16(tiff + ifd0);
  if (!inside(ifd0 + 2, count0 * 12)) return false;
  let gps: number | undefined;
  for (let i = 0; i < count0; i++) {
    const entry = tiff + ifd0 + 2 + i * 12;
    if (u16(entry) === GPS_IFD_POINTER) gps = u32(entry + 8);
  }
  if (gps === undefined) return true;
  if (!inside(gps, 2)) return false;
  const count = u16(tiff + gps);
  if (!inside(gps + 2, count * 12)) return false;
  for (let i = 0; i < count; i++) {
    const entry = tiff + gps + 2 + i * 12;
    const size = (TYPE_SIZE[u16(entry + 2)] ?? 1) * u32(entry + 4);
    if (size > 4) {
      const at = u32(entry + 8);
      if (!inside(at, size)) return false;
      b.fill(0, tiff + at, tiff + at + size);
    }
    b.fill(0, entry, entry + 12);
  }
  // An empty directory: no entries, and (read right after the count) no next directory.
  b.fill(0, tiff + gps, tiff + gps + 2);
  return true;
}

/** The JPEG without location: GPS emptied, XMP dropped. Throws NotAJpegError for anything else. */
export function stripJpegLocation(input: Uint8Array): Uint8Array {
  if (input.length < 4 || input[0] !== 0xff || input[1] !== SOI) throw new NotAJpegError('Not a JPEG.');
  const b = new Uint8Array(input); // a copy: the caller's bytes are left alone
  const keep: [number, number][] = [[0, 2]];
  let at = 2;
  while (at + 4 <= b.length) {
    if (b[at] !== 0xff) throw new NotAJpegError('A JPEG segment is malformed.');
    const marker = b[at + 1];
    if (marker === 0xff) {
      at += 1; // fill byte
      continue;
    }
    if (marker === SOS || marker === EOI) break;
    const length = (b[at + 2] << 8) | b[at + 3];
    const end = at + 2 + length;
    if (length < 2 || end > b.length) throw new NotAJpegError('A JPEG segment is malformed.');
    let drop = false;
    if (marker === APP1) {
      const body = at + 4;
      if (startsWith(b, body, EXIF_HEADER)) {
        drop = !emptyGps(b, body + EXIF_HEADER.length, end);
      } else if (XMP_HEADERS.some(h => startsWithText(b, body, h))) {
        drop = true;
      }
    }
    if (!drop) keep.push([at, end]);
    at = end;
  }
  keep.push([at, b.length]);
  const out = new Uint8Array(keep.reduce((n, [s, e]) => n + (e - s), 0));
  let o = 0;
  for (const [s, e] of keep) {
    out.set(b.subarray(s, e), o);
    o += e - s;
  }
  return out;
}
