// The frame's actions and their way from the chat (app-ui.md, "Parity with
// the chat", ADR-0029). Every control the frame draws is listed here: an
// action names its row in the spec's parity table (or the "Not from the
// chat" exception it is), and a control that only opens or closes a screen,
// or only fills the composer, says so. The test `frame_actions_all_have_a_chat_path`
// walks every frame screen and fails on a control this file does not
// classify, or on an action whose row the spec does not have.
//
// A control is named by its test ID. The human-only cards the frame places
// (local-cards.ts) are listed by component: the card is itself the chat's
// way to the action, since the Assistant places the same card.

/** One action the frame offers. */
export interface FrameAction {
  /** The "In the frame" cell of its row in app-ui.md's parity table. */
  row: string;
  /** The frame's own controls that perform it (test IDs). */
  controls: readonly RegExp[];
  /** The human-only cards the frame places for it. */
  cards: readonly string[];
}

export const FRAME_ACTIONS: readonly FrameAction[] = [
  { row: 'See printers, their status and jobs', controls: [], cards: [] },
  { row: "See a printer's running and queued jobs", controls: [], cards: [] },
  { row: "See a printer's profile and where each value came from", controls: [], cards: [] },
  // Add printer's `Is this right?` saves the form as prefilled (or the name after the form); everywhere else it is the card.
  { row: "Change a printer's profile", controls: [/^add-printer:(looks-right|done)$/], cards: ['SettingsCard'] },
  // The printer page's Rename sheet (G-01): the name and its `Save`.
  { row: 'Rename a printer', controls: [/^printer:[^:]+:rename:(name|save)$/], cards: [] },
  { row: 'Approve or deny a print', controls: [], cards: ['ApprovalCard'] },
  { row: 'Cancel a job', controls: [], cards: ['CancelJobButton'] },
  { row: 'Stop a printer', controls: [/^header:stop$/, /^stop:[^:]+$/], cards: [] },
  { row: 'Kill switch', controls: [/^kill-switch$/], cards: [] },
  {
    row: 'Pause, resume, heat, home',
    controls: [/^pause:[^:]+$/, /^resume:[^:]+$/, /^home:[^:]+$/, /^controls:[^:]+:(bed|nozzle):(input|set|off)$/],
    cards: [],
  },
  { row: 'Find and add a USB printer', controls: [/^add-printer:(scan|port:.+|name)$/], cards: [] },
  { row: 'Approval mode, safety limits', controls: [], cards: ['SettingsCard'] },
  { row: "A network printer's access code", controls: [], cards: ['SecureInput'] },
  { row: 'See projects: files, photos, renders, versions, notes, print jobs', controls: [], cards: [] },
  { row: 'Add a note to a project', controls: [/^project:[^:]+:note:(input|add)$/], cards: [] },
  // The project page's Rename, Archive, Export, Delete and each note's Edit and Delete are ProjectCard's (P1-17).
  { row: 'Edit or delete a note; rename, archive, export or delete a project', controls: [], cards: ['ProjectCard'] },
  // Settings' scan tier: the pin and Detect again are ComputeTierCard's (P1-17).
  { row: 'Pin a lower scan tier, detect again', controls: [], cards: ['ComputeTierCard'] },
  { row: "See a printer's logbook, its questions and reminders", controls: [], cards: [] },
  { row: 'Log a change', controls: [/^log-change:(kind:[a-z_]+|text|earlier|when:[a-z0-9]+|save)$/], cards: [] },
  { row: 'Answer a `Did you…?` question', controls: [/^(printer:[^:]+:log|logbook:[^:]+):[^:]+:(yes|no)$/], cards: [] },
  {
    row: 'Undo a change the Assistant made',
    controls: [/^(printer:[^:]+:log|logbook:[^:]+):[^:]+:undo:\d+$/, /^printer:[^:]+:profile:[^:]+:undo:\d+$/],
    cards: [],
  },
  { row: 'Confirm a value the Assistant set', controls: [/^printer:[^:]+:profile:confirm$/], cards: [] },
  { row: 'Save or dismiss a suggested change', controls: [], cards: ['SettingsCard'] },
  // Settings → Assistant (ADR-0038). Its one `Save` saves whatever the person changed
  // on the screen; it is listed under the provider's row, the change it exists for.
  { row: 'Choose the model provider (Anthropic, OpenAI-compatible, Off)', controls: [/^assistant:provider:(anthropic|openai_compatible|none)$/, /^assistant:save$/], cards: [] },
  { row: 'Set the address (OpenAI-compatible)', controls: [/^assistant:address$/], cards: [] },
  { row: 'Set the model, or pick one the address lists', controls: [/^assistant:model$/, /^assistant:model:choose$/, /^assistant:model:pick:\d+$/], cards: [] },
  { row: 'Set the monthly limit and how long the chat is kept', controls: [/^assistant:(cap|retention)$/], cards: [] },
  { row: 'Check connection', controls: [/^assistant:check$/], cards: [] },
  { row: "See this month's usage and whether it is estimated", controls: [], cards: [] },
];

