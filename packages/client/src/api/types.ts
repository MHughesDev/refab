// REST request and response types of the Refab server (services/api), as
// the phone sees them on the local-network listener and the window through
// the tray's commands (the same routes and bodies).
//
// These mirror the Rust handlers in services/api/src/http/mod.rs and
// services/api/src/pairing/http.rs by hand. They will be generated from the
// server later, like the protocol types. Types the server takes from the
// protocol (printer state, telemetry, local settings, connection) come from
// the generated @refab/protocol package, so `tsc --noEmit` fails when they
// drift. Routes that do not exist yet are in ./pending.ts, not here.

import type { Connection, DeviceId, LocalSettings, PrinterId, PrinterState, Telemetry, TransportKind } from '@refab/protocol';
import type { SettingsMark } from './logbook.ts';

/** Every error: `{"error": {"code", "message", …}}` (services/api/src/http/error.rs). */
export interface ApiErrorBody {
  error: { code: string; message: string; [extra: string]: unknown };
}

// --- Pairing (safety-policy.md "Pairing a phone") ----------------------------

/** `POST /v1/pairing/claim`, on the local-network listener, without a credential. */
export interface ClaimRequest {
  /** The one-time code from the QR payload: 32 lower-case hex characters. */
  code: string;
  /** How the tray lists this phone: 1 to 64 characters. */
  name: string;
}

/** `201` answer to the claim. The credential is `rfp.<phone_id>.<64 hex>`. */
export interface ClaimResponse {
  phone_id: string;
  credential: string;
  /**
   * W-09: the PC's welcome screen had `Also let this phone reach Refab away
   * from home` ticked, and this phone's remote access and the remote link
   * were turned on with the claim (a phone that sent its link key only).
   */
  remote?: boolean;
}

/** `GET /v1/me` for a paired phone. */
export interface MeResponse {
  kind: 'person';
  via: 'phone';
  phone_id: string;
  install_id: string;
}

// --- Fleet (services/api/src/fleet) -------------------------------------------

/** A paired bridge: the tray's bridge core on the PC. */
export interface DeviceRecord {
  device_id: DeviceId;
  name: string;
  /** A live session right now, as the hub last reported. */
  online: boolean;
  /** Last traffic from the bridge, Unix seconds. */
  last_seen_at: number | null;
  revoked: boolean;
  config_version: number;
}

/** `GET /v1/devices`. */
export interface DevicesResponse {
  devices: DeviceRecord[];
}

/** A printer with its shadow state. */
export interface PrinterRecord {
  printer_id: PrinterId;
  device_id: DeviceId;
  name: string;
  driver: string;
  connection: Connection;
  discovery_key: string | null;
  /** Last reported state, `null` until the bridge reports. */
  state: PrinterState | null;
  /** Last reported bridge-local settings (the tray's "Allow auto-approve" tick). */
  local_settings: LocalSettings | null;
  telemetry: Telemetry | null;
  /** Unix seconds: when the printer itself last answered; `null` if never. Older servers leave it out. */
  seen_at?: number | null;
  /** M2: held until a person confirms it is the same machine ("Is this still <name>?"). Sent by an M2 server. */
  identity_check?: boolean;
  /** M2: a scan found this printer at this `host:port`; the app offers "Use new address". Sent by an M2 server. */
  address_changed_to?: string | null;
}

/** `GET /v1/printers`. */
export interface PrintersResponse {
  printers: PrinterRecord[];
}

/** `GET /v1/printers/{printer_id}`, and the answer to `PATCH /v1/printers/{printer_id}` (Rename). */
export interface PrinterResponse {
  printer: PrinterRecord;
}

/** `PATCH /v1/printers/{printer_id}`: the person's Rename (printers-api.md, "Renaming a printer"). */
export interface RenamePrinterRequest {
  /** Trimmed by the server; 1–64 characters. */
  name: string;
}

/** The slicer the PC uses (jobs-api.md, "Slicer"; G-01). */
export interface SlicerStatus {
  /** The slicer Refab will use, or `null` when none answers. */
  found: { kind: 'orcaslicer' | 'prusaslicer'; name: 'OrcaSlicer' | 'PrusaSlicer'; version: string; path: string } | null;
  /** How it was found; `null` with `found`. */
  how: 'chosen' | 'install_folder' | 'path' | 'override' | null;
  /** The program the person chose, or `null`. */
  chosen: string | null;
  /** `REFAB_SLICER_PATH` is set (development): it wins over the choice. */
  override: boolean;
}

/** `GET /v1/slicer`, `POST /v1/slicer/find`, `PUT /v1/slicer`. */
export interface SlicerResponse {
  slicer: SlicerStatus;
}

/** `POST /v1/printers/{printer_id}/temperature` (jobs-api.md "Printer controls"): 0 turns the heater off. */
export interface TemperatureRequest {
  heater: 'nozzle' | 'bed';
  index?: number;
  target_c: number;
}

