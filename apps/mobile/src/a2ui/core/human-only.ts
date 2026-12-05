// Human-only actions (safety-policy.md "Human-only actions", ADR-0021,
// ADR-0022): Approve/Deny with bed-clear, bed-clear at start (G-09), Cancel, Stop Printer, the kill
// switch, secrets and safety settings; and from P1 a design's photos, its
// capture and approving a version for printing, a project's rename, archive,
// export, delete and its notes' edits, importing a project, and the scan
// tier's pin and detection; from M1-32 the Assistant's own settings and
// Check connection (ADR-0038). They never pass through any agent.
//
// The only way to run one is `HumanOnlyGate.run` with a `UserActivation`
// that a human-only card's own press handler created from the tap. The gate
// then calls the injected `HumanOnlyApi`, `DesignKit`, `ProjectKit` or
// `ComputeKit` (the app's HTTP
// client with the user's session). Nothing here sends anything to the agent: the agent
// learns the outcome from the Refab API, not from the renderer.

import type { PrinterProfile } from '@refab/client/api/types';
import type { Proposal } from '@refab/client/api/logbook';
import type { LimitsChange, LimitsForm } from '@refab/client/api/auto-approve';
import { checkAfterSave, isAssistantProposal, proposalChange } from '@refab/client/assistant/settings';
import type { AssistantCheck, AssistantDocument, AssistantSettingsChange } from '@refab/client/assistant/settings';
import { HUMAN_ONLY_FUNCTIONS } from '../catalogs/refab-catalog.ts';
import { SCALE_BAR_MAX_MM, SCALE_BAR_MIN_MM } from './design.ts';
import type { CapturedPhoto, DesignKit, Paper } from './design.ts';
import { EXPORT_MAX_BYTES, NOTE_MAX, PROJECT_NAME_MAX } from './project.ts';
import type { ComputeKit, PinnedTier, ProjectKit } from './project.ts';

export type ApprovalMode = 'always_ask' | 'auto_approve';
export type SecretKind = 'access_code';
export type SettingsSection = 'approval_mode' | 'safety_limits' | 'machine_profile' | 'proposal' | 'assistant';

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
  /** M2: the router chose the printer: the card says `Picked for you` (ADR-0046). */
  routed?: boolean;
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
  /** When the standing bed-clear acknowledgment was given (RFC 3339), while auto-approve is on (M2). */
  ackAt?: string;
  /** `auto_approve.max_jobs_per_day`: standing starts in any 24 hours (M2; default 5). */
  maxJobsPerDay?: number;
  /** Every auto-approve limit, as the form shows it (M2). */
  limits?: LimitsForm;
  /** The grants a person may put on the list, by name (the Refab Assistant first). */
  agents?: Array<{ id: string; name: string }>;
  /** `Turned off: the print was stopped.` while the system's turn-off stands (M2). */
  turnedOff?: string | null;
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
  | {
      section: 'approval_mode';
      approvalMode: ApprovalMode;
      standingBedClearAck: boolean;
      /** `Prints a day` (1–100), sent with the mode when given. */
      maxJobsPerDay?: number;
      /** Every limit, sent with the mode and the acknowledgment as one change (M2). */
      limits?: LimitsChange;
    }
  | { section: 'safety_limits'; maxNozzleTempC: number; maxBedTempC: number }
  /** The profile form's one change, built by the card from the form (app-ui.md, "The profile form"). */
  /** `baseVersion`: the profile's `version` the form was filled from (G-04; a moved layer is `409 version_conflict`). */
  | { section: 'machine_profile'; set: Record<string, unknown>; unset: string[]; baseVersion: number }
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
 * Settings → Assistant in a card (`section: "assistant"`; ADR-0038): only
 * the keys the person changed on the card, with the version it showed. The
 * gate saves it on the Assistant's own route (`AssistantCardApi`), never
 * through `HumanOnlyApi.saveSettings`.
 */
export interface AssistantPatch {
  section: 'assistant';
  change: AssistantSettingsChange;
}

/**
 * The Assistant's settings as the `SettingsCard` (`assistant`, and a
 * proposal of `assistant.*` keys) reaches them (app-socket.md, "Settings",
 * "Check connection"). The app implements it with its HTTP client; every
 * call but the read is the person's own, from a tap. A key never passes
 * through it: the card shows only whether one is set.
 */
