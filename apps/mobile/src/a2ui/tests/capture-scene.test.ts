// The 3D preview's scene in the app (src/capture/scene.ts, three.js): a GLB
// and piece STLs as the PC sends them, the pieces laid out apart, and the
// camera framing and orbit.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { Box3, Mesh, PerspectiveCamera, Vector3 } from 'three';
import { buildModel, createScene, dragOrbit, frameModel, layoutApart, parseGlb, parseStl, PIECE_GAP, placeCamera } from '../../capture/scene.ts';

const CORNERS = [
  [0, 0, 0], [1, 0, 0], [1, 1, 0], [0, 1, 0],
  [0, 0, 1], [1, 0, 1], [1, 1, 1], [0, 1, 1],
];
const FACES = [
  [0, 2, 1], [0, 3, 2], [4, 5, 6], [4, 6, 7], [0, 1, 5], [0, 5, 4],
  [1, 2, 6], [1, 6, 5], [2, 3, 7], [2, 7, 6], [3, 0, 4], [3, 4, 7],
];

/** A box `x × y × z` as a binary GLB, like the CAD worker's preview (no textures). */
function boxGlb(x: number, y: number, z: number): Uint8Array {
  const positions = new Float32Array(CORNERS.flatMap(([a, b, c]) => [a * x, b * y, c * z]));
  const indices = new Uint16Array(FACES.flat());
  const bin = new Uint8Array(positions.byteLength + indices.byteLength);
  bin.set(new Uint8Array(positions.buffer), 0);
  bin.set(new Uint8Array(indices.buffer), positions.byteLength);
  const json = {
    asset: { version: '2.0' },
    scene: 0,
    scenes: [{ nodes: [0] }],
    nodes: [{ mesh: 0 }],
    meshes: [{ primitives: [{ attributes: { POSITION: 0 }, indices: 1 }] }],
    accessors: [
      { bufferView: 0, componentType: 5126, count: 8, type: 'VEC3', min: [0, 0, 0], max: [x, y, z] },
      { bufferView: 1, componentType: 5123, count: indices.length, type: 'SCALAR' },
    ],
    bufferViews: [
      { buffer: 0, byteOffset: 0, byteLength: positions.byteLength },
      { buffer: 0, byteOffset: positions.byteLength, byteLength: indices.byteLength },
    ],
    buffers: [{ byteLength: bin.byteLength }],
  };
  let text = new TextEncoder().encode(JSON.stringify(json));
  const pad = (n: number) => (4 - (n % 4)) % 4;
  text = new Uint8Array([...text, ...new Array(pad(text.length)).fill(0x20)]);
  const binPadded = new Uint8Array([...bin, ...new Array(pad(bin.length)).fill(0)]);
  const total = 12 + 8 + text.length + 8 + binPadded.length;
  const out = new Uint8Array(total);
  const view = new DataView(out.buffer);
  view.setUint32(0, 0x46546c67, true);
  view.setUint32(4, 2, true);
  view.setUint32(8, total, true);
  view.setUint32(12, text.length, true);
  view.setUint32(16, 0x4e4f534a, true);
  out.set(text, 20);
  view.setUint32(20 + text.length, binPadded.length, true);
  view.setUint32(24 + text.length, 0x004e4942, true);
  out.set(binPadded, 28 + text.length);
  return out;
}

/** A box `x × y × z` (Z up, as turned to print) as a binary STL. */
function boxStl(x: number, y: number, z: number): Uint8Array {
  const out = new Uint8Array(84 + FACES.length * 50);
  const view = new DataView(out.buffer);
  view.setUint32(80, FACES.length, true);
  FACES.forEach((face, i) => {
    const at = 84 + i * 50 + 12;
    face.forEach((v, j) => {
      const [a, b, c] = CORNERS[v];
      view.setFloat32(at + j * 12, a * x, true);
      view.setFloat32(at + j * 12 + 4, b * y, true);
      view.setFloat32(at + j * 12 + 8, c * z, true);
    });
  });
  return out;
}

const sizeOf = (o: Parameters<Box3['setFromObject']>[0]) => {
  o.updateMatrixWorld(true);
  return new Box3().setFromObject(o).getSize(new Vector3());
};

test('3D preview: a GLB from the PC is read into a mesh with the part material', async () => {
  const root = await parseGlb(boxGlb(120, 80, 35));
  const size = sizeOf(root);
  assert.deepEqual([size.x, size.y, size.z].map(v => Math.round(v)), [120, 80, 35]);
  let meshes = 0;
  root.traverse(o => {
    if (o instanceof Mesh) {
      meshes += 1;
      assert.ok(o.material);
    }
  });
  assert.equal(meshes, 1);
  await assert.rejects(parseGlb(new TextEncoder().encode('not a glb')));
});

test('3D preview: pieces are laid out apart, in order, on one floor, with a gap', async () => {
  const model = await buildModel({
    kind: 'pieces',
    stls: [
      { index: 2, bytes: boxStl(60, 40, 20) },
      { index: 1, bytes: boxStl(100, 40, 20) },
    ],
  });
  const [first, second] = model.children;
  assert.equal(first.name, 'piece-1');
  assert.equal(second.name, 'piece-2');
  model.updateMatrixWorld(true);
  const a = new Box3().setFromObject(first);
  const b = new Box3().setFromObject(second);
  assert.ok(Math.abs(b.min.x - a.max.x - PIECE_GAP) < 1e-3, 'one gap between pieces');
  assert.ok(Math.abs(a.min.y) < 1e-3 && Math.abs(b.min.y) < 1e-3, 'both on the floor');
  // Z up in the STL becomes Y up in the scene: the 20 mm height is along Y.
  assert.ok(Math.abs(a.getSize(new Vector3()).y - 20) < 1e-3);
  const all = new Box3().setFromObject(model);
  assert.ok(Math.abs(all.min.x + all.max.x) < 1e-3, 'the row is centred');
  assert.equal(layoutApart([]).children.length, 0);
  assert.equal(parseStl(boxStl(1, 1, 1)).getAttribute('position').count, 36);
});

test('3D preview: the camera frames the whole part and orbits within limits', async () => {
  const model = await parseGlb(boxGlb(120, 80, 35));
  const scene = createScene(model, 0xffffff);
  assert.ok(scene.children.includes(model));
  const orbit = frameModel(model, 40);
  const camera = new PerspectiveCamera(40, 1);
  placeCamera(camera, orbit);
  const radius = sizeOf(model).length() / 2;
  assert.ok(camera.position.distanceTo(orbit.target) >= radius / Math.sin((20 * Math.PI) / 180), 'the whole part is in view');
  assert.ok(camera.position.y > orbit.target.y, 'seen from above');
  const turned = dragOrbit(orbit, 150, 0, 300);
  assert.ok(Math.abs(Math.abs(turned.azimuth - orbit.azimuth) - Math.PI) < 1e-9, 'half the view wide turns half round');
  assert.ok(dragOrbit(orbit, 0, 10_000, 300).elevation <= (85 * Math.PI) / 180 + 1e-9);
  assert.ok(dragOrbit(orbit, 0, -10_000, 300).elevation >= (5 * Math.PI) / 180 - 1e-9);
});
