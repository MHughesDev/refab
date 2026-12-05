// The 3D view's scene (three.js, MIT): an STL or a 3MF of the project, lit
// plainly on a bed grid, with a camera that turns, pans and zooms around
// it. WebGL in the window's web view; nothing is fetched (the bytes come
// from the `project_file` command). The parsing is separate from the
// drawing so it runs without WebGL.

import {
  AmbientLight,
  Box3,
  BufferGeometry,
  Color,
  DirectionalLight,
  GridHelper,
  Group,
  Mesh,
  MeshStandardMaterial,
  PerspectiveCamera,
  Scene,
  Vector3,
  WebGLRenderer,
} from "three";
import type { Object3D } from "three";
import { OrbitControls } from "three/examples/jsm/controls/OrbitControls.js";
import { ThreeMFLoader } from "three/examples/jsm/loaders/3MFLoader.js";
import { STLLoader } from "three/examples/jsm/loaders/STLLoader.js";
import type { ModelKind } from "./model";

export function partMaterial(color = 0x9aa4b2): MeshStandardMaterial {
  return new MeshStandardMaterial({ color, roughness: 0.75, metalness: 0.05 });
}

/** The model as an object, in millimetres, Z up as printers have it. */
export function parseModel(bytes: ArrayBuffer, kind: ModelKind): Object3D {
  if (kind === "stl") {
    const geometry: BufferGeometry = new STLLoader().parse(bytes);
    geometry.computeVertexNormals();
    return new Mesh(geometry, partMaterial());
  }
  const group: Group = new ThreeMFLoader().parse(bytes);
  // A 3MF without materials gets the part's.
  group.traverse((o) => {
    if (o instanceof Mesh && !o.material) o.material = partMaterial();
  });
  return group;
}

/** The model stood on the bed (Z = 0), centred on X and Y. */
export function standOnBed(model: Object3D): { size: Vector3 } {
  const box = new Box3().setFromObject(model);
  const size = box.getSize(new Vector3());
  const centre = box.getCenter(new Vector3());
  model.position.x -= centre.x;
  model.position.y -= centre.y;
  model.position.z -= box.min.z;
  return { size };
}

/** A drawing of one model on a canvas, until `dispose`. */
export interface View {
  dispose(): void;
}

/** Draw `model` on `canvas`. Throws when the PC has no WebGL. */
export function drawModel(canvas: HTMLCanvasElement, model: Object3D, dark: boolean): View {
  const renderer = new WebGLRenderer({ canvas, antialias: true, alpha: false });
  renderer.setPixelRatio(Math.min(2, window.devicePixelRatio || 1));
  const scene = new Scene();
  scene.background = new Color(dark ? 0x1c1f24 : 0xf3f4f6);
  const { size } = standOnBed(model);
  // Printers are Z up; three is Y up: turn the world, not the camera.
  const world = new Group();
  world.rotation.x = -Math.PI / 2;
  world.add(model);
  scene.add(world);
  const span = Math.max(size.x, size.y, size.z, 10);
  const grid = new GridHelper(Math.ceil((span * 1.6) / 10) * 10, 10, dark ? 0x4b5563 : 0x9ca3af, dark ? 0x374151 : 0xd1d5db);
  scene.add(grid);
  scene.add(new AmbientLight(0xffffff, 0.6));
  const key = new DirectionalLight(0xffffff, 1.6);
  key.position.set(span, span * 1.5, span);
  scene.add(key);
  const fill = new DirectionalLight(0xffffff, 0.5);
  fill.position.set(-span, span * 0.5, -span);
  scene.add(fill);

  const camera = new PerspectiveCamera(40, 1, span / 100, span * 50);
  camera.position.set(span * 1.4, span * 1.1, span * 1.4);
  const controls = new OrbitControls(camera, canvas);
  controls.target.set(0, size.z / 2, 0);
  controls.enableDamping = false;
  controls.update();

  const draw = () => renderer.render(scene, camera);
  const fit = () => {
    const w = canvas.clientWidth || 640;
    const h = canvas.clientHeight || 400;
    renderer.setSize(w, h, false);
    camera.aspect = w / h;
    camera.updateProjectionMatrix();
    draw();
  };
  controls.addEventListener("change", draw);
  const resize = typeof ResizeObserver === "function" ? new ResizeObserver(fit) : null;
  resize?.observe(canvas);
  fit();

  return {
    dispose() {
      resize?.disconnect();
      controls.removeEventListener("change", draw);
      controls.dispose();
      model.traverse((o) => {
        if (o instanceof Mesh) {
          o.geometry.dispose();
          const m = o.material;
          (Array.isArray(m) ? m : [m]).forEach((x) => x.dispose());
        }
      });
      renderer.dispose();
    },
  };
}
