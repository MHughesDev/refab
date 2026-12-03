// The Refab API as the human-only cards see it (the A2UI renderer's
// `HumanOnlyApi`, ADR-0022). Every value a card shows is fetched here by
// the ID the agent gave; every action is an HTTP request to the PC with the
// phone's credential. Nothing here talks to the Assistant.

import type {
  ApprovalRequestView,
  AssistantCardApi,
  CurrentSettingsView,
  HumanOnlyApi,
  JobView,
  PrinterProfileView,
  PrinterSettingsView,
  PrinterView,
  ProposalView,
  SecretKind,
  SettingsPatch,
} from '#a2ui';
import type { RefabClient } from './client.ts';
import type { ChangeRequest, PrinterSettingsDoc } from './types.ts';
import { limitsForm, turnedOffLine } from '@refab/client/api/auto-approve';
import type { GrantSummary, SystemActivity } from '@refab/client/api/client';

/** The lower of the known maxima, or 0 when none is known (the server then refuses heating). */
function effectiveCap(cap: number | null | undefined, ...maxima: unknown[]): number {
  if (typeof cap === 'number') return cap;
  const known = maxima.filter((m): m is number => typeof m === 'number' && Number.isFinite(m));
  return known.length > 0 ? Math.min(...known) : 0;
}

function nested(doc: PrinterSettingsDoc, section: string, key: string): unknown {
  const s = doc.resolved[section];
  return s && typeof s === 'object' ? (s as Record<string, unknown>)[key] : undefined;
}

export function settingsView(
  doc: PrinterSettingsDoc,
  printerName: string,
  pcAllows: boolean,
  grants: GrantSummary[] = [],
  activity: SystemActivity[] = [],
): PrinterSettingsView {
  return {
    printerId: doc.id,
    printerName,
    approvalMode: doc.resolved.approval_mode,
    localAutoApproveAllowed: pcAllows,
    maxNozzleTempC: effectiveCap(
      doc.resolved.safety.max_nozzle_c,
      nested(doc, 'machine', 'max_nozzle_c'),
      nested(doc, 'capabilities', 'max_nozzle_c'),
    ),
    maxBedTempC: effectiveCap(
      doc.resolved.safety.max_bed_c,
      nested(doc, 'machine', 'max_bed_c'),
      nested(doc, 'capabilities', 'max_bed_c'),
    ),
    ackAt: ackTime(nested(doc, 'auto_approve', 'bed_clear_ack')),
    maxJobsPerDay: numberOr(nested(doc, 'auto_approve', 'max_jobs_per_day'), 5),
    limits: limitsForm(doc.resolved.auto_approve),
    agents: agentChoices(grants),
    turnedOff: doc.resolved.approval_mode === 'auto_approve' ? null : turnedOffLine(activity, doc.version),
  };
}

/** The grants a person may put on the list: not revoked, the Refab Assistant first. */
function agentChoices(grants: GrantSummary[]): Array<{ id: string; name: string }> {
  return grants
    .filter(g => !g.revoked)
    .sort((a, b) => Number(b.kind === 'assistant') - Number(a.kind === 'assistant'))
    .map(g => ({ id: g.agent_id, name: g.kind === 'assistant' ? 'Refab Assistant' : g.name }));
}

function ackTime(ack: unknown): string | undefined {
  const at = ack && typeof ack === 'object' ? (ack as Record<string, unknown>).at : undefined;
  return typeof at === 'string' ? at : undefined;
}

function numberOr(v: unknown, fallback: number): number {
  return typeof v === 'number' && Number.isFinite(v) ? v : fallback;
}

export class RefabHumanOnlyApi implements HumanOnlyApi {
  private readonly client: RefabClient;

  /**
   * The Assistant's settings card (M1-32): read, the person's Save (with the
   * proposal's ID when saving one) and Check connection, each over the same
   * client; and Settings → Assistant, opened by `openAssistantSettings`.
   */
  readonly assistant: AssistantCardApi;

