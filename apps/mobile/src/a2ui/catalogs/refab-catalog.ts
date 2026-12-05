// The Refab A2UI v1.0 catalog (ADR-0022): the cards the Refab Assistant may
// place in the chat beside the A2UI basic catalog.
//
// Two kinds of component:
// - Agent cards (PrinterPicker, SliceSummary, PrintProgress, DesignPreview).
//   The agent fills them; their actions are A2UI `event` actions that go back
//   to the agent as ordinary answers. DesignPreview takes IDs only and has no
//   action: it shows what the API says (app-socket.md, "Cards").
// - Human-only cards (ApprovalCard, CancelJobButton, StopPrinterButton,
//   KillSwitch, SecureInput, SettingsCard, CaptureCard, ApproveDesignButton,
//   ComputeTierCard, ProjectCard, ProjectImportCard, BedClearCard).
//   SettingsCard's `proposal` section shows a change an agent proposed
//   (ADR-0037), read from the API by its proposal ID; its `assistant`
//   section is Settings → Assistant in a card (ADR-0038), with no ID.
//   The agent may only place them by
//   referring to an ID. The renderer fetches everything they show from the
//   Refab API by that ID, and their buttons run the human-only functions
//   below, which are `rendererOnly` and need user activation. A tap calls the
//   HTTP API with the user's session and never reaches the agent.
//
// The document follows catalog_definition.json (checked by
// tests/catalogs.test.ts). Component schemas stay open, as A2UI's conventions
// ask: the agent_to_renderer envelope rejects undeclared properties.

import { MACHINE_PROFILES as SHARED_MACHINE_PROFILES } from '@refab/client/status/catalog';
import type { CatalogProfile } from '@refab/client/status/profile';

export const REFAB_CATALOG_ID = 'https://refab.ai/a2ui/catalogs/refab/v1/catalog.json';

/**
 * The catalog of printer profiles (printers-api.md, "Printer profile", "The
 * catalog", the source of truth for these values). The catalog lives in the
 * app: the profile form (the SettingsCard's `machine_profile` section, also
 * Add printer's `Is this right?`) prefills from the profile a printer
 * matches, and saving records the pick as `machine.catalog_profile`. Its
 * values fill the effective profile only where neither the person nor the
 * printer gives one, and never set a cap until the person saves them as
 * theirs. One table, shared with the Windows window (G-01):
 * `packages/client`'s `status/catalog.ts`.
 */
export const MACHINE_PROFILES: readonly CatalogProfile[] = SHARED_MACHINE_PROFILES;

export type MachineProfile = CatalogProfile;

/** The SettingsCard's sections (app-socket.md, "Cards"; `proposal` from M1-27, `assistant` from M1-32). */
export const SETTINGS_SECTIONS = ['approval_mode', 'safety_limits', 'machine_profile', 'proposal', 'assistant'] as const;

const ENTITY_ID = {
  type: 'string',
  pattern: '^[A-Za-z0-9][A-Za-z0-9_.:-]{0,127}$',
};

function humanOnlyComponent(
  name: string,
  description: string,
  idProps: Record<string, Record<string, unknown>>,
  optional: readonly string[] = [],
): Record<string, unknown> {
  return {
    type: 'object',
    description: `${description} Human-only: placed by ID only; the app shows values it fetches from the Refab API and its taps go to the API, never to the agent.`,
    properties: {
      component: { const: name },
      ...idProps,
    },
    required: ['component', ...Object.keys(idProps).filter(k => !optional.includes(k))],
  };
}

function humanOnlyFunction(
  name: string,
  description: string,
  args: Record<string, Record<string, unknown>>,
  optional: readonly string[] = [],
): Record<string, unknown> {
  const argNames = Object.keys(args).filter(k => !optional.includes(k));
  return {
    type: 'object',
    description: `${description} Human-only: runs only from a tap on its own card, never from an agent message.`,
    returnType: 'void',
    allowedCallers: 'rendererOnly',
    requiresUserActivation: true,
    properties: {
      '@call': { const: name },
      args: {
        type: 'object',
        properties: args,
        required: argNames,
        additionalProperties: false,
      },
    },
    required: ['@call', 'args'],
  };
}

