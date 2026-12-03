// Test doubles: a recording Refab API client for the human-only cards, and a
// recording agent channel.

import type {
  ApprovalRequestView,
  CurrentSettingsView,
  HumanOnlyApi,
  JobView,
  PrinterProfileView,
  PrinterSettingsView,
  PrinterView,
  ProposalView,
  SecretKind,
  SettingsPatch,
} from '../../core/human-only.ts';
import type { PrinterProfile } from '@refab/client/api/types';
import type { Proposal } from '@refab/client/api/logbook';
import type { AgentChannel, RendererToAgentMessage, TransportMetadata } from '../../core/session.ts';
import { RefabA2uiSession } from '../../core/session.ts';
import type { DesignKit } from '../../core/design.ts';

export interface ApiCall {
  method: string;
  args: unknown[];
}

/** A printer that reported its bed, levelling and firmware, and nothing else known (no catalog picked). */
export function detectedProfile(printerId: string): PrinterProfile {
  const none = { value: null, source: null };
  return {
    printer_id: printerId,
    catalog_profile: null,
    values: {
      build_volume_mm: { value: { x: 235, y: 235, z: 250 }, source: 'detected' },
      nozzle_diameter_mm: none,
      nozzle_material: none,
      extruder: none,
      leveling: { value: 'mesh', source: 'detected' },
      mesh_saved: { value: true, source: 'detected' },
      heated_bed: { value: true, source: 'detected' },
      probe_offset_mm: none,
      max_nozzle_c: none,
      max_bed_c: none,
      max_speed_mm_s: { value: 450, source: 'detected' },
      max_accel_mm_s2: none,
      firmware: { value: 'Marlin 2.1.2', source: 'detected' },
    },
    temperature_caps: { nozzle_c: null, bed_c: null },
  };
}

export class RecordingHumanOnlyApi implements HumanOnlyApi {
  readonly calls: ApiCall[] = [];
  /** The profile `getPrinterProfile` answers. */
  profile: (printerId: string) => PrinterProfile = detectedProfile;
  /** Set to refuse `saveSettings` with the server's error (once, then cleared, when `saveErrorOnce`). */
  saveError?: Error;
  saveErrorOnce = false;
  /** The proposals `getProposal` answers, by ID. */
  proposals: Record<string, Proposal> = {};
  /** The settings `getCurrentSettings` answers. */
  current: CurrentSettingsView = { version: 3, resolved: {} };

  private record(method: string, ...args: unknown[]): void {
    this.calls.push({ method, args });
  }

  /** Calls that change something (everything but the get* reads). */
  get actions(): ApiCall[] {
    return this.calls.filter(c => !c.method.startsWith('get'));
  }

  async getApprovalRequest(id: string): Promise<ApprovalRequestView> {
    this.record('getApprovalRequest', id);
    return {
      id,
      status: 'pending',
      jobName: 'Bracket v2',
      printerName: 'Workshop Mk4',
      material: 'PETG',
      nozzleTempC: 240,
      bedTempC: 80,
      estimatedSeconds: 5400,
      requestedBy: 'Refab Assistant',
      bedClearRequired: true,
    };
  }
  async approveJob(id: string, options: { bedClearConfirmed: boolean }): Promise<void> {
    this.record('approveJob', id, options);
  }
  async denyJob(id: string): Promise<void> {
    this.record('denyJob', id);
  }
  async getJob(id: string): Promise<JobView> {
    this.record('getJob', id);
    return { id, name: 'Bracket v2', printerName: 'Workshop Mk4', state: 'printing' };
  }
  async cancelJob(id: string): Promise<void> {
    this.record('cancelJob', id);
  }
  async getPrinter(id: string): Promise<PrinterView> {
    this.record('getPrinter', id);
    return { id, name: 'Workshop Mk4' };
  }
  async stopPrinter(id: string): Promise<void> {
    this.record('stopPrinter', id);
  }
  async engageKillSwitch(): Promise<void> {
    this.record('engageKillSwitch');
  }
  async submitSecret(printerId: string, secret: SecretKind, value: string): Promise<void> {
    this.record('submitSecret', printerId, secret, value);
  }
  async getPrinterSettings(printerId: string): Promise<PrinterSettingsView> {
    this.record('getPrinterSettings', printerId);
    return {
      printerId,
      printerName: 'Workshop Mk4',
      approvalMode: 'always_ask',
      localAutoApproveAllowed: false,
      maxNozzleTempC: 260,
      maxBedTempC: 100,
    };
  }
  async getPrinterProfile(printerId: string): Promise<PrinterProfileView> {
    this.record('getPrinterProfile', printerId);
    return { printerId, printerName: 'Workshop Mk4', profile: this.profile(printerId) };
  }
  async saveSettings(printerId: string | undefined, patch: SettingsPatch): Promise<void> {
    this.record('saveSettings', printerId, patch);
    if (this.saveError) {
      const e = this.saveError;
      if (this.saveErrorOnce) this.saveError = undefined;
      throw e;
    }
    if (patch.section === 'proposal' && this.proposals[patch.proposalId]) this.proposals[patch.proposalId].state = 'saved';
  }
  async getProposal(proposalId: string): Promise<ProposalView> {
    this.record('getProposal', proposalId);
    const proposal = this.proposals[proposalId];
    if (!proposal) throw new Error('not found');
    return { proposal: structuredClone(proposal), printerName: proposal.scope === 'printer' ? 'Workshop Mk4' : undefined };
  }
  async getCurrentSettings(scope: 'printer' | 'install', printerId: string | undefined): Promise<CurrentSettingsView> {
    this.record('getCurrentSettings', scope, printerId);
    return structuredClone(this.current);
  }
  async dismissProposal(proposalId: string): Promise<void> {
    this.record('dismissProposal', proposalId);
    if (this.proposals[proposalId]) this.proposals[proposalId].state = 'dismissed';
  }
}

export class RecordingAgent implements AgentChannel {
  readonly sent: { message: RendererToAgentMessage; metadata?: TransportMetadata }[] = [];

  send(message: RendererToAgentMessage, metadata?: TransportMetadata): void {
    this.sent.push({ message: structuredClone(message), metadata });
  }

  get messages(): RendererToAgentMessage[] {
    return this.sent.map(s => s.message);
  }

  errors(): Record<string, unknown>[] {
    return this.messages.filter(m => 'error' in m).map(m => m.error as Record<string, unknown>);
  }

  actions(): Record<string, unknown>[] {
    return this.messages.filter(m => 'action' in m).map(m => m.action as Record<string, unknown>);
  }

  clear(): void {
    this.sent.length = 0;
  }
}

export interface TestSession {
  session: RefabA2uiSession;
  agent: RecordingAgent;
  api: RecordingHumanOnlyApi;
  openedUrls: string[];
}

export function createTestSession(now?: () => number, design?: DesignKit): TestSession {
  const agent = new RecordingAgent();
  const api = new RecordingHumanOnlyApi();
  const openedUrls: string[] = [];
  const session = new RefabA2uiSession({
    agent,
    humanOnlyApi: api,
    openUrl: url => openedUrls.push(url),
    locale: 'en-US',
    now,
    design,
  });
  return { session, agent, api, openedUrls };
}

/** Lets pending promises and microtasks settle. */
export async function settle(rounds = 5): Promise<void> {
  for (let i = 0; i < rounds; i++) {
    await new Promise(resolve => setImmediate(resolve));
  }
}