/** Actions that are not from the chat, each named in the spec's "Not from the chat" line. */
export const NOT_FROM_CHAT: readonly { named: string; controls: readonly RegExp[] }[] = [
  { named: 'releasing the kill switch', controls: [/^kill-switch:release$/] },
  { named: 'the licence notices', controls: [/^settings:licences$/, /^notices:show-packages$/] },
  // W-10 (ADR-0059): no agent changes or proposes it.
  { named: 'the agent access level', controls: [/^settings:agent-access:(limited|full)$/] },
  { named: 'editing or deleting a logbook entry a person or detection wrote', controls: [/^log-entry:(kind:[a-z_]+|text|save|delete)$/] },
  // Entering, replacing or removing a key: only the secure field of Settings → Assistant.
  { named: 'either model API key', controls: [/^assistant:key:(enter|control|save|remove)$/] },
];

/** Controls that only open or close a screen or a sheet: no action of their own. */
export const NAVIGATION: readonly RegExp[] = [
  /^menu:open$/,
  /^back$/,
  /^chip:.+$/,
  /^header:kill-switch-on$/,
  /^menu:(printers|jobs|projects|settings)$/,
  /^projects:prj_[^:]+$/,
  /^printers:[^:]+$/,
  /^printer:[^:]+:settings$/,
  /^printer:[^:]+:profile:change$/,
  // The name opens Rename; Cancel and the scrim close it.
  /^printer:[^:]+:rename(:(cancel|scrim))?$/,
  /^approval-pin:more$/,
  /^stop:scrim$/,
  /^add-printer:(back|help|change)$/,
  // The chat's ways to Settings → Assistant, and Settings' own row to it.
  /^degraded:(enter-key|settings)$/,
  /^assistant-off:settings$/,
  /^settings:assistant$/,
  // Settings → Assistant's `Advanced` disclosure only shows more of the screen (W-11).
  /^assistant:advanced$/,
  // The privacy policy opens in the browser (M4-01).
  /^settings:privacy$/,
  /^assistant:reload$/,
  // The logbook: `Log a change` and `See all` open a sheet or a screen; its filters and `Show more` only change what it lists.
  /^printer:[^:]+:log:(add|see-all)$/,
  /^logbook:[^:]+:(filter:(source|kind):[a-z_]+|more)$/,
  /^(log-change|log-entry):scrim$/,
  /^printer:[^:]+:proposal:[^:]+$/,
];

/** Controls that only put text in the composer; the person sends it. */
export const COMPOSER_ONLY: readonly RegExp[] = [/^printer:[^:]+:ask$/, /^project:[^:]+:ask$/, /^suggestion:[^:]+$/];

/** The conversation itself (the chat, its cards and the in-app events): not the frame. */
export const CONVERSATION: readonly RegExp[] = [/^chat:/, /^event:/, /^bed-clear:/];

export type Classified =
  | { kind: 'action'; row: string }
  | { kind: 'not_from_chat'; named: string }
  | { kind: 'navigation' | 'composer' | 'conversation' }
  | { kind: 'unlisted' };

/** What a frame control with this test ID is. */
export function classifyControl(testID: string): Classified {
  const hit = (list: readonly RegExp[]): boolean => list.some(re => re.test(testID));
  const action = FRAME_ACTIONS.find(a => hit(a.controls));
  if (action) return { kind: 'action', row: action.row };
  const exception = NOT_FROM_CHAT.find(e => hit(e.controls));
  if (exception) return { kind: 'not_from_chat', named: exception.named };
  if (hit(NAVIGATION)) return { kind: 'navigation' };
  if (hit(COMPOSER_ONLY)) return { kind: 'composer' };
  if (hit(CONVERSATION)) return { kind: 'conversation' };
  return { kind: 'unlisted' };
}
