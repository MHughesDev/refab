// Fixtures for the design cards: designs and versions in each state, as the
// Refab API answers them (mcp-tools.md, "Design tools: schemas"), a recording
// DesignApi and a fake device (camera, 3D view, print sheet).

import { createElement, useEffect } from 'react';
import type { CameraProps, CapturedPhoto, CaptureDevice, DesignApi, DesignInfo, DesignKit, DesignVersionInfo, ModelViewProps, Paper, PhotoInfo } from '../../core/design.ts';
import type { ApiCall } from './mocks.ts';

export function design(over: Partial<DesignInfo> = {}): DesignInfo {
  return {
    design_id: 'dsn_1',
    project_id: 'prj_1',
    name: 'Shelf bracket',
    source: 'photos',
    state: 'capturing',
    state_reason: null,
    capture: { photos: 0, min_photos: 20, recommended_photos: 40, max_photos: 200, scale_bar_mm: null },
    progress: null,
    scan: null,
    latest_version: null,
    approved_versions: [],
    ...over,
  };
}

export const SCAN: NonNullable<DesignInfo['scan']> = {
  mesh_file_id: 'fil_mesh',
  preview_file_id: 'fil_scan_glb',
  renders: [{ view: 'iso', file_id: 'fil_scan_iso' }],
  bounding_box_mm: { x: 120.04, y: 80, z: 35.5 },
  volume_mm3: 90000,
  quality: 'draft',
  fell_back: true,
  scale: { confidence: 'low' },
};

export function version(over: Partial<DesignVersionInfo> = {}): DesignVersionInfo {
  return {
    version_id: 'dsv_3',
    design_id: 'dsn_1',
    version: 3,
    state: 'built',
    change: { kind: 'parameters', summary: 'Deeper grip grooves' },
    document: {},
    files: { step: 'fil_step', stl: 'fil_stl', threemf: 'fil_3mf', glb: 'fil_glb', plate: null },
    renders: [
      { view: 'iso', file_id: 'fil_iso' },
      { view: 'front', file_id: 'fil_front' },
    ],
    key_dimensions: [
      { name: 'Hole spacing', value: 50, unit: 'mm' },
      { name: 'Bend', value: 90, unit: 'deg' },
    ],
    bounding_box_mm: { x: 120, y: 80, z: 35 },
    target: { printer_id: 'prn_mk4', printer_name: 'Workshop Mk4', chosen: 'intake', build_volume_mm: { x: 250, y: 210, z: 220 } },
    fits_target: true,
    pieces: [],
    warnings: [],
    errors: [],
    approved: null,
    ...over,
  };
}

export const SPLIT = version({
  version_id: 'dsv_4',
  version: 4,
  document: { split: { mode: 'planes', joint: { kind: 'pin' } } },
  files: { step: 'fil_step4', stl: 'fil_stl4', threemf: 'fil_3mf4', glb: 'fil_glb4', plate: 'fil_plate4' },
  bounding_box_mm: { x: 400, y: 80, z: 35 },
  fits_target: false,
  pieces: [
    { index: 1, kind: 'part', file_id: 'fil_p1', bounding_box_mm: { x: 200, y: 80, z: 35 }, fits_target: true },
    { index: 2, kind: 'part', file_id: 'fil_p2', bounding_box_mm: { x: 260, y: 80, z: 35 }, fits_target: false },
  ],
  warnings: [{ code: 'piece_too_large', message: 'Piece 2 is larger than the Workshop Mk4.' }],
});

/** A JPEG the fake camera "takes": a local file URI, with the pose at the tap. */
export function photoAt(n: number, headingDeg: number, elevationDeg: number): CapturedPhoto {
  return { uri: `file:///cache/photo-${n}.jpg`, width: 4000, height: 3000, pose: { headingDeg, elevationDeg } };
}

export class RecordingDesignApi implements DesignApi {
  readonly calls: ApiCall[] = [];
  designs = new Map<string, DesignInfo>();
  versions = new Map<string, DesignVersionInfo>();
  photos: PhotoInfo[] = [];
  finished = false;
  /** An error to throw from the next change, as the API would (`{code}`). */
  failNext?: { code: string; status: number };

  constructor(designs: DesignInfo[] = [], versions: DesignVersionInfo[] = []) {
    for (const d of designs) this.designs.set(d.design_id, d);
    for (const v of versions) this.versions.set(v.version_id, v);
  }

  get actions(): ApiCall[] {
    return this.calls.filter(c => ['uploadPhoto', 'removePhoto', 'finishCapture', 'approveDesign', 'scaleCardPdf'].includes(c.method));
  }

