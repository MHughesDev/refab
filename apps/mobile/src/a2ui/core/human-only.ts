// Human-only actions (safety-policy.md "Human-only actions", ADR-0021,
// ADR-0022): Approve/Deny with bed-clear, Cancel, Stop Printer, the kill
// switch, secrets and safety settings; and from P1 a design's photos, its
// capture and approving a version for printing. They never pass through any
// agent.
//
// The only way to run one is `HumanOnlyGate.run` with a `UserActivation`
// that a human-only card's own press handler created from the tap. The gate
// then calls the injected `HumanOnlyApi` or `DesignKit` (the app's HTTP
// client with the user's session). Nothing here sends anything to the agent: the agent
// learns the outcome from the Refab API, not from the renderer.

import type { PrinterProfile } from '@refab/client/api/types';
import type { Proposal } from '@refab/client/api/logbook';
import { HUMAN_ONLY_FUNCTIONS } from '../catalogs/refab-catalog.ts';
import { SCALE_BAR_MAX_MM, SCALE_BAR_MIN_MM } from './design.ts';
import type { CapturedPhoto, DesignKit, Paper } from './design.ts';

export type ApprovalMode = 'always_ask' | 'auto_approve';
export type SecretKind = 'access_code';
export type SettingsSection = 'approval_mode' | 'safety_limits' | 'machine_profile' | 'proposal';

/** What an ApprovalCard shows, fetched from the API by approval request ID. */
export interface ApprovalRequestView {
  id: string;
  status: 'pending' | 'approved' | 'denied' | 'expired';
  jobName: string;
  printerName: string;
  material: string;
  nozzleTempC: number;
  bedTempC: number;
  estimatedSeconds: number;
  requestedBy: string;
  bedClearRequired: boolean;
}

export interface JobView {
  id: string;
  name: string;
  printerName: string;
  state: string;
}

export interface PrinterView {
  id: string;
  name: string;
}

export interface PrinterSettingsView {
  printerId: string;
  printerName: string;
  approvalMode: ApprovalMode;
  /** The "Allow auto-approve" tick on the bridge, reported read-only. */
  localAutoApproveAllowed: boolean;
  maxNozzleTempC: number;
  maxBedTempC: number;
}

/** What the profile form (SettingsCard `machine_profile`) shows, fetched from the API by printer ID. */
export interface PrinterProfileView {
  printerId: string;
  printerName: string;
  /** The effective profile, each value with its source (printers-api.md, "Printer profile"). */
  profile: PrinterProfile;
}

/** What the proposal view (SettingsCard `proposal`) shows, fetched from the API by proposal ID. */
export interface ProposalView {
  proposal: Proposal;
  /** The printer's name, for a proposal on a printer's layer. */
  printerName?: string;
}

/** A layer's settings as they are now: what a proposal card shows after the values changed. */
export interface CurrentSettingsView {
  version: number;
  /** The resolved view, nested by the dotted key. */
  resolved: Record<string, unknown>;
}

export type SettingsPatch =
  | { section: 'approval_mode'; approvalMode: ApprovalMode; standingBedClearAck: boolean }
  | { section: 'safety_limits'; maxNozzleTempC: number; maxBedTempC: number }
  /** The profile form's one change, built by the card from the form (app-ui.md, "The profile form"). */
  | { section: 'machine_profile'; set: Record<string, unknown>; unset: string[] }
  /**
   * A proposal saved by the person: the values on the card's screen (which
   * the person may have changed) as one change with the proposal's ID and
   * the version the card showed (app-socket.md, "Proposals").
   */
  | {
      section: 'proposal';
      proposalId: string;
      scope: 'printer' | 'install';
      baseVersion: number;
      set: Record<string, unknown>;
      unset: string[];
      /** The person ticked the standing bed-clear acknowledgment in the card (a proposal never carries it). */
      standingBedClearAck: boolean;
    };

/**
 * The part of the Refab API client the human-only cards use. The app (M1-11)
 * implements it with its generated HTTP client and the user's session; tests
 * use a recording mock. Every call is a human action.
 */
