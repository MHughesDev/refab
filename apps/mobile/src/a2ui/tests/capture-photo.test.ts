// The capture card's photo handling in the app (src/capture): location
// removed from the JPEG before upload with the camera fields kept, the
// picture size, and the phone's pose for the rings.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { NotAJpegError, stripJpegLocation } from '../../capture/jpeg.ts';
import { choosePictureSize, poseFromRotation } from '../../capture/photo.ts';

// --- A JPEG with Exif (camera make and GPS) and XMP --------------------------

function tiff(order: 'II' | 'MM'): Uint8Array {
  const little = order === 'II';
  const out: number[] = [];
  const u16 = (v: number) => (little ? out.push(v & 0xff, v >> 8) : out.push(v >> 8, v & 0xff));
  const u32 = (v: number) => (little ? out.push(v & 0xff, (v >> 8) & 0xff, (v >> 16) & 0xff, v >>> 24) : out.push(v >>> 24, (v >> 16) & 0xff, (v >> 8) & 0xff, v & 0xff));
  // Header, IFD0 at 8 with 2 entries (Make out of line, GPS pointer), GPS IFD with 2 entries.
  out.push(...Array.from(order, c => c.charCodeAt(0)));
  u16(42);
  u32(8);
  const ifd0 = 8;
  const ifd0Size = 2 + 2 * 12 + 4;
  const makeAt = ifd0 + ifd0Size; // "Pixel 9\0" (8 bytes)
  const gpsAt = makeAt + 8;
  const gpsSize = 2 + 2 * 12 + 4;
  const latAt = gpsAt + gpsSize; // 3 rationals, 24 bytes
  u16(2);
  u16(0x010f), u16(2), u32(8), u32(makeAt);
  u16(0x8825), u16(4), u32(1), u32(gpsAt);
  u32(0);
  out.push(...Array.from('Pixel 9\0', c => c.charCodeAt(0)));
  u16(2);
  // GPSLatitudeRef "N\0" inline; GPSLatitude 3 rationals out of line.
  u16(0x0001), u16(2), u32(2);
  out.push(0x4e, 0, 0, 0);
  u16(0x0002), u16(5), u32(3), u32(latAt);
  u32(0);
  for (const [n, d] of [[51, 1], [30, 1], [2638, 100]]) u32(n), u32(d);
  return new Uint8Array(out);
}

function segment(marker: number, body: Uint8Array): Uint8Array {
  const len = body.length + 2;
  return new Uint8Array([0xff, marker, len >> 8, len & 0xff, ...body]);
}

const ascii = (s: string) => Uint8Array.from(Array.from(s, c => c.charCodeAt(0)));

function jpeg(order: 'II' | 'MM', exifTiff = tiff(order)): { bytes: Uint8Array; xmpLength: number } {
  const exif = segment(0xe1, new Uint8Array([...ascii('Exif\0\0'), ...exifTiff]));
  const xmp = segment(0xe1, ascii('http://ns.adobe.com/xap/1.0/\0<x:xmpmeta><exif:GPSLatitude>51,30.44N</exif:GPSLatitude></x:xmpmeta>'));
  const dqt = segment(0xdb, new Uint8Array(65).fill(1));
  const scan = new Uint8Array([0xff, 0xda, 0x00, 0x08, 1, 1, 0, 0, 0x3f, 0, 0x12, 0x34, 0xff, 0x00, 0x56, 0xff, 0xd9]);
  const bytes = new Uint8Array([0xff, 0xd8, ...exif, ...xmp, ...dqt, ...scan]);
  return { bytes, xmpLength: xmp.length };
}

function includes(haystack: Uint8Array, needle: Uint8Array): boolean {
  outer: for (let i = 0; i + needle.length <= haystack.length; i++) {
    for (let j = 0; j < needle.length; j++) if (haystack[i + j] !== needle[j]) continue outer;
    return true;
  }
  return false;
}

/** The GPS directory's entry count, read back from a stripped JPEG. */
function gpsCount(bytes: Uint8Array): number {
  const exif = bytes.indexOf(0x45, 4); // "E" of "Exif"
  const t = exif + 6;
  const little = bytes[t] === 0x49;
  const u16 = (o: number) => (little ? bytes[o] | (bytes[o + 1] << 8) : (bytes[o] << 8) | bytes[o + 1]);
  const u32 = (o: number) => (little ? bytes[o] | (bytes[o + 1] << 8) | (bytes[o + 2] << 16) | (bytes[o + 3] << 24) : (bytes[o] << 24) | (bytes[o + 1] << 16) | (bytes[o + 2] << 8) | bytes[o + 3]) >>> 0;
  const ifd0 = u32(t + 4);
  for (let i = 0; i < u16(t + ifd0); i++) {
    const e = t + ifd0 + 2 + i * 12;
    if (u16(e) === 0x8825) return u16(t + u32(e + 8));
  }
  return -1;
}