  private record(method: string, ...args: unknown[]): void {
    this.calls.push({ method, args });
  }

  private fail(): void {
    const f = this.failNext;
    if (f) {
      this.failNext = undefined;
      throw Object.assign(new Error(f.code), { code: f.code, status: f.status, name: 'RefabApiError' });
    }
  }

  async getDesign(id: string): Promise<{ design: DesignInfo; version: DesignVersionInfo | null }> {
    this.record('getDesign', id);
    const d = this.designs.get(id);
    if (!d) throw Object.assign(new Error('not found'), { code: 'not_found', status: 404 });
    const latest = [...this.versions.values()].find(v => v.design_id === id && v.version === d.latest_version) ?? null;
    return { design: d, version: latest };
  }
  async getDesignVersion(id: string): Promise<DesignVersionInfo> {
    this.record('getDesignVersion', id);
    const v = this.versions.get(id);
    if (!v) throw Object.assign(new Error('not found'), { code: 'not_found', status: 404 });
    return v;
  }
  async listPhotos(id: string): Promise<PhotoInfo[]> {
    this.record('listPhotos', id);
    return [...this.photos];
  }
  async hasFinishedCapture(): Promise<boolean> {
    this.record('hasFinishedCapture');
    return this.finished;
  }
  async fileBytes(id: string, maxBytes: number): Promise<Uint8Array> {
    this.record('fileBytes', id, maxBytes);
    return new TextEncoder().encode(`bytes of ${id}`);
  }
  async renderUri(id: string): Promise<string> {
    this.record('renderUri', id);
    return `data:image/png;base64,${id}`;
  }
  async scaleCardPdf(paper: Paper): Promise<string> {
    this.record('scaleCardPdf', paper);
    this.fail();
    return `pdf-${paper}`;
  }
  async uploadPhoto(designId: string, photo: CapturedPhoto): Promise<PhotoInfo> {
    this.record('uploadPhoto', designId, photo);
    this.fail();
    const info = { file_id: `fil_ph${this.photos.length + 1}`, index: this.photos.length + 1, width_px: photo.width, height_px: photo.height };
    this.photos.push(info);
    return info;
  }
  async removePhoto(designId: string, fileId: string): Promise<void> {
    this.record('removePhoto', designId, fileId);
    this.fail();
    this.photos = this.photos.filter(p => p.file_id !== fileId);
  }
  async finishCapture(designId: string, scaleBarMm: number): Promise<void> {
    this.record('finishCapture', designId, scaleBarMm);
    this.fail();
    const d = this.designs.get(designId);
    if (d) this.designs.set(designId, { ...d, state: 'reconstructing', progress: { task: 'photogrammetry.reconstruct', stage: 'features', fraction: 0, message: null, queued: true } });
  }
  async approveDesign(versionId: string): Promise<void> {
    this.record('approveDesign', versionId);
    this.fail();
    const v = this.versions.get(versionId);
    if (v) {
      this.versions.set(versionId, { ...v, state: 'approved', approved: { by: 'phone:ph_1', at: '2026-12-03T10:00:00Z', hashes: { stl: 'a'.repeat(64) } } });
      const d = this.designs.get(v.design_id);
      if (d) this.designs.set(d.design_id, { ...d, state: 'approved', approved_versions: [v.version] });
    }
  }
}

/** A fake device: the camera hands the card a handle that "takes" the queued photos. */
export class FakeDevice implements CaptureDevice {
  readonly queue: CapturedPhoto[] = [];
  readonly pdfs: { base64: string; name: string }[] = [];
  readonly Camera: unknown;
  readonly ModelView: unknown;

  constructor() {
    const queue = this.queue;
    this.Camera = function FakeCamera({ testID, onReady }: CameraProps) {
      useEffect(() => {
        onReady({
          takePhoto: async () => {
            const next = queue.shift();
            if (!next) throw new Error('no photo');
            return next;
          },
        });
        return () => onReady(undefined);
      }, []);
      return createElement('Camera', { testID });
    };
    this.ModelView = function FakeModelView(props: ModelViewProps) {
      return createElement('ModelView', props as never);
    };
  }

  async openPdf(base64: string, name: string): Promise<void> {
    this.pdfs.push({ base64, name });
  }
}

export function designKit(api: RecordingDesignApi, device: CaptureDevice | null = new FakeDevice()): DesignKit {
  return { api, device: device ?? undefined, pollMs: 5 };
}