const components: Record<string, Record<string, unknown>> = {
  PrinterPicker: {
    type: 'object',
    description:
      'Agent card: lets the user pick one printer. Selecting a printer writes its printerId to `value` and then dispatches `action`, whose context should read `value`.',
    properties: {
      component: { const: 'PrinterPicker' },
      label: { $ref: 'common_types.json#/$defs/DynamicString', description: 'Heading shown above the list.' },
      printers: {
        type: 'array',
        minItems: 1,
        maxItems: 50,
        description: 'The printers to choose from.',
        items: {
          type: 'object',
          properties: {
            printerId: { ...ENTITY_ID, description: 'Refab printer ID.' },
            name: { $ref: 'common_types.json#/$defs/DynamicString' },
            status: { $ref: 'common_types.json#/$defs/DynamicString' },
            detail: { $ref: 'common_types.json#/$defs/DynamicString' },
          },
          required: ['printerId', 'name'],
          additionalProperties: false,
        },
      },
      value: {
        $ref: 'common_types.json#/$defs/DynamicString',
        description: 'The selected printerId. Bind it to a data model path to receive the selection.',
      },
      action: { $ref: 'common_types.json#/$defs/Action' },
    },
    required: ['component', 'printers', 'value', 'action'],
  },
  SliceSummary: {
    type: 'object',
    description: 'Agent card: the result of slicing a model (time, filament, cost) with an optional button that answers the agent.',
    properties: {
      component: { const: 'SliceSummary' },
      title: { $ref: 'common_types.json#/$defs/DynamicString' },
      printerName: { $ref: 'common_types.json#/$defs/DynamicString' },
      material: { $ref: 'common_types.json#/$defs/DynamicString' },
      printTimeSeconds: { $ref: 'common_types.json#/$defs/DynamicNumber' },
      filamentGrams: { $ref: 'common_types.json#/$defs/DynamicNumber' },
      cost: { $ref: 'common_types.json#/$defs/DynamicString', description: 'Already formatted, e.g. "€0.42".' },
      actionLabel: { $ref: 'common_types.json#/$defs/DynamicString' },
      action: { $ref: 'common_types.json#/$defs/Action' },
    },
    required: ['component', 'title', 'printTimeSeconds', 'filamentGrams'],
  },
  PrintProgress: {
    type: 'object',
    description:
      'Agent card: progress of a print job. The app pins a human-only Cancel button for `jobId` to it; the agent cannot remove or relabel that button.',
    properties: {
      component: { const: 'PrintProgress' },
      jobId: { ...ENTITY_ID, description: 'Refab job ID; also the job the pinned Cancel button cancels.' },
      title: { $ref: 'common_types.json#/$defs/DynamicString' },
      progress: { $ref: 'common_types.json#/$defs/DynamicNumber', description: 'Fraction done, 0 to 1.' },
      status: { $ref: 'common_types.json#/$defs/DynamicString' },
      remainingSeconds: { $ref: 'common_types.json#/$defs/DynamicNumber' },
    },
    required: ['component', 'jobId', 'title', 'progress'],
  },
  ApprovalCard: humanOnlyComponent('ApprovalCard', 'Approve or deny a print start (with bed-clear confirmation when the printer requires it).', {
    approvalRequestId: { ...ENTITY_ID, description: 'Refab approval request ID.' },
  }),
  BedClearCard: humanOnlyComponent('BedClearCard', 'Confirm the bed is clear for an approved job that waits for it, and start it (G-09).', {
    jobId: { ...ENTITY_ID, description: 'Refab job ID of the job waiting for bed-clear.' },
  }),
  CancelJobButton: humanOnlyComponent('CancelJobButton', 'Cancel a print job.', {
    jobId: { ...ENTITY_ID, description: 'Refab job ID.' },
  }),
  StopPrinterButton: humanOnlyComponent('StopPrinterButton', 'Emergency stop of one printer.', {
    printerId: { ...ENTITY_ID, description: 'Refab printer ID.' },
  }),
  KillSwitch: humanOnlyComponent('KillSwitch', 'The account kill switch: cancels running jobs, holds the queue, turns auto-approve off and suspends agent grants.', {}),
  SecureInput: humanOnlyComponent('SecureInput', 'Masked input for a printer secret. The value goes to the API only; it never enters the data model or the chat.', {
    printerId: { ...ENTITY_ID, description: 'Refab printer ID.' },
    secret: { type: 'string', enum: ['access_code'], description: 'Which secret to enter.' },
  }),
  DesignPreview: {
    type: 'object',
    description:
      'Agent card: a design in 3D with its key dimensions, bounding box, target printer, pieces and renders, all read from the Refab API by ID. Takes only its IDs. The app pins the human-only Approve for printing button to it when the version may be approved.',
    properties: {
      component: { const: 'DesignPreview' },
      designId: { ...ENTITY_ID, description: 'Refab design ID.' },
      designVersionId: { ...ENTITY_ID, description: 'Refab design version ID; without it, the scan or uploaded model.' },
    },
    required: ['component', 'designId'],
  },
  CaptureCard: humanOnlyComponent('CaptureCard', 'Guided photos of an object on the printed scale card, sent to the PC.', {
    designId: { ...ENTITY_ID, description: 'Refab design ID.' },
  }),
  ApproveDesignButton: humanOnlyComponent(
    'ApproveDesignButton',
    'Approve a built design version for printing (each print still needs its own approval).',
    { designVersionId: { ...ENTITY_ID, description: 'Refab design version ID.' } },
  ),
  ComputeTierCard: humanOnlyComponent(
    'ComputeTierCard',
    "The PC's scan tier: what its graphics allow, the GPU, the scan engine, and the person's pin of a lower tier, with Detect again.",
    {},
  ),
  ProjectCard: humanOnlyComponent(
    'ProjectCard',
    "A saved project: its designs, versions, files, print jobs and notes, with the person's own Rename, Archive, Export, Delete and note Edit and Delete.",
    { projectId: { ...ENTITY_ID, description: 'Refab project ID.' } },
  ),
  ProjectImportCard: humanOnlyComponent('ProjectImportCard', "An uploaded .refab file's name and size, with Import as a new project.", {
    fileId: { ...ENTITY_ID, description: 'Refab file ID of the uploaded .refab.' },
  }),
  SettingsCard: humanOnlyComponent(
    'SettingsCard',
    "A printer's settings section: approval mode, safety limits, or its profile (machine_profile: build volume, nozzle, levelling, extruder, hottest temperatures, prefilled from the printer and the catalog); a change an agent proposed (proposal: each value now and proposed, and the agent's reason), which only the person's Save applies; or the Assistant's own settings (assistant: provider, address, model, limits, whether each key is set, Check connection), with no ID.",
    {
      printerId: { ...ENTITY_ID, description: "Refab printer ID. Required for a printer's sections; a proposal for a printer names it, one for the install does not; the assistant section takes none." },
      section: { type: 'string', enum: SETTINGS_SECTIONS, description: 'Which settings section to show.' },
      proposalId: { ...ENTITY_ID, description: 'Refab proposal ID (spr_…), for the proposal section only.' },
    },
    ['printerId', 'proposalId'],
  ),
};