export type HomeAxis = 'x' | 'y' | 'z';

/** `POST /v1/printers/{printer_id}/home`: at least one axis, each at most once. */
export interface HomeRequest {
  axes: HomeAxis[];
}

/**
 * `POST /v1/printers/{printer_id}/move`: a relative jog, mm, + or -. At least
 * one axis other than 0, each within the printer's build volume (500 mm at
 * most); `feedrate_mm_min` above 0 and at most 12000, or left out for the
 * bridge's default.
 */
export interface MoveRequest {
  x_mm?: number;
  y_mm?: number;
  z_mm?: number;
  feedrate_mm_min?: number;
}

/** A printer query's name (`POST /v1/printers/{printer_id}/query`). */
export type PrinterQueryName =
  | 'firmware_info'
  | 'position'
  | 'endstops'
  | 'temperatures'
  | 'settings'
  | 'bed_mesh';

/** `POST /v1/printers/{printer_id}/query`: one named read-only question. */
export interface PrinterQueryRequest {
  query: PrinterQueryName;
}

/**
 * `200` answer to a printer query: the fields read from the answer (a field
 * the printer did not report is left out) and what it said, line by line.
 */
export interface PrinterQueryAnswer {
  query: PrinterQueryName;
  data: Record<string, unknown>;
  lines: string[];
  truncated?: boolean;
}

/** `202` answer to the temperature, home and move routes: the command sent to the bridge, once. */
export interface ControlSentResponse {
  sent:
    | { type: 'printer.set_temperature'; heater: 'nozzle' | 'bed'; index: number; target_c: number }
    | { type: 'printer.home'; axes: HomeAxis[] }
    | { type: 'printer.move'; x_mm?: number; y_mm?: number; z_mm?: number; feedrate_mm_min?: number };
}

/**
 * A printer a bridge sees, from `POST /v1/printers/scan` (printers-api.md,
 * "Finding printers").
 */
export interface FoundPrinter {
  device_id: DeviceId;
  /** Stable per physical printer on that bridge (`usb:COM3`). */
  discovery_key: string;
  transport: TransportKind;
  /** The driver that would handle it (`marlin_usb`), if the bridge knows. */
  driver: string | null;
  /** The name the port or printer reports (a USB product name). */
  name: string | null;
  model: string | null;
  /** The COM port, or `host:port`. */
  address: string | null;
  /** M2: how the bridge found it: a USB port, an mDNS answer, or an address the person typed. */
  source?: 'usb' | 'mdns' | 'typed' | null;
  /** M2, network only: the printer needs an API key. */
  needs_key?: boolean | null;
  /** M2, network only: the bridge identified it. An unchecked entry cannot be added until a probe succeeds. */
  checked?: boolean | null;
  /** A printer on this install already uses it. */
  added_printer_id: PrinterId | null;
}

/** `POST /v1/printers/probe` (human-only, M2): an address the person typed. */
export interface ProbeRequest {
  device_id: DeviceId;
  host: string;
  port?: number;
  tls?: boolean;
  driver?: 'moonraker' | 'octoprint';
}

/** `200` answer to `POST /v1/printers/probe`. */
export interface ProbeResponse {
  found: FoundPrinter;
}

/** `200` answer to `PUT /v1/printers/{printer_id}/access-code` (human-only, M2). Never holds the key. */
export interface AccessCodeResponse {
  relayed: boolean;
  check: 'ok' | 'refused' | 'unreachable';
}

/** `POST /v1/printers/{printer_id}/connection` (human-only, M2): the person's "Use new address". */
export interface ConnectionRequest {
  host: string;
  port?: number;
  tls?: boolean;
}

/** `200` answer to `POST /v1/printers/scan` (human-only). */
export interface ScanResponse {
  found: FoundPrinter[];
  /** Why something is missing, in plain words (no bridge, or a slow one). */
  note?: string;
}

/** `POST /v1/printers` (human-only). */
export interface AddPrinterRequest {
  device_id: DeviceId;
  /** 1 to 64 characters. */
  name: string;
  driver: string;
  connection: Connection;
  discovery_key?: string;
  /**
   * M2: a network printer's API key, typed only in the secure field. Sent once in this request,
   * never stored, logged or shown by the app or the server.
   */
  access_code?: string;
}

/** `201` answer to `POST /v1/printers`. */
export interface AddPrinterResponse {
  printer: PrinterRecord;
  access_code_relayed: boolean;
}

/** `202` answer to `POST /v1/printers/{printer_id}/stop` (human-only). */
export interface StopResponse {
  sent: 'printer.emergency_stop';
}

// --- Printer profile (printers-api.md, "Printer profile"; ADR-0033) ------------

/** Where an effective value came from: the person, the printer's report, or the catalog profile the person picked. */
export type ProfileSourceKind = 'person' | 'detected' | 'catalog';