export interface AssistantCardApi {
  /** `GET /v1/assistant`. */
  getAssistant(): Promise<AssistantDocument>;
  /** Human-only: `PATCH /v1/assistant/settings` (with `proposal_id` when saving a proposal). */
  changeAssistantSettings(change: AssistantSettingsChange): Promise<AssistantDocument>;
  /** Human-only: `POST /v1/assistant/check` on the saved settings. */
  checkAssistantConnection(): Promise<AssistantCheck>;
  /** Opens Settings → Assistant, where a key is typed (navigation only: it sends nothing). */
  openAssistantSettings?(): void;
}

/** What saving the Assistant's settings answered: the settings now, and the check run after a change of where requests go. */
export interface AssistantSaved {
  document: AssistantDocument;
  /** The check after the save, when it ran. */
  check?: AssistantCheck;
  /** Why the check after the save did not run (its error code), when it was due. */
  checkRefused?: string;
}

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
  /**
   * Human-only (G-09): `POST /v1/jobs/{job_id}/bed-clear` `{confirmed: true}`
   * for a job waiting for bed-clear. Without it, the BedClearCard's button
   * says it is not available here.
   */
  confirmBedClear?(jobId: string): Promise<void>;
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
  /** The Assistant's settings (M1-32); without it, the `assistant` section and saving an Assistant proposal say they are not available. */
  assistant?: AssistantCardApi;
}

/** Arguments of each human-only function, plus the values typed locally. */
export interface HumanOnlyCalls {
  approveJob: { approvalRequestId: string; bedClearConfirmed: boolean };
  denyJob: { approvalRequestId: string };
  confirmBedClear: { jobId: string };
  cancelJob: { jobId: string };
  stopPrinter: { printerId: string };
  engageKillSwitch: Record<string, never>;
  submitSecret: { printerId: string; secret: SecretKind; value: string };
  saveSettings: { printerId?: string; patch: SettingsPatch | AssistantPatch };
  dismissProposal: { proposalId: string };
  /** Check connection on the saved settings (`POST /v1/assistant/check`). */
  checkAssistantConnection: Record<string, never>;
  // Photos → CAD (app-socket.md, "Cards"): run on the DesignKit's API.
  openScaleCard: { paper: Paper };
  /** `take` is the capture card's camera: the photo comes from the tap, never from an argument. */
  uploadPhoto: { designId: string; take: () => Promise<CapturedPhoto> };
  removePhoto: { designId: string; fileId: string };
  finishCapture: { designId: string; scaleBarMm: number };
  approveDesign: { designVersionId: string };
  // Projects and the scan tier (app-socket.md, "Cards"): on the ProjectKit and ComputeKit.
  /** `name` is what the person typed in the card. */
  renameProject: { projectId: string; name: string };
  archiveProject: { projectId: string; archived: boolean };
  /** `name` is the project's name as the card read it from the API, for the file's name. */
  exportProject: { projectId: string; name: string };
  deleteProject: { projectId: string };
  /** `text` is what the person typed in the card. */
  editProjectNote: { projectId: string; noteId: string; text: string };
  deleteProjectNote: { projectId: string; noteId: string };
  importProject: { fileId: string };
  setComputePin: { tier: PinnedTier };
  detectCompute: Record<string, never>;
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
  /** The project cards' API and the share sheet; absent where the app has none. */
  readonly projects?: ProjectKit;
  /** The scan tier card's API; absent where the app has none. */
  readonly compute?: ComputeKit;
  private readonly now: () => number;

  constructor(api: HumanOnlyApi, now: () => number = Date.now, design?: DesignKit, kits: { projects?: ProjectKit; compute?: ComputeKit } = {}) {
    this.api = api;
    this.now = now;
    this.design = design;
    this.projects = kits.projects;
    this.compute = kits.compute;
  }

  private designKit(): DesignKit {
    if (!this.design) throw new Error('Designs are not available here.');
    return this.design;
  }

  private projectKit(): ProjectKit {
    if (!this.projects) throw new Error('Projects are not available here.');
    return this.projects;
  }

  private assistantApi(): AssistantCardApi {
    if (!this.api.assistant) throw new Error("The Assistant's settings are not available here.");
    return this.api.assistant;
  }

  /**
   * Saves the Assistant's settings as one change by the person, then, when
   * the change moved where requests go (and the Assistant is not off), runs
   * Check connection: both from the one tap that saved.
   */
  private async saveAssistant(change: AssistantSettingsChange): Promise<AssistantSaved> {
    const api = this.assistantApi();
    const before = (await api.getAssistant()).settings;
    const document = await api.changeAssistantSettings(change);
    if (!checkAfterSave(before, document.settings)) return { document };
    try {
      return { document, check: await api.checkAssistantConnection() };
    } catch (e) {
      const code = e instanceof Error ? (e as { code?: unknown }).code : undefined;
      return { document, checkRefused: typeof code === 'string' ? code : 'unknown' };
    }
  }