const functions: Record<string, Record<string, unknown>> = {
  approveJob: humanOnlyFunction('approveJob', 'Approves a print start.', {
    approvalRequestId: ENTITY_ID,
    bedClearConfirmed: { type: 'boolean' },
  }),
  denyJob: humanOnlyFunction('denyJob', 'Denies a print start.', { approvalRequestId: ENTITY_ID }),
  confirmBedClear: humanOnlyFunction('confirmBedClear', "Confirms the bed is clear for a job waiting for it, so it starts. Only the person's tick and press.", {
    jobId: ENTITY_ID,
  }),
  cancelJob: humanOnlyFunction('cancelJob', 'Cancels a print job.', { jobId: ENTITY_ID }),
  stopPrinter: humanOnlyFunction('stopPrinter', 'Emergency-stops a printer.', { printerId: ENTITY_ID }),
  engageKillSwitch: humanOnlyFunction('engageKillSwitch', 'Engages the account kill switch.', {}),
  submitSecret: humanOnlyFunction('submitSecret', 'Stores a printer secret typed into a SecureInput card. The value is never an argument.', {
    printerId: ENTITY_ID,
    secret: { type: 'string', enum: ['access_code'] },
  }),
  saveSettings: humanOnlyFunction(
    'saveSettings',
    'Saves a SettingsCard section; for a proposal, the values on screen as one change by the person.',
    {
      printerId: ENTITY_ID,
      section: { type: 'string', enum: SETTINGS_SECTIONS },
      proposalId: ENTITY_ID,
    },
    ['printerId', 'proposalId'],
  ),
  dismissProposal: humanOnlyFunction('dismissProposal', "Not now on a proposed change: it is closed and nothing changes.", { proposalId: ENTITY_ID }),
  checkAssistantConnection: humanOnlyFunction(
    'checkAssistantConnection',
    "Check connection: a short test request to the Assistant's saved provider, address and model.",
    {},
  ),
  openScaleCard: humanOnlyFunction('openScaleCard', "Opens the scale card's PDF in the phone's print sheet.", {
    paper: { type: 'string', enum: ['a4', 'letter'] },
  }),
  uploadPhoto: humanOnlyFunction('uploadPhoto', "Takes a photo with the capture card's camera and sends it to the PC. The photo is never an argument.", {
    designId: ENTITY_ID,
  }),
  removePhoto: humanOnlyFunction('removePhoto', 'Removes one photo of a capture.', { designId: ENTITY_ID, fileId: ENTITY_ID }),
  finishCapture: humanOnlyFunction('finishCapture', 'Finishes a capture with the check bar as measured.', {
    designId: ENTITY_ID,
    scaleBarMm: { type: 'number', minimum: 90, maximum: 110 },
  }),
  approveDesign: humanOnlyFunction('approveDesign', 'Approves a design version for printing.', { designVersionId: ENTITY_ID }),
  setComputePin: humanOnlyFunction('setComputePin', 'Pins a lower scan tier as a ceiling, or removes the pin.', {
    tier: { enum: ['other_gpu', 'cpu', null] },
  }),
  detectCompute: humanOnlyFunction('detectCompute', "Asks the PC to look at its graphics again.", {}),
  renameProject: humanOnlyFunction('renameProject', 'Renames a project to the name typed in its card. The name is never an argument.', { projectId: ENTITY_ID }),
  archiveProject: humanOnlyFunction('archiveProject', 'Archives a project, or brings an archived one back.', {
    projectId: ENTITY_ID,
    archived: { type: 'boolean' },
  }),
  exportProject: humanOnlyFunction('exportProject', "Downloads a project's .refab file to the phone and opens the share sheet.", { projectId: ENTITY_ID }),
  deleteProject: humanOnlyFunction('deleteProject', 'Deletes a project, after its card asked.', { projectId: ENTITY_ID }),
  editProjectNote: humanOnlyFunction('editProjectNote', "Saves a note's text as typed in the card. The text is never an argument.", {
    projectId: ENTITY_ID,
    noteId: ENTITY_ID,
  }),
  deleteProjectNote: humanOnlyFunction('deleteProjectNote', 'Deletes a note, after its card asked.', { projectId: ENTITY_ID, noteId: ENTITY_ID }),
  importProject: humanOnlyFunction('importProject', 'Imports an uploaded .refab file as a new project.', { fileId: ENTITY_ID }),
};