for (const order of ['II', 'MM'] as const) {
  test(`photo location removed before upload (${order}): GPS emptied, XMP dropped, camera fields and image kept`, () => {
    const { bytes, xmpLength } = jpeg(order);
    const before = new Uint8Array(bytes);
    assert.equal(gpsCount(bytes), 2);
    const out = stripJpegLocation(bytes);
    assert.deepEqual(bytes, before, 'the input is not changed');
    assert.equal(out.length, bytes.length - xmpLength, 'only the XMP segment is removed');
    assert.equal(gpsCount(out), 0);
    assert.ok(includes(out, ascii('Pixel 9')), 'the camera make stays');
    assert.equal(includes(out, ascii('GPSLatitude')), false);
    // The latitude's rationals (51/1) are gone from the bytes.
    const lat = order === 'II' ? new Uint8Array([51, 0, 0, 0, 1, 0, 0, 0]) : new Uint8Array([0, 0, 0, 51, 0, 0, 0, 1]);
    assert.ok(includes(bytes, lat));
    assert.equal(includes(out, lat), false);
    assert.deepEqual(out.subarray(out.length - 17), bytes.subarray(bytes.length - 17), 'the image data is untouched');
    // Stripping twice changes nothing more.
    assert.deepEqual(stripJpegLocation(out), out);
  });
}

test('photo location: an Exif block that cannot be read safely is dropped whole; not a JPEG is refused', () => {
  const broken = tiff('II');
  broken[4] = 0xff; // IFD0 far outside the block
  const { bytes, xmpLength } = jpeg('II', broken);
  const out = stripJpegLocation(bytes);
  assert.equal(includes(out, ascii('Exif')), false);
  assert.equal(includes(out, ascii('Pixel 9')), false);
  assert.ok(out.length < bytes.length - xmpLength);
  assert.throws(() => stripJpegLocation(ascii('GIF89a')), NotAJpegError);
  assert.throws(() => stripJpegLocation(new Uint8Array([0xff, 0xd8, 0xff, 0xe1, 0xff, 0xff, 0])), NotAJpegError);
  // A JPEG without Exif passes through.
  const plain = new Uint8Array([0xff, 0xd8, 0xff, 0xda, 0, 2, 9, 9, 0xff, 0xd9]);
  assert.deepEqual(stripJpegLocation(plain), plain);
});

test('photo size: the largest picture size with a long edge of 1600–4096 px', () => {
  assert.equal(choosePictureSize(['8160x6120', '4080x3060', '4000x3000', '1920x1080', 'bogus', '640x480']), '4080x3060');
  assert.equal(choosePictureSize(['3024x4032', '2448x3264']), '3024x4032');
  assert.equal(choosePictureSize(['8160x6120', '640x480']), undefined);
  assert.equal(choosePictureSize([]), undefined);
});

test('photo pose: the camera looking down, and its heading', () => {
  const deg = (r: number) => (r * Math.PI) / 180;
  const near = (a: number | undefined, b: number, what: string) => assert.ok(a !== undefined && Math.abs(a - b) < 1e-6, `${what}: ${a} vs ${b}`);
  // Flat on its back above the object: looking straight down.
  near(poseFromRotation({ alpha: 0, beta: 0, gamma: 0 })?.elevationDeg, 90, 'flat');
  // Upright: level.
  near(poseFromRotation({ alpha: 0, beta: deg(90), gamma: 0 })?.elevationDeg, 0, 'upright');
  // Tipped forward to look down 30° and 60°: the two rings.
  near(poseFromRotation({ alpha: 0, beta: deg(60), gamma: 0 })?.elevationDeg, 30, 'low ring');
  near(poseFromRotation({ alpha: 0, beta: deg(30), gamma: 0 })?.elevationDeg, 60, 'high ring');
  // Turning round (alpha) turns the heading by the same amount.
  const a = poseFromRotation({ alpha: 0, beta: deg(60), gamma: 0 })?.headingDeg ?? Number.NaN;
  const b = poseFromRotation({ alpha: deg(90), beta: deg(60), gamma: 0 })?.headingDeg ?? Number.NaN;
  near(((a - b + 360) % 360), 90, 'heading');
  assert.equal(poseFromRotation({ alpha: Number.NaN, beta: 0, gamma: 0 }), undefined);
});