  /** `_now` is kept for callers; the acknowledgment's time is the server's (M2). */
  constructor(client: RefabClient, _now: () => Date = () => new Date(), openAssistantSettings?: () => void) {
    this.client = client;
    this.assistant = {
      getAssistant: () => client.getAssistant(),
      changeAssistantSettings: change => client.changeAssistantSettings(change),
      checkAssistantConnection: () => client.checkAssistantConnection(),
      ...(openAssistantSettings ? { openAssistantSettings } : {}),
    };
  }

  async getApprovalRequest(approvalRequestId: string): Promise<ApprovalRequestView> {
    const r = await this.client.getApprovalRequest(approvalRequestId);
    return {
      id: r.approval_request_id,
      status: r.status,
      jobName: r.job_name,
      printerName: r.printer_name,
      material: r.material,
      nozzleTempC: r.nozzle_c,
      bedTempC: r.bed_c,
      estimatedSeconds: r.estimated_s,
      requestedBy: r.requested_by.name,
      bedClearRequired: r.bed_clear_required,
      routed: r.routed === true,
    };
  }

  async approveJob(approvalRequestId: string, options: { bedClearConfirmed: boolean }): Promise<void> {
    // The job is looked up from the API by the request's ID, never taken from the agent.
    const r = await this.client.getApprovalRequest(approvalRequestId);
    await this.client.approveJob(r.job_id, {
      approval_request_id: r.approval_request_id,
      bed_clear_confirmed: r.bed_clear_required ? options.bedClearConfirmed : false,
    });
  }

  async denyJob(approvalRequestId: string): Promise<void> {
    const r = await this.client.getApprovalRequest(approvalRequestId);
    await this.client.denyJob(r.job_id, { approval_request_id: r.approval_request_id });
  }

  async getJob(jobId: string): Promise<JobView> {
    const j = await this.client.getJob(jobId);
    return { id: j.job_id, name: j.name, printerName: j.printer_name ?? '', state: j.state };
  }

  /** The BedClearCard's confirm (G-09): `POST /v1/jobs/{job_id}/bed-clear`, from the person's press only. */
  async confirmBedClear(jobId: string): Promise<void> {
    await this.client.confirmBedClear(jobId as never);
  }

  async cancelJob(jobId: string): Promise<void> {
    await this.client.cancelJob(jobId);
  }

  async getPrinter(printerId: string): Promise<PrinterView> {
    const p = await this.client.getPrinter(printerId);
    return { id: p.printer_id, name: p.name };
  }

  async stopPrinter(printerId: string): Promise<void> {
    await this.client.stopPrinter(printerId);
  }

  async engageKillSwitch(): Promise<void> {
    await this.client.engageKillSwitch();
  }

  async submitSecret(printerId: string, secret: SecretKind, value: string): Promise<void> {
    if (secret !== 'access_code') throw new Error('Unknown secret.');
    const { check } = await this.client.putAccessCode(printerId, value);
    if (check === 'refused') throw new Error('The printer refused that API key. Check it and try again.');
    if (check === 'unreachable') throw new Error('The key was saved, but the printer did not answer. Check that it is on.');
  }

  async getPrinterSettings(printerId: string): Promise<PrinterSettingsView> {
    const [doc, printer, grants, activity] = await Promise.all([
      this.client.getPrinterSettings(printerId),
      this.client.getPrinter(printerId),
      // Names and the turned-off line only: the card still works without them.
      this.client.listGrants().catch(() => []),
      this.client.listSystemActivity(printerId as never).catch(() => []),
    ]);
    const pcAllows = doc.local?.allow_auto_approve ?? printer.local_settings?.allow_auto_approve ?? false;
    return settingsView(doc, printer.name, pcAllows, grants, activity);
  }

  async getPrinterProfile(printerId: string): Promise<PrinterProfileView> {
    const [profile, printer] = await Promise.all([this.client.getPrinterProfile(printerId), this.client.getPrinter(printerId)]);
    return { printerId: printer.printer_id, printerName: printer.name, profile };
  }

  async getProposal(proposalId: string): Promise<ProposalView> {
    const proposal = await this.client.getProposal(proposalId);
    if (proposal.scope !== 'printer') return { proposal };
    const printer = await this.client.getPrinter(proposal.id).catch(() => undefined);
    return { proposal, printerName: printer?.name };
  }