export interface HumanOnlyApi {
  getApprovalRequest(approvalRequestId: string): Promise<ApprovalRequestView>;
  approveJob(approvalRequestId: string, options: { bedClearConfirmed: boolean }): Promise<void>;
  denyJob(approvalRequestId: string): Promise<void>;
  getJob(jobId: string): Promise<JobView>;
  cancelJob(jobId: string): Promise<void>;
  getPrinter(printerId: string): Promise<PrinterView>;
  stopPrinter(printerId: string): Promise<void>;
  engageKillSwitch(): Promise<void>;
  submitSecret(printerId: string, secret: SecretKind, value: string): Promise<void>;
  getPrinterSettings(printerId: string): Promise<PrinterSettingsView>;
  getPrinterProfile(printerId: string): Promise<PrinterProfileView>;
  /** `printerId` is absent only for a proposal on the install's layer. */
  saveSettings(printerId: string | undefined, patch: SettingsPatch): Promise<void>;
  getProposal(proposalId: string): Promise<ProposalView>;
  /** The layer's settings now: a printer's (by its ID) or the install's. */
  getCurrentSettings(scope: 'printer' | 'install', printerId: string | undefined): Promise<CurrentSettingsView>;
  dismissProposal(proposalId: string): Promise<void>;
}

/** Arguments of each human-only function, plus the values typed locally. */
export interface HumanOnlyCalls {
  approveJob: { approvalRequestId: string; bedClearConfirmed: boolean };
  denyJob: { approvalRequestId: string };
  cancelJob: { jobId: string };
  stopPrinter: { printerId: string };
  engageKillSwitch: Record<string, never>;
  submitSecret: { printerId: string; secret: SecretKind; value: string };
  saveSettings: { printerId?: string; patch: SettingsPatch };
  dismissProposal: { proposalId: string };
  // Photos → CAD (app-socket.md, "Cards"): run on the DesignKit's API.
  openScaleCard: { paper: Paper };
  /** `take` is the capture card's camera: the photo comes from the tap, never from an argument. */
  uploadPhoto: { designId: string; take: () => Promise<CapturedPhoto> };
  removePhoto: { designId: string; fileId: string };
  finishCapture: { designId: string; scaleBarMm: number };
  approveDesign: { designVersionId: string };
}

export type HumanOnlyFunctionName = keyof HumanOnlyCalls;

export class HumanOnlyActivationError extends Error {
  readonly code = 'USER_ACTIVATION_REQUIRED';
}

/**
 * Proof that a person tapped a human-only card. Only `userActivationFromPress`
 * creates one; it is good for one call within `ACTIVATION_TTL_MS`.
 */
export interface UserActivation {
  readonly createdAt: number;
}

const ACTIVATION_TTL_MS = 2000;
const liveActivations = new WeakSet<UserActivation>();

/** The press event a React Native `Pressable` passes to `onPress`. */
export interface PressEventLike {
  nativeEvent?: unknown;
}

/**
 * Creates a user activation from a press. Call it only inside the `onPress`
 * handler of a human-only card's own button, synchronously, with the event
 * the handler received.
 */
export function userActivationFromPress(event: PressEventLike | undefined, now: () => number = Date.now): UserActivation {
  if (!event || typeof event !== 'object' || event.nativeEvent === undefined) {
    throw new HumanOnlyActivationError('A human-only action needs the press event of a tap.');
  }
  const activation: UserActivation = Object.freeze({ createdAt: now() });
  liveActivations.add(activation);
  return activation;
}

function consumeActivation(activation: UserActivation | undefined, now: number): void {
  if (!activation || !liveActivations.has(activation)) {
    throw new HumanOnlyActivationError('A human-only action needs a tap on its card.');
  }
  liveActivations.delete(activation);
  if (now - activation.createdAt > ACTIVATION_TTL_MS || now < activation.createdAt) {
    throw new HumanOnlyActivationError('The tap that started this human-only action has expired.');
  }
}