/** One effective value with its source; both `null` when no source knows it. */
export interface Sourced<T> {
  value: T | null;
  source: ProfileSourceKind | null;
}

export interface BuildVolume {
  x: number;
  y: number;
  z: number;
}

export type Leveling = 'none' | 'manual' | 'abl' | 'mesh';
export type Extruder = 'direct' | 'bowden';

/** Every value of the effective profile, each with its source. */
export interface ProfileValues {
  build_volume_mm: Sourced<BuildVolume>;
  nozzle_diameter_mm: Sourced<number>;
  nozzle_material: Sourced<string>;
  extruder: Sourced<Extruder>;
  leveling: Sourced<Leveling>;
  mesh_saved: Sourced<boolean>;
  heated_bed: Sourced<boolean>;
  probe_offset_mm: Sourced<{ x?: number; y?: number; z: number }>;
  max_nozzle_c: Sourced<number>;
  max_bed_c: Sourced<number>;
  max_speed_mm_s: Sourced<number>;
  max_accel_mm_s2: Sourced<number>;
  firmware: Sourced<string>;
  /** The machine the firmware names (M115's `MACHINE_TYPE`, `Ender-3`; the printer only). Absent from a server before G-01. */
  machine_type?: Sourced<string>;
}

/** `{profile}`: a printer's effective profile. */
export interface PrinterProfile {
  printer_id: PrinterId;
  /** The printer settings layer's version it was read at; a profile change sends it as `base_version` (G-04). */
  version: number;
  /** The catalog profile the person picked, or `null`. */
  catalog_profile: { id: string; name: string } | null;
  values: ProfileValues;
  /** The caps the policy and the bridge enforce, °C; `null` where unknown (heating is then refused). Never from the catalog. */
  temperature_caps: { nozzle_c: number | null; bed_c: number | null };
}

/** `GET /v1/printers/{printer_id}/profile`. */
export interface PrinterProfileResponse {
  profile: PrinterProfile;
}

// --- Settings (configuration.md; services/api/src/config) ---------------------

export type ApprovalModeValue = 'always_ask' | 'auto_approve';

/** `auto_approve.bed_clear_ack`: `{user, printer, at}`. */
export interface BedClearAck {
  user: string;
  printer: PrinterId;
  at: string;
}

/**
 * The parts of a printer's resolved settings the app reads. The resolved view
 * is nested by the dotted key (`safety.max_nozzle_c` is
 * `resolved.safety.max_nozzle_c`) and always complete.
 */
export interface ResolvedPrinterSettings {
  approval_mode: ApprovalModeValue;
  safety: {
    max_nozzle_c: number | null;
    max_bed_c: number | null;
    require_bed_clear: boolean;
    [key: string]: unknown;
  };
  auto_approve: {
    bed_clear_ack: BedClearAck | null;
    [key: string]: unknown;
  };
  [key: string]: unknown;
}

/** `GET /v1/settings/printer/{printer_id}`. */
export interface PrinterSettingsDoc {
  scope: 'printer';
  id: PrinterId;
  version: number;
  layer: Record<string, unknown>;
  resolved: ResolvedPrinterSettings;
  violations: string[];
  /** The bridge-local settings as last reported (read-only). */
  local?: LocalSettings | null;
  /** Who set each key the layer sets, by flat dotted key (ADR-0037; printers-api.md, `marks`). */
  marks?: Record<string, SettingsMark>;
}

/** `PATCH /v1/settings/printer/{printer_id}` (human-only): flat dotted keys. */
export interface ChangeRequest {
  set?: Record<string, unknown>;
  unset?: string[];
  base_version?: number;
  /** The person is saving this proposal (`spr_…`; ADR-0037). */
  proposal_id?: string;
}

/** The answer to a settings change. */
export interface ChangeResponse {
  settings: PrinterSettingsDoc;
  [extra: string]: unknown;
}

// --- Secrets (human-only; written, never read back) ---------------------------

/** The secrets a person may set: `PUT /v1/secrets/{name}` (ADR-0038: one key per model provider). */
export type SecretName = 'model-api-key' | 'openai-compatible-api-key';

/**
 * `PUT /v1/secrets/{name}` → `204`. `origin` only for
 * `openai-compatible-api-key`: the origin of the saved `assistant.base_url`
 * the key is entered for (`409 origin_changed` otherwise).
 */
export interface SecretBody {
  value: string;
  origin?: string;
}

// --- Files --------------------------------------------------------------------

export type FileKind = 'photo' | 'scan' | 'mesh' | 'cad' | 'gcode';

/** `POST /v1/files?kind=…&name=…` with the bytes as the body → `201`. */
export interface FileRecord {
  file_id: string;
  kind: FileKind;
  name: string;
  content_type: string | null;
  size_bytes: number;
  sha256: string;
}

export interface FileResponse {
  file: FileRecord;
}