export const REFAB_CATALOG_DOCUMENT: Record<string, unknown> = {
  $schema: 'https://json-schema.org/draft/2020-12/schema',
  $id: REFAB_CATALOG_ID,
  protocolVersion: '1.0',
  title: 'Refab Catalog',
  description: 'Refab printer cards for the Refab Assistant chat.',
  catalogId: REFAB_CATALOG_ID,
  instructions: [
    'Use the agent cards to show results and ask the user to choose: PrinterPicker to pick a printer, SliceSummary after slicing, PrintProgress while a job prints, DesignPreview (IDs only) to show a design.',
    'Human-only cards (ApprovalCard, BedClearCard, CancelJobButton, StopPrinterButton, KillSwitch, SecureInput, SettingsCard, CaptureCard, ApproveDesignButton, ComputeTierCard, ProjectCard, ProjectImportCard) take only the IDs their schema lists. Place them when the user must decide, type a secret, take photos or change a project; the app fills them from the Refab API and you will learn only the outcome.',
    `Never reference the human-only functions (${Object.keys(functions).join(', ')}): the renderer rejects any message that does.`,
  ].join('\n\n'),
  components,
  functions,
  $defs: {
    anyComponent: {
      oneOf: Object.keys(components).map(name => ({ $ref: `#/components/${name}` })),
      discriminator: { propertyName: 'component' },
    },
    anyFunction: {
      oneOf: Object.keys(functions).map(name => ({ $ref: `#/functions/${name}` })),
    },
  },
};

/** Components the agent may only place by ID. */
export const HUMAN_ONLY_COMPONENTS: ReadonlyMap<string, readonly string[]> = new Map([
  ['ApprovalCard', ['approvalRequestId']],
  ['CancelJobButton', ['jobId']],
  ['StopPrinterButton', ['printerId']],
  ['KillSwitch', []],
  ['SecureInput', ['printerId', 'secret']],
  // printerId for a printer's section, and for a proposal on a printer's layer; proposalId for a proposal; none for `assistant`.
  ['SettingsCard', ['printerId', 'section', 'proposalId']],
  ['CaptureCard', ['designId']],
  ['ApproveDesignButton', ['designVersionId']],
  ['ComputeTierCard', []],
  ['ProjectCard', ['projectId']],
  ['ProjectImportCard', ['fileId']],
  ['BedClearCard', ['jobId']],
]);

/**
 * Agent cards that, like the human-only ones, take only their ID properties
 * (plain strings): the app reads everything they show from the API.
 */
export const ID_ONLY_AGENT_COMPONENTS: ReadonlyMap<string, readonly string[]> = new Map([['DesignPreview', ['designId', 'designVersionId']]]);

/** Functions that only a person's tap on a human-only card may run. */
export const HUMAN_ONLY_FUNCTIONS: ReadonlySet<string> = new Set(Object.keys(functions));

/** The Refab agent cards. */
export const AGENT_CARD_COMPONENTS: ReadonlySet<string> = new Set(['PrinterPicker', 'SliceSummary', 'PrintProgress', 'DesignPreview']);