export function isHumanOnlyFunction(name: string): name is HumanOnlyFunctionName {
  return HUMAN_ONLY_FUNCTIONS.has(name);
}

/** Runs human-only functions for a tap, and only for a tap. */
export class HumanOnlyGate {
  readonly api: HumanOnlyApi;
  /** The design cards' API and device parts; absent where the app has none. */
  readonly design?: DesignKit;
  private readonly now: () => number;

  constructor(api: HumanOnlyApi, now: () => number = Date.now, design?: DesignKit) {
    this.api = api;
    this.now = now;
    this.design = design;
  }

  private designKit(): DesignKit {
    if (!this.design) throw new Error('Designs are not available here.');
    return this.design;
  }

  async run<N extends HumanOnlyFunctionName>(
    name: N,
    args: HumanOnlyCalls[N],
    activation: UserActivation | undefined,
  ): Promise<void> {
    if (!isHumanOnlyFunction(name)) {
      throw new Error(`'${String(name)}' is not a human-only function.`);
    }
    consumeActivation(activation, this.now());
    const api = this.api;
    switch (name) {
      case 'approveJob': {
        const a = args as HumanOnlyCalls['approveJob'];
        return api.approveJob(a.approvalRequestId, { bedClearConfirmed: a.bedClearConfirmed });
      }
      case 'denyJob':
        return api.denyJob((args as HumanOnlyCalls['denyJob']).approvalRequestId);
      case 'cancelJob':
        return api.cancelJob((args as HumanOnlyCalls['cancelJob']).jobId);
      case 'stopPrinter':
        return api.stopPrinter((args as HumanOnlyCalls['stopPrinter']).printerId);
      case 'engageKillSwitch':
        return api.engageKillSwitch();
      case 'submitSecret': {
        const a = args as HumanOnlyCalls['submitSecret'];
        return api.submitSecret(a.printerId, a.secret, a.value);
      }
      case 'saveSettings': {
        const a = args as HumanOnlyCalls['saveSettings'];
        if (a.printerId === undefined && a.patch.section !== 'proposal') throw new Error('Which printer?');
        return api.saveSettings(a.printerId, a.patch);
      }
      case 'dismissProposal':
        return api.dismissProposal((args as HumanOnlyCalls['dismissProposal']).proposalId);
      case 'openScaleCard': {
        const { paper } = args as HumanOnlyCalls['openScaleCard'];
        if (paper !== 'a4' && paper !== 'letter') throw new Error('Unknown paper size.');
        const kit = this.designKit();
        if (!kit.device) throw new Error('This phone cannot open the scale card.');
        const pdf = await kit.api.scaleCardPdf(paper);
        return kit.device.openPdf(pdf, `refab-scale-card-${paper}.pdf`);
      }
      case 'uploadPhoto': {
        const a = args as HumanOnlyCalls['uploadPhoto'];
        const kit = this.designKit();
        const photo = await a.take();
        await kit.api.uploadPhoto(a.designId, photo);
        return;
      }
      case 'removePhoto': {
        const a = args as HumanOnlyCalls['removePhoto'];
        return this.designKit().api.removePhoto(a.designId, a.fileId);
      }
      case 'finishCapture': {
        const a = args as HumanOnlyCalls['finishCapture'];
        if (!Number.isFinite(a.scaleBarMm) || a.scaleBarMm < SCALE_BAR_MIN_MM || a.scaleBarMm > SCALE_BAR_MAX_MM) {
          throw new Error(`The check bar must measure ${SCALE_BAR_MIN_MM}–${SCALE_BAR_MAX_MM} mm.`);
        }
        return this.designKit().api.finishCapture(a.designId, a.scaleBarMm);
      }
      case 'approveDesign':
        return this.designKit().api.approveDesign((args as HumanOnlyCalls['approveDesign']).designVersionId);
      default:
        throw new Error(`Unhandled human-only function '${String(name)}'.`);
    }
  }
}
