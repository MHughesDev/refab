// Photos → CAD in the chat (photos-to-cad.md; app-socket.md, "Cards"): what
// the capture card, the 3D preview card and the design approval button read
// from the Refab API, and the device parts they draw with.
//
// The cards take only IDs from the Assistant. Everything they show is read
// here, by those IDs, over the person's paired connection; every change
// (a photo, removing one, finishing the capture, approving a version) is a
// human-only function that runs through HumanOnlyGate from a tap. Photos and
// models never pass through the socket or the Assistant.

/** `GET /v1/designs/{id}`'s `design` (mcp-tools.md, "Design tools: schemas"), the fields the cards read. */
export interface DesignInfo {
  design_id: string;
  project_id: string;
  name: string;
  source: 'description' | 'photos' | 'model';
  state:
    | 'created'
    | 'capturing'
    | 'reconstructing'
    | 'cleaning'
    | 'intake'
    | 'modeling'
    | 'review'
    | 'approved'
    | 'failed'
    | 'abandoned';
  state_reason: { code: string; message: string } | null;
  capture: {
    photos: number;
    min_photos: number;
    recommended_photos: number;
    max_photos: number;
    scale_bar_mm: number | null;
  } | null;
  progress: { task: string; stage: string; fraction: number; message: string | null; queued: boolean } | null;
  scan: {
    mesh_file_id: string;
    preview_file_id: string;
    renders: RenderRef[];
    bounding_box_mm: Size;
    volume_mm3: number | null;
    quality: 'full' | 'draft' | 'model';
    fell_back: boolean;
    scale: { confidence: 'high' | 'medium' | 'low' } | null;
  } | null;
  latest_version: number | null;
  approved_versions: number[];
}

export interface Size {
  x: number;
  y: number;
  z: number;
}

export interface RenderRef {
  view: 'iso' | 'front' | 'top' | 'right';
  file_id: string;
}

export interface PieceInfo {
  index: number;
  kind: 'part' | 'dowels';
  file_id: string | null;
  bounding_box_mm: Size;
  fits_target: boolean | null;
}

/** `GET /v1/design-versions/{id}`'s `version`, the fields the cards read. */
export interface DesignVersionInfo {
  version_id: string;
  design_id: string;
  version: number;
  state: 'building' | 'built' | 'build_failed' | 'approved';
  change: { kind: string; summary: string };
  /** The design document; the cards read only `split.joint.kind`. */
  document: Record<string, unknown>;
  files: { step: string | null; stl: string | null; threemf: string | null; glb: string | null; plate: string | null };
  renders: RenderRef[];
  key_dimensions: { name: string; value: number; unit: 'mm' | 'deg' | 'count' | 'ratio' }[];
  bounding_box_mm: Size | null;
  target: { printer_id: string; printer_name: string; chosen: 'intake' | 'largest'; build_volume_mm: Size } | null;
  fits_target: boolean | null;
  pieces: PieceInfo[];
  warnings: { code: string; message: string }[];
  errors: { code: string; message: string }[];
  /** Who approved it, when, and the SHA-256 the approval recorded for each design output, by name (`step`, `stl`, `threemf`, `plate`, `piece_<n>`). */
  approved: { by: string; at: string; hashes: Record<string, string> } | null;
}

/** A photo stored for a design (jobs-api.md, "Designs"). */
export interface PhotoInfo {
  file_id: string;
  index: number;
  width_px: number;
  height_px: number;
}

/** Where the phone pointed for a photo: compass heading and the camera's angle above the table. */
export interface PhotoPose {
  headingDeg: number;
  elevationDeg: number;
}

/** A photo the camera just took, already prepared for upload (location removed). */
export interface CapturedPhoto {
  /** A local `file://` URI of the JPEG. */
  uri: string;
  width: number;
  height: number;
  pose?: PhotoPose;
}

export type Paper = 'a4' | 'letter';

