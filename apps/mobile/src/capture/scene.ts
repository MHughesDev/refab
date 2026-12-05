// The 3D preview's scene (three.js, MIT): the version's GLB, or its pieces'
// STLs laid out apart and numbered by order, lit plainly, with a camera that
// orbits the part. No GL here: src/capture/device.ts draws it with expo-gl.
// Runs under Node for its tests.

import { AmbientLight, Box3, DirectionalLight, Group, Mesh, MeshStandardMaterial, PerspectiveCamera, Scene, Vector3 } from 'three';
import type { BufferGeometry, Object3D } from 'three';
import { GLTFLoader } from 'three/examples/jsm/loaders/GLTFLoader.js';
import { STLLoader } from 'three/examples/jsm/loaders/STLLoader.js';
import type { ModelSource } from '#a2ui';

/** The gap between pieces laid out apart, in model units (mm). */
export const PIECE_GAP = 10;

function arrayBufferOf(bytes: Uint8Array): ArrayBuffer {
  return bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength) as ArrayBuffer;
}

export function partMaterial(color = 0x9aa4b2): MeshStandardMaterial {
  return new MeshStandardMaterial({ color, roughness: 0.75, metalness: 0.05 });
}

/** A GLB's scene. A mesh without a material gets the part material. */
export function parseGlb(bytes: Uint8Array): Promise<Object3D> {
  return new Promise((resolve, reject) => {
    new GLTFLoader().parse(
      arrayBufferOf(bytes),
      '',
      gltf => {
        const root = gltf.scene;
        root.traverse(o => {
          if (o instanceof Mesh && !o.material) o.material = partMaterial();
        });
        resolve(root);
      },
      error => reject(error instanceof Error ? error : new Error('Could not read the 3D preview.')),
    );
  });
}

/** An STL's geometry (binary or ASCII). */
export function parseStl(bytes: Uint8Array): BufferGeometry {
  const geometry = new STLLoader().parse(arrayBufferOf(bytes));
  geometry.computeVertexNormals();
  return geometry;
}

/**
 * Pieces side by side along X, in index order, PIECE_GAP apart, each on the
 * same floor and centred in depth. Pieces are STLs as turned to print
 * (Z up); they are turned to the scene's Y up first.
 */
export function layoutApart(pieces: { index: number; object: Object3D }[]): Group {
  const group = new Group();
  let x = 0;
  for (const { index, object } of [...pieces].sort((a, b) => a.index - b.index)) {
    object.rotation.x = -Math.PI / 2;
    object.updateMatrixWorld(true);
    const box = new Box3().setFromObject(object);
    const size = box.getSize(new Vector3());
    object.position.set(x - box.min.x, -box.min.y, -(box.min.z + box.max.z) / 2);
    object.name = `piece-${index}`;
    group.add(object);
    x += size.x + PIECE_GAP;
  }
  // Centre the row.
  group.updateMatrixWorld(true);
  const all = new Box3().setFromObject(group);
  const shift = (all.min.x + all.max.x) / 2;
  for (const child of group.children) child.position.x -= shift;
  return group;
}

/** The model a source describes, ready to add to a scene. */
export async function buildModel(source: ModelSource): Promise<Object3D> {
  if (source.kind === 'glb') return parseGlb(source.bytes);
  return layoutApart(source.stls.map(s => ({ index: s.index, object: new Mesh(parseStl(s.bytes), partMaterial()) })));
}

export interface Orbit {
  /** Round the part, radians. */
  azimuth: number;
  /** Above the part, radians, clamped to 5°–85°. */
  elevation: number;
  /** From the part's centre, model units. */
  distance: number;
  target: Vector3;
}

/** An orbit that frames the whole model for a camera of this vertical field of view. */
export function frameModel(model: Object3D, fovDeg = 40): Orbit {
  model.updateMatrixWorld(true);
  const box = new Box3().setFromObject(model);
  const target = box.isEmpty() ? new Vector3() : box.getCenter(new Vector3());
  const radius = box.isEmpty() ? 1 : Math.max(box.getSize(new Vector3()).length() / 2, 1e-3);
  const distance = (radius / Math.sin(((fovDeg / 2) * Math.PI) / 180)) * 1.1;
  return { azimuth: Math.PI / 4, elevation: Math.PI / 6, distance, target };
}

const MIN_ELEVATION = (5 * Math.PI) / 180;
const MAX_ELEVATION = (85 * Math.PI) / 180;

/** The orbit after a drag of (dx, dy) points across a view `size` points wide. */
export function dragOrbit(orbit: Orbit, dx: number, dy: number, size: number): Orbit {
  const k = (2 * Math.PI) / Math.max(size, 1);
  return {
    ...orbit,
    azimuth: orbit.azimuth - dx * k,
    elevation: Math.min(MAX_ELEVATION, Math.max(MIN_ELEVATION, orbit.elevation + dy * k * 0.5)),
  };
}

export function placeCamera(camera: PerspectiveCamera, orbit: Orbit): void {
  const { azimuth, elevation, distance, target } = orbit;
  camera.position.set(
    target.x + distance * Math.cos(elevation) * Math.sin(azimuth),
    target.y + distance * Math.sin(elevation),
    target.z + distance * Math.cos(elevation) * Math.cos(azimuth),
  );
  camera.near = Math.max(distance / 1000, 0.01);
  camera.far = distance * 10;
  camera.lookAt(target);
  camera.updateProjectionMatrix();
}

/** A plainly lit scene holding the model. */
export function createScene(model: Object3D, background: number): Scene {
  const scene = new Scene();
  scene.background = null;
  scene.add(new AmbientLight(0xffffff, 0.9));
  const key = new DirectionalLight(0xffffff, 1.6);
  key.position.set(1, 2, 1.5);
  scene.add(key);
  const fill = new DirectionalLight(0xffffff, 0.5);
  fill.position.set(-1.5, 0.5, -1);
  scene.add(fill);
  scene.add(model);
  scene.userData.background = background;
  return scene;
}