  async getCurrentSettings(scope: 'printer' | 'install', printerId: string | undefined): Promise<CurrentSettingsView> {
    if (scope === 'printer') {
      if (!printerId) throw new Error('Which printer?');
      const doc = await this.client.getPrinterSettings(printerId);
      return { version: doc.version, resolved: doc.resolved };
    }
    const doc = await this.client.getInstallSettings();
    return { version: doc.version, resolved: doc.resolved };
  }

  async dismissProposal(proposalId: string): Promise<void> {
    await this.client.dismissProposal(proposalId);
  }

  /**
   * The standing bed-clear acknowledgment, by this phone's person: the
   * server stores it with its own clock (jobs-api.md, "Auto-approve (M2)"),
   * so the phone's clock is never sent.
   */
  private async bedClearAck(printerId: string): Promise<{ user: string; printer: string }> {
    const me = await this.client.me();
    if (!me.user_id) throw new Error('This PC cannot take an acknowledgment from the phone yet.');
    return { user: me.user_id, printer: printerId };
  }

  async saveSettings(printerId: string | undefined, patch: SettingsPatch): Promise<void> {
    if (patch.section === 'proposal') {
      // The values on the card's screen, as one change by the person with
      // the proposal's ID and the version the card showed (app-socket.md,
      // "Proposals"). Never applied without this tap.
      const change: ChangeRequest = { base_version: patch.baseVersion, proposal_id: patch.proposalId };
      if (Object.keys(patch.set).length > 0) change.set = { ...patch.set };
      if (patch.unset.length > 0) change.unset = [...patch.unset];
      if (patch.scope === 'printer') {
        if (!printerId) throw new Error('Which printer?');
        if (change.set?.approval_mode === 'auto_approve') {
          // The person ticked the acknowledgment in the card; a proposal never carries it.
          if (!patch.standingBedClearAck) throw new Error('Auto-approve needs the standing bed-clear acknowledgment.');
          change.set['auto_approve.bed_clear_ack'] = await this.bedClearAck(printerId);
        }
        await this.client.changePrinterSettings(printerId, change);
      } else {
        await this.client.changeInstallSettings(change);
      }
      return;
    }
    if (!printerId) throw new Error('Which printer?');
    if (patch.section === 'machine_profile') {
      // The profile form's one change by the person, as the card built it
      // from the form (app-ui.md, "The profile form"), against the version
      // the form was filled from (G-04): if the layer moved on since (the
      // window, a proposal, detection), the server answers 409.
      const change: ChangeRequest = { base_version: patch.baseVersion };
      if (Object.keys(patch.set).length > 0) change.set = { ...patch.set };
      if (patch.unset.length > 0) change.unset = [...patch.unset];
      if (!change.set && !change.unset) return;
      await this.client.changePrinterSettings(printerId, change);
      return;
    }
    const doc = await this.client.getPrinterSettings(printerId);
    let change: ChangeRequest;
    if (patch.section === 'approval_mode') {
      if (patch.approvalMode === 'auto_approve') {
        if (!patch.standingBedClearAck) throw new Error('Auto-approve needs the standing bed-clear acknowledgment.');
        change = {
          set: {
            approval_mode: 'auto_approve',
            'auto_approve.bed_clear_ack': await this.bedClearAck(printerId),
          },
        };
        if (patch.limits && change.set) {
          // The limits never carry the mode or the acknowledgment.
          for (const [k, v] of Object.entries(patch.limits.set)) {
            if (k !== 'approval_mode' && k !== 'auto_approve.bed_clear_ack') change.set[k] = v;
          }
          if (patch.limits.unset.length > 0) change.unset = [...patch.limits.unset];
        }
        if (patch.maxJobsPerDay !== undefined && change.set) change.set['auto_approve.max_jobs_per_day'] = patch.maxJobsPerDay;
      } else {
        change = { set: { approval_mode: 'always_ask' } };
      }
    } else {
      change = { set: { 'safety.max_nozzle_c': patch.maxNozzleTempC, 'safety.max_bed_c': patch.maxBedTempC } };
    }
    change.base_version = doc.version;
    await this.client.changePrinterSettings(printerId, change);
  }
}