  private computeKit(): ComputeKit {
    if (!this.compute) throw new Error('The scan tier is not available here.');
    return this.compute;
  }

  /** Runs one function for one tap; answers what the API answered (an import's new project), else nothing. */
  async run<N extends HumanOnlyFunctionName>(
    name: N,
    args: HumanOnlyCalls[N],
    activation: UserActivation | undefined,
  ): Promise<unknown> {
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
      case 'confirmBedClear': {
        if (!api.confirmBedClear) throw new Error('The bed check is not available here.');
        return api.confirmBedClear((args as HumanOnlyCalls['confirmBedClear']).jobId);
      }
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
        const patch = a.patch;
        if (patch.section === 'assistant') {
          if (a.printerId !== undefined) throw new Error("The Assistant's settings are not a printer's.");
          return this.saveAssistant(patch.change);
        }
        if (patch.section === 'proposal' && patch.scope === 'install') {
          // An Assistant proposal is saved on its own route (app-socket.md, "Settings").
          const keys = [...Object.keys(patch.set), ...patch.unset];
          const items = keys.map(key => ({ key }));
          if (isAssistantProposal({ scope: 'install', items })) {
            return this.saveAssistant(proposalChange(patch, patch.baseVersion, patch.proposalId));
          }
          if (keys.some(k => k.startsWith('assistant.'))) throw new Error("The Assistant's settings are saved on their own.");
        }
        if (a.printerId === undefined && patch.section !== 'proposal') throw new Error('Which printer?');
        return api.saveSettings(a.printerId, patch);
      }
      case 'dismissProposal':
        return api.dismissProposal((args as HumanOnlyCalls['dismissProposal']).proposalId);
      case 'checkAssistantConnection':
        return this.assistantApi().checkAssistantConnection();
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
      case 'renameProject': {
        const a = args as HumanOnlyCalls['renameProject'];
        const typed = typeof a.name === 'string' ? a.name.trim() : '';
        if (typed.length === 0 || typed.length > PROJECT_NAME_MAX) throw new Error(`A project's name is 1–${PROJECT_NAME_MAX} characters.`);
        return this.projectKit().api.renameProject(a.projectId, typed);
      }
      case 'archiveProject': {
        const a = args as HumanOnlyCalls['archiveProject'];
        if (typeof a.archived !== 'boolean') throw new Error('Archive or unarchive?');
        return this.projectKit().api.setProjectArchived(a.projectId, a.archived);
      }
      case 'exportProject': {
        const a = args as HumanOnlyCalls['exportProject'];
        const kit = this.projectKit();
        if (!kit.share) throw new Error('This phone cannot share a file.');
        const file = await kit.api.exportProject(a.projectId, a.name);
        if (!(file.bytes <= EXPORT_MAX_BYTES) || !file.uri.startsWith('file://')) throw new Error('The export did not arrive.');
        return kit.share(file);
      }
      case 'deleteProject':
        return this.projectKit().api.deleteProject((args as HumanOnlyCalls['deleteProject']).projectId);
      case 'editProjectNote': {
        const a = args as HumanOnlyCalls['editProjectNote'];
        const typed = typeof a.text === 'string' ? a.text.trim() : '';
        if (typed.length === 0 || typed.length > NOTE_MAX) throw new Error(`A note is 1–${NOTE_MAX} characters.`);
        return this.projectKit().api.editProjectNote(a.projectId, a.noteId, typed);
      }
      case 'deleteProjectNote': {
        const a = args as HumanOnlyCalls['deleteProjectNote'];
        return this.projectKit().api.deleteProjectNote(a.projectId, a.noteId);
      }
      case 'importProject':
        return this.projectKit().api.importProject((args as HumanOnlyCalls['importProject']).fileId);
      case 'setComputePin': {
        const { tier } = args as HumanOnlyCalls['setComputePin'];
        if (tier !== null && tier !== 'other_gpu' && tier !== 'cpu') throw new Error('Unknown tier.');
        return this.computeKit().api.setComputePin(tier);
      }
      case 'detectCompute':
        return this.computeKit().api.detectCompute();
      default:
        throw new Error(`Unhandled human-only function '${String(name)}'.`);
    }
  }
}