/** Reads and person's changes for the design cards, over the paired connection. */
export interface DesignApi {
  getDesign(designId: string): Promise<{ design: DesignInfo; version: DesignVersionInfo | null }>;
  getDesignVersion(versionId: string): Promise<DesignVersionInfo>;
  listPhotos(designId: string): Promise<PhotoInfo[]>;
  /** True once a design from photos on this install has finished a capture: the scale card is printed. */
  hasFinishedCapture(): Promise<boolean>;
  /** A file's bytes (a GLB, an STL), at most `maxBytes`. */
  fileBytes(fileId: string, maxBytes: number): Promise<Uint8Array>;
  /** A render as a `data:image/png;base64,…` URI for an Image. */
  renderUri(fileId: string): Promise<string>;
  /** The scale card's PDF, base64. */
  scaleCardPdf(paper: Paper): Promise<string>;
  // The person's changes: called only by HumanOnlyGate.
  uploadPhoto(designId: string, photo: CapturedPhoto): Promise<PhotoInfo>;
  removePhoto(designId: string, fileId: string): Promise<void>;
  finishCapture(designId: string, scaleBarMm: number): Promise<void>;
  approveDesign(versionId: string): Promise<void>;
}

/** What the capture card's camera gives it once it is ready. */
export interface CameraHandle {
  /** Takes one photo, prepared for upload. */
  takePhoto(): Promise<CapturedPhoto>;
}

export interface CameraProps {
  testID: string;
  /** Called with the handle once the camera can take photos, and with undefined when it cannot. */
  onReady: (handle: CameraHandle | undefined) => void;
}

/** A model to show in 3D: the version's GLB, or its pieces' STLs laid out apart. */
export type ModelSource = { kind: 'glb'; bytes: Uint8Array } | { kind: 'pieces'; stls: { index: number; bytes: Uint8Array }[] };

export interface ModelViewProps {
  testID: string;
  model: ModelSource;
  accessibilityLabel: string;
}

/** The phone's parts the design cards need: camera, 3D view, the print sheet. */
export interface CaptureDevice {
  Camera: unknown;
  ModelView: unknown;
  /** Opens Android's print sheet for a PDF (base64). */
  openPdf(base64: string, name: string): Promise<void>;
}

/** One `design.progress` frame of the app socket (app-socket.md): a design's run in progress. */
export interface DesignProgressUpdate {
  design_id: string;
  task: string;
  stage: string;
  fraction: number;
  message: string | null;
  queued: boolean;
}

/** Where the open design cards hear the socket's `design.progress` frames. */
export interface DesignProgressFeed {
  subscribe(designId: string, listener: (update: DesignProgressUpdate) => void): () => void;
}

/** The app's feed: the socket publishes each frame, the open cards of that design hear it. */
export class DesignProgressHub implements DesignProgressFeed {
  private readonly listeners = new Map<string, Set<(update: DesignProgressUpdate) => void>>();

  subscribe(designId: string, listener: (update: DesignProgressUpdate) => void): () => void {
    let set = this.listeners.get(designId);
    if (!set) this.listeners.set(designId, (set = new Set()));
    set.add(listener);
    return () => {
      set.delete(listener);
      if (set.size === 0) this.listeners.delete(designId);
    };
  }

  /** Hands a frame to the open cards of its design; a frame that does not hold together is dropped. */
  publish(frame: unknown): void {
    if (!frame || typeof frame !== 'object') return;
    const f = frame as Record<string, unknown>;
    if (typeof f.design_id !== 'string' || typeof f.stage !== 'string' || typeof f.fraction !== 'number' || !Number.isFinite(f.fraction)) return;
    const update: DesignProgressUpdate = {
      design_id: f.design_id,
      task: typeof f.task === 'string' ? f.task : '',
      stage: f.stage,
      fraction: Math.max(0, Math.min(1, f.fraction)),
      message: typeof f.message === 'string' ? f.message : null,
      queued: f.queued === true,
    };
    for (const l of [...(this.listeners.get(update.design_id) ?? [])]) l(update);
  }
}

export interface DesignKit {
  api: DesignApi;
  /** Absent where there is no camera or 3D (the cards then say so). */
  device?: CaptureDevice;
  /** How often a card reads a design again while a run is in progress; 3000 ms by default. */
  pollMs?: number;
  /** The socket's `design.progress` frames, so an open card moves at once; the reads stay the fallback. */
  progress?: DesignProgressFeed;
}

/** The check bar's accepted length (photos-to-cad.md, "The scale card"). */
export const SCALE_BAR_MIN_MM = 90;
export const SCALE_BAR_MAX_MM = 110;
/** The largest GLB or STL the 3D preview downloads. */
export const MODEL_MAX_BYTES = 32 * 1024 * 1024;
