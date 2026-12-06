// Views for the Refab catalog.
//
// Agent cards (PrinterPicker, SliceSummary, PrintProgress) show what the
// agent sent and answer it with A2UI `action` events.
//
// Human-only cards (ApprovalCard, BedClearCard, CancelJobButton,
// StopPrinterButton, KillSwitch, SecureInput, SettingsCard) take only IDs
// from the agent. They
// fetch what they show from the Refab API, and their buttons run through
// HumanOnlyGate with an activation made from the tap itself. They never
// dispatch anything to the agent. These are working defaults; the app (M1-11)
// can register its own designs for the same types through `views`, and must
// keep the same rules.

import { useContext, useEffect, useState } from 'react';
import type { ComponentNode } from '@a2ui/web_core';
import {
  catalogHints,
  chooseCatalog,
  editField,
  EXTRUDER_WORDS,
  isEmptyChange,
  isVersionConflict,
  LEVELING_WORDS,
  prefillProfileForm,
  PROFILE_CHANGED_WORDS,
  profileChange,
  SOURCE_WORDS,
} from '@refab/client/status/profile';
import type { FormField, FormValues, ProfileForm, ProfileSource } from '@refab/client/status/profile';
import { SAFETY_LIMITS_NOTE } from '@refab/client/status/profile';
import {
  keyWords,
  PROPOSAL_OUTCOME_WORDS,
  proposalByWords,
  proposalReasonWords,
  resolvedAt,
  turnsOnAutoApprove,
  valueWords,
} from '@refab/client/status/logbook';
import type { ProposalItem, ProposalState } from '@refab/client/api/logbook';
import { limitsChange, limitsForm } from '@refab/client/api/auto-approve';
import { stateText } from '@refab/client/status/frame';
import type { LimitsForm } from '@refab/client/api/auto-approve';
import { assistantValues, isAssistantProposal, PROVIDER_CHOICES } from '@refab/client/assistant/settings';
import type { AssistantCheck } from '@refab/client/assistant/settings';
import type { Extruder, Leveling } from '@refab/client/api/types';
import { MACHINE_PROFILES } from '../catalogs/refab-catalog.ts';
import { invokeNodeAction } from '../core/actions.ts';
import { userActivationFromPress } from '../core/human-only.ts';
import type {
  ApprovalMode,
  ApprovalRequestView,
  AssistantSaved,
  HumanOnlyApi,
  HumanOnlyCalls,
  HumanOnlyFunctionName,
  JobView,
  PressEventLike,
  PrinterProfileView,
  PrinterSettingsView,
  PrinterView,
  ProposalView,
  SecretKind,
  SettingsSection,
} from '../core/human-only.ts';
import { asNumber, asString, AWAY_BED_CLEAR_TEXT, AwayFromHomeContext, controlProps, h, hostProps, layoutProps, testIdOf, unwrap, useKit, writable } from './kit.ts';
import { pressable, RADIUS, useTheme } from '../../theme/index.ts';
import type { ViewComponent, ViewProps } from './kit.ts';
import { AssistantSettingsView, CheckLine, errorCodeOf } from './assistant-views.ts';

/**
 * The cards' shapes, from the app's one theme (app-ui.md, "Design"): no colour
 * is written here. Outside the app the theme is the light one.
 */
export function useCardStyles() {
  const { styles: s } = useTheme();
  return {
    card: s.card,
    title: s.strong,
    detail: s.secondary,
    error: s.error,
    text: s.body,
    label: s.label,
    row: { ...s.inline, flexWrap: 'wrap' },
    option: s.option,
    optionOn: s.optionOn,
    primary: s.compactPrimary,
    secondary: s.outlined,
    danger: s.compactDanger,
    primaryText: s.primaryText,
    secondaryText: s.secondaryText,
    dangerText: s.dangerText,
    track: s.track,
    fill: s.fill,
    input: s.input,
    box: s.box,
    boxOn: s.boxOn,
    iconButton: s.iconButton,
  };
}

function noop(): void {}

export function formatDuration(seconds: number | undefined): string | undefined {
  if (seconds === undefined || !Number.isFinite(seconds) || seconds < 0) return undefined;
  const total = Math.round(seconds / 60);
  const hours = Math.floor(total / 60);
  const minutes = total % 60;
  return hours > 0 ? `${hours} h ${minutes} min` : `${minutes} min`;
}

// ---------------------------------------------------------------------------
// Agent cards

interface PrinterOption {
  printerId?: unknown;
  name?: unknown;
  status?: unknown;
  detail?: unknown;
}

const PrinterPickerView: ViewComponent = ({ node, props }: ViewProps) => {
  const { primitives: P } = useKit();
  const styles = useCardStyles();
  const binding = writable<string>(props.value);
  const selected = asString(props.value);
  const label = asString(props.label);
  const printers = (Array.isArray(props.printers) ? (props.printers as PrinterOption[]) : []).map(p => ({
    printerId: asString(p.printerId) ?? '',
    name: asString(p.name) ?? '',
    status: asString(p.status),
    detail: asString(p.detail),
  }));
  const pick = (printerId: string): void => {
    binding?.set(printerId);
    void invokeNodeAction(node, 'action', { userActivation: true }).catch(noop);
  };
  return h(
    P.View as never,
    hostProps(node, props, { style: styles.card }),
    label ? h(P.Text as never, { style: styles.title, role: 'header' }, label) : null,
    h(
      P.View as never,
      { ...controlProps(node, props, { role: 'radiogroup', label }), style: { gap: 6 } },
      printers.map(p => {
        const on = p.printerId === selected;
        return h(
          P.Pressable as never,
          {
            key: p.printerId,
            testID: `${testIdOf(node)}:printer:${p.printerId}`,
            role: 'radio',
            accessibilityLabel: [p.name, p.status].filter(Boolean).join(', '),
            accessibilityState: { checked: on },
            style: pressable(on ? styles.optionOn : styles.option),
            onPress: () => pick(p.printerId),
          },
          h(P.Text as never, { style: styles.title }, p.name),
          p.status || p.detail
            ? h(P.Text as never, { style: styles.detail }, [p.status, p.detail].filter(Boolean).join(' · '))
            : null,
        );
      }),
    ),
  );
};

const SliceSummaryView: ViewComponent = ({ node, props }: ViewProps) => {
  const { primitives: P } = useKit();
  const styles = useCardStyles();
  const lines = [
    asString(props.printerName),
    asString(props.material),
    formatDuration(asNumber(props.printTimeSeconds)),
    asNumber(props.filamentGrams) !== undefined ? `${Math.round((asNumber(props.filamentGrams) ?? 0) * 10) / 10} g filament` : undefined,
    asString(props.cost),
  ].filter((l): l is string => !!l);
  const actionLabel = asString(props.actionLabel);
  const hasAction = props.action !== undefined && props.action !== null;
  return h(
    P.View as never,
    hostProps(node, props, { style: styles.card }),
    h(P.Text as never, { style: styles.title, role: 'header' }, asString(props.title) ?? ''),
    lines.map((line, i) => h(P.Text as never, { key: i, style: styles.detail }, line)),
    hasAction
      ? h(
          P.Pressable as never,
          {
            testID: `${testIdOf(node)}:action`,
            role: 'button',
            style: pressable(styles.primary),
            onPress: () => void invokeNodeAction(node, 'action', { userActivation: true }).catch(noop),
          },
          h(P.Text as never, { style: styles.primaryText }, actionLabel ?? 'Continue'),
        )
      : null,
  );
};

const PrintProgressView: ViewComponent = ({ node, props }: ViewProps) => {
  const { primitives: P } = useKit();
  const styles = useCardStyles();
  const raw = asNumber(props.progress) ?? 0;
  const progress = Math.max(0, Math.min(1, raw));
  const percent = Math.round(progress * 100);
  const jobId = asString(unwrap(props.jobId));
  const remaining = formatDuration(asNumber(props.remainingSeconds));
  return h(
    P.View as never,
    hostProps(node, props, { style: styles.card }),
    h(P.Text as never, { style: styles.title, role: 'header' }, asString(props.title) ?? ''),
    h(
      P.View as never,
      {
        testID: `${testIdOf(node)}:bar`,
        role: 'progressbar',
        accessibilityLabel: 'Print progress',
        accessibilityValue: { min: 0, max: 100, now: percent },
        style: styles.track,
      },
      h(P.View as never, { style: { ...styles.fill, width: `${percent}%` } }),
    ),
    h(
      P.Text as never,
      { style: styles.detail, accessibilityLiveRegion: 'polite' },
      [`${percent}%`, asString(props.status), remaining ? `${remaining} left` : undefined].filter(Boolean).join(' · '),
    ),
    // Pinned by the app, not the agent: Cancel is always there for the job.
    jobId ? h(CancelJobControl, { jobId, testID: `${testIdOf(node)}:cancel` }) : null,
  );
};

// ---------------------------------------------------------------------------
// Human-only cards

interface Loaded<T> {
  data?: T;
  error?: string;
  reload: () => void;
}

/** Loads what a human-only card shows from the Refab API. */
function useApiData<T>(load: ((api: HumanOnlyApi) => Promise<T>) | undefined, key: string): Loaded<T> {
  const { humanOnly } = useKit();
  const [state, setState] = useState<{ data?: T; error?: string }>({});
  const [round, setRound] = useState(0);
  useEffect(() => {
    if (!humanOnly || !load) return undefined;
    let live = true;
    load(humanOnly.api).then(
      data => live && setState({ data }),
      () => live && setState({ error: 'Could not load this from Refab.' }),
    );
    return () => {
      live = false;
    };
  }, [humanOnly, key, round]);
  return { ...state, reload: () => setRound(r => r + 1) };
}

type RunState = { phase: 'idle' } | { phase: 'busy' } | { phase: 'done'; message: string } | { phase: 'failed'; message: string };

/**
 * Runs a human-only function from a tap. The activation is made from the
 * press event, synchronously, inside the handler.
 */
function useHumanOnlyRun(): {
  state: RunState;
  run: <N extends HumanOnlyFunctionName>(event: PressEventLike, name: N, args: HumanOnlyCalls[N], done: string, after?: () => void, serverWords?: boolean) => void;
} {
  const { humanOnly } = useKit();
  const [state, setState] = useState<RunState>({ phase: 'idle' });
  const run = <N extends HumanOnlyFunctionName>(
    event: PressEventLike,
    name: N,
    args: HumanOnlyCalls[N],
    done: string,
    after?: () => void,
    serverWords?: boolean,
  ): void => {
    if (!humanOnly || state.phase === 'busy') return;
    let activation;
    try {
      activation = userActivationFromPress(event);
    } catch {
      setState({ phase: 'failed', message: 'Tap the button to do this.' });
      return;
    }
    setState({ phase: 'busy' });
    humanOnly.run(name, args, activation).then(
      () => {
        setState({ phase: 'done', message: done });
        after?.();
      },
      (e: unknown) =>
        setState({
          phase: 'failed',
          // A refused settings change says why, in the server's words (they never hold a secret).
          message: serverWords && e instanceof Error && typeof (e as { code?: unknown }).code === 'string' && e.message ? e.message : 'That did not go through. Try again.',
        }),
    );
  };
  return { state, run };
}

export function Unavailable({ node, props, what }: { node: ComponentNode; props: Record<string, unknown>; what: string }): unknown {
  const { primitives: P } = useKit();
  const styles = useCardStyles();
  return h(P.View as never, layoutProps(node, props, styles.card), h(P.Text as never, { style: styles.detail }, `${what} is not available here.`));
}

function Status({ state, error }: { state: RunState; error?: string }): unknown {
  const { primitives: P } = useKit();
  const styles = useCardStyles();
  const text = error ?? (state.phase === 'done' || state.phase === 'failed' ? state.message : undefined);
  if (!text) return null;
  return h(
    P.Text as never,
    { style: state.phase === 'failed' || error ? styles.error : styles.detail, accessibilityLiveRegion: 'polite' },
    text,
  );
}

export function ActionButton({
  testID,
  label,
  tone,
  disabled,
  onPress,
}: {
  testID: string;
  label: string;
  tone: 'primary' | 'secondary' | 'danger';
  disabled?: boolean;
  onPress: (event: PressEventLike) => void;
}): unknown {
  const { primitives: P } = useKit();
  const styles = useCardStyles();
  return h(
    P.Pressable as never,
    {
      testID,
      role: 'button',
      accessibilityLabel: label,
      accessibilityState: { disabled: !!disabled },
      disabled: !!disabled,
      style: pressable(styles[tone]),
      onPress,
    },
    h(P.Text as never, { style: tone === 'primary' ? styles.primaryText : tone === 'danger' ? styles.dangerText : styles.secondaryText }, label),
  );
}

function Toggle({ testID, label, checked, onChange }: { testID: string; label: string; checked: boolean; onChange: (v: boolean) => void }): unknown {
  const { primitives: P } = useKit();
  const styles = useCardStyles();
  return h(
    P.Pressable as never,
    { testID, role: 'checkbox', accessibilityLabel: label, accessibilityState: { checked }, style: pressable({ ...styles.row, minHeight: 44 }), onPress: () => onChange(!checked) },
    h(P.View as never, { style: checked ? styles.boxOn : styles.box }, checked ? h(P.Text as never, { accessible: false, style: { ...styles.primaryText, fontSize: 14, lineHeight: 16 } }, '✓') : null),
    h(P.Text as never, { accessible: false, style: { ...styles.text, flex: 1 } }, label),
  );
}

export function idProp(props: Record<string, unknown>, key: string): string | undefined {
  const v = unwrap(props[key]);
  return typeof v === 'string' && v.length > 0 ? v : undefined;
}

const ApprovalCardView: ViewComponent = ({ node, props }: ViewProps) => {
  const { primitives: P, humanOnly } = useKit();
  const styles = useCardStyles();
  const { color } = useTheme();
  const id = idProp(props, 'approvalRequestId');
  const request = useApiData<ApprovalRequestView>(id ? api => api.getApprovalRequest(id) : undefined, id ?? '');
  const { state, run } = useHumanOnlyRun();
  const [bedClear, setBedClear] = useState(false);
  const away = useContext(AwayFromHomeContext);
  if (!humanOnly || !id) return h(Unavailable, { node, props, what: 'Approval' });
  const r = request.data;
  const base = testIdOf(node);
  const pending = r?.status === 'pending' && state.phase !== 'done';
  return h(
    P.View as never,
    layoutProps(node, props, { ...styles.card, borderWidth: 2, borderColor: color.accent, borderRadius: RADIUS.tile + 2 }),
    h(P.Text as never, { style: styles.label }, 'Needs your OK'),
    h(P.Text as never, { style: { ...styles.title, fontSize: 18, lineHeight: 24 }, role: 'header' }, r ? `${r.jobName} on ${r.printerName}` : 'Print approval'),
    r
      ? h(
          P.Text as never,
          { style: styles.detail },
          [formatDuration(r.estimatedSeconds), r.material, `nozzle ${r.nozzleTempC} °C, bed ${r.bedTempC} °C`].filter(Boolean).join(' · '),
        )
      : null,
    r?.routed ? h(P.Text as never, { testID: `${base}:picked`, style: styles.label }, 'Picked for you') : null,
    r ? h(P.Text as never, { style: styles.detail }, `Asked by ${r.requestedBy}`) : null,
    r && r.status !== 'pending' ? h(P.Text as never, { style: styles.detail }, `This request is ${r.status}.`) : null,
    r && pending && r.bedClearRequired && away ? h(P.Text as never, { testID: `${base}:away`, style: styles.detail }, AWAY_BED_CLEAR_TEXT) : null,
    r && pending && r.bedClearRequired
      ? h(Toggle, { testID: `${base}:bed-clear`, label: 'The bed is clear', checked: bedClear, onChange: setBedClear })
      : null,
    r && pending
      ? h(
          P.View as never,
          { style: { ...styles.row, justifyContent: 'flex-end' } },
          h(ActionButton, {
            testID: `${base}:deny`,
            label: 'Not now',
            tone: 'secondary',
            disabled: state.phase === 'busy',
            onPress: event => run(event, 'denyJob', { approvalRequestId: id }, 'Denied.', request.reload),
          }),
          h(ActionButton, {
            testID: `${base}:approve`,
            label: 'Approve',
            tone: 'primary',
            disabled: state.phase === 'busy' || (r.bedClearRequired && !bedClear),
            onPress: event =>
              run(event, 'approveJob', { approvalRequestId: id, bedClearConfirmed: r.bedClearRequired ? bedClear : false }, 'Approved.', request.reload),
          }),
        )
      : null,
    h(Status, { state, error: request.error }),
  );
};

/**
 * BedClearCard (G-09; app-socket.md, "Bed-clear in the chat"): an approved
 * job that waits for bed-clear, read from the API by its ID. `Confirm and
 * start` waits for the person's tick `The bed is clear` and runs
 * `confirmBedClear` from the press itself; nothing goes to the agent. A job
 * no longer waiting shows its state in words and no button.
 */
const BedClearCardView: ViewComponent = ({ node, props }: ViewProps) => {
  const { primitives: P, humanOnly } = useKit();
  const styles = useCardStyles();
  const { color } = useTheme();
  const id = idProp(props, 'jobId');
  const job = useApiData<JobView>(id ? api => api.getJob(id) : undefined, id ?? '');
  const { state, run } = useHumanOnlyRun();
  const [clear, setClear] = useState(false);
  const away = useContext(AwayFromHomeContext);
  const failed = state.phase === 'failed';
  useEffect(() => {
    // A refusal (e.g. no longer waiting): read the job again.
    if (failed) job.reload();
  }, [failed]);
  if (!humanOnly || !id) return h(Unavailable, { node, props, what: 'Bed check' });
  const j = job.data;
  const base = testIdOf(node);
  const waiting = j?.state === 'awaiting_bed_clear' && state.phase !== 'done';
  return h(
    P.View as never,
    layoutProps(node, props, { ...styles.card, borderWidth: 2, borderColor: color.accent, borderRadius: RADIUS.tile + 2 }),
    h(P.Text as never, { style: styles.label }, 'Check the bed'),
    h(P.Text as never, { style: { ...styles.title, fontSize: 18, lineHeight: 24 }, role: 'header' }, j ? (j.printerName ? `${j.name} on ${j.printerName}` : j.name) : 'Bed check'),
    waiting ? h(P.Text as never, { style: styles.detail }, 'Check the bed before it starts') : null,
    j && !waiting && state.phase !== 'done' ? h(P.Text as never, { testID: `${base}:state`, style: styles.detail }, stateText(j.state)) : null,
    waiting && away ? h(P.Text as never, { testID: `${base}:away`, style: styles.detail }, AWAY_BED_CLEAR_TEXT) : null,
    waiting ? h(Toggle, { testID: `${base}:bed-clear`, label: 'The bed is clear', checked: clear, onChange: setClear }) : null,
    waiting
      ? h(
          P.View as never,
          { style: { ...styles.row, justifyContent: 'flex-end' } },
          h(ActionButton, {
            testID: `${base}:confirm`,
            label: 'Confirm and start',
            tone: 'primary',
            disabled: state.phase === 'busy' || !clear,
            onPress: event => {
              if (!clear) return;
              run(event, 'confirmBedClear', { jobId: id }, 'Starting.', job.reload);
            },
          }),
        )
      : null,
    h(Status, { state, error: job.error }),
  );
};

/** The human-only Cancel for one job; also pinned to PrintProgress cards. */
export function CancelJobControl({ jobId, testID, variant = 'button' }: { jobId: string; testID: string; variant?: 'button' | 'icon' }): unknown {
  const { primitives: P, humanOnly } = useKit();
  const styles = useCardStyles();
  const job = useApiData<JobView>(humanOnly ? api => api.getJob(jobId) : undefined, jobId);
  const { state, run } = useHumanOnlyRun();
  if (!humanOnly) return null;
  const name = job.data?.name;
  const label = name ? `Cancel “${name}”` : 'Cancel print';
  const disabled = state.phase === 'busy' || state.phase === 'done';
  const onPress = (event: PressEventLike): void => run(event, 'cancelJob', { jobId }, 'Cancelled.');
  if (variant === 'icon') {
    // An × at the end of a job's row: 44 round, said in full to a screen reader.
    return h(
      P.View as never,
      { style: { alignItems: 'flex-end', gap: 2 } },
      h(
        P.Pressable as never,
        { testID, role: 'button', accessibilityLabel: label, accessibilityState: { disabled }, disabled, style: pressable({ ...styles.iconButton, ...styles.secondary, paddingHorizontal: 0 }), onPress },
        h(P.Text as never, { accessible: false, style: { ...styles.secondaryText, fontSize: 20, lineHeight: 22 } }, '×'),
      ),
      state.phase === 'done' || state.phase === 'failed' || job.error ? h(Status, { state, error: job.error }) : null,
    );
  }
  return h(
    P.View as never,
    { style: { gap: 4 } },
    h(ActionButton, {
      testID,
      label,
      tone: 'secondary',
      disabled,
      onPress,
    }),
    h(Status, { state, error: job.error }),
  );
}

const CancelJobButtonView: ViewComponent = ({ node, props }: ViewProps) => {
  const { primitives: P, humanOnly } = useKit();
  const id = idProp(props, 'jobId');
  if (!humanOnly || !id) return h(Unavailable, { node, props, what: 'Cancel' });
  return h(P.View as never, layoutProps(node, props), h(CancelJobControl, { jobId: id, testID: `${testIdOf(node)}:cancel` }));
};

const StopPrinterButtonView: ViewComponent = ({ node, props }: ViewProps) => {
  const { primitives: P, humanOnly } = useKit();
  const id = idProp(props, 'printerId');
  const printer = useApiData<PrinterView>(id ? api => api.getPrinter(id) : undefined, id ?? '');
  const { state, run } = useHumanOnlyRun();
  if (!humanOnly || !id) return h(Unavailable, { node, props, what: 'Stop' });
  const name = printer.data?.name;
  return h(
    P.View as never,
    layoutProps(node, props, { gap: 4 }),
    h(ActionButton, {
      testID: `${testIdOf(node)}:stop`,
      label: name ? `Stop ${name}` : 'Stop printer',
      tone: 'danger',
      disabled: state.phase === 'busy',
      onPress: event => run(event, 'stopPrinter', { printerId: id }, 'Stop sent.'),
    }),
    h(Status, { state, error: printer.error }),
  );
};

const KillSwitchView: ViewComponent = ({ node, props }: ViewProps) => {
  const { primitives: P, humanOnly } = useKit();
  const styles = useCardStyles();
  const { state, run } = useHumanOnlyRun();
  if (!humanOnly) return h(Unavailable, { node, props, what: 'The kill switch' });
  return h(
    P.View as never,
    layoutProps(node, props, styles.card),
    h(P.Text as never, { style: styles.detail }, 'Cancels running jobs, holds the queue, turns auto-approve off and suspends agent access.'),
    h(ActionButton, {
      testID: `${testIdOf(node)}:engage`,
      label: 'Stop everything',
      tone: 'danger',
      disabled: state.phase === 'busy',
      onPress: event => run(event, 'engageKillSwitch', {}, 'Kill switch engaged.'),
    }),
    h(Status, { state }),
  );
};

const SECRET_LABELS: Record<SecretKind, string> = { access_code: 'Access code' };

const SecureInputView: ViewComponent = ({ node, props }: ViewProps) => {
  const { primitives: P, humanOnly } = useKit();
  const styles = useCardStyles();
  const printerId = idProp(props, 'printerId');
  const secret = idProp(props, 'secret') as SecretKind | undefined;
  const printer = useApiData<PrinterView>(printerId ? api => api.getPrinter(printerId) : undefined, printerId ?? '');
  // The typed value lives only in this component's state: never in the data
  // model, never in an event, never in a log.
  const [value, setValue] = useState('');
  const { state, run } = useHumanOnlyRun();
  if (!humanOnly || !printerId || !secret || !(secret in SECRET_LABELS)) {
    return h(Unavailable, { node, props, what: 'Secure input' });
  }
  const label = SECRET_LABELS[secret];
  const base = testIdOf(node);
  return h(
    P.View as never,
    layoutProps(node, props, styles.card),
    h(P.Text as never, { style: styles.title, role: 'header' }, printer.data ? `${label} for ${printer.data.name}` : label),
    h(P.TextInput as never, {
      testID: `${base}:control`,
      accessibilityLabel: label,
      value,
      onChangeText: setValue,
      secureTextEntry: true,
      autoCorrect: false,
      autoCapitalize: 'none',
      autoComplete: 'off',
      importantForAutofill: 'no',
      style: styles.input,
    }),
    h(ActionButton, {
      testID: `${base}:save`,
      label: 'Save',
      tone: 'primary',
      disabled: state.phase === 'busy' || value.length === 0,
      onPress: event => {
        const typed = value;
        setValue('');
        run(event, 'submitSecret', { printerId, secret, value: typed }, 'Saved.');
      },
    }),
    h(Status, { state, error: printer.error }),
  );
};

const SECTION_TITLES: Record<SettingsSection, string> = {
  approval_mode: 'Approval',
  safety_limits: 'Safety limits',
  machine_profile: 'Printer profile',
  proposal: 'Suggested change',
  assistant: 'Assistant',
};

/** The standing bed-clear acknowledgment, in its exact words (safety-policy.md). */
export function ackWords(printerName: string): string {
  return `I'm responsible for keeping the bed of ${printerName} clear. Refab may start prints on it without asking me, within these limits.`;
}

/** `Bed check by you · ends Tue`: the acknowledgment lasts 7 days. */
export function ackLine(at: string): string {
  const ends = new Date(Date.parse(at) + 7 * 24 * 3600 * 1000);
  const day = Number.isNaN(ends.getTime()) ? '' : ends.toLocaleDateString('en-GB', { weekday: 'short' });
  return day ? `Bed check by you · ends ${day}` : 'Bed check by you';
}

const LimitsSettingsView: ViewComponent = ({ node, props }: ViewProps) => {
  const { primitives: P, humanOnly } = useKit();
  const styles = useCardStyles();
  const printerId = idProp(props, 'printerId');
  const section = idProp(props, 'section') as SettingsSection | undefined;
  const settings = useApiData<PrinterSettingsView>(
    printerId ? api => api.getPrinterSettings(printerId) : undefined,
    printerId ?? '',
  );
  const { state, run } = useHumanOnlyRun();
  const [mode, setMode] = useState<ApprovalMode | undefined>(undefined);
  const [ack, setAck] = useState(false);
  const [form, setForm] = useState<LimitsForm | undefined>(undefined);
  const [nozzle, setNozzle] = useState<string | undefined>(undefined);
  const [bed, setBed] = useState<string | undefined>(undefined);
  if (!humanOnly || !printerId || (section !== 'approval_mode' && section !== 'safety_limits')) {
    return h(Unavailable, { node, props, what: 'Settings' });
  }
  const s = settings.data;
  const base = testIdOf(node);
  const busy = state.phase === 'busy';
  const shown: SettingsSection = section;
  let body: unknown = null;
  if (s && shown === 'approval_mode') {
    const current = mode ?? s.approvalMode;
    const isOn = s.approvalMode === 'auto_approve';
    const option = (value: ApprovalMode, label: string): unknown =>
      h(
        P.Pressable as never,
        {
          key: value,
          testID: `${base}:mode:${value}`,
          role: 'radio',
          accessibilityLabel: label,
          accessibilityState: { checked: current === value },
          style: pressable(current === value ? styles.optionOn : styles.option),
          onPress: () => setMode(value),
        },
        h(P.Text as never, { style: styles.text }, label),
      );
    const limits: LimitsForm = form ?? s.limits ?? limitsForm({ max_jobs_per_day: s.maxJobsPerDay ?? 5 });
    const edit = (patch: Partial<LimitsForm>): void => setForm({ ...limits, ...patch });
    const checked = limitsChange(limits);
    const limitsValid = 'change' in checked;
    const saveAuto = (event: unknown, label: string): void => {
      if (!('change' in checked)) return;
      run(
        event as never,
        'saveSettings',
        {
          printerId,
          patch: {
            section: 'approval_mode',
            approvalMode: 'auto_approve',
            standingBedClearAck: ack,
            maxJobsPerDay: checked.change.set['auto_approve.max_jobs_per_day'] as number,
            limits: checked.change,
          },
        },
        label,
        settings.reload,
      );
    };
    const field = (key: keyof Omit<LimitsForm, 'agents'>, label: string, hint: string, numeric = true, id: string = key): unknown[] => [
      h(P.Text as never, { key: `${key}-label`, style: styles.detail }, label),
      h(P.TextInput as never, {
        key,
        testID: `${base}:${id}`,
        accessibilityLabel: label,
        placeholder: hint,
        value: limits[key],
        keyboardType: numeric ? 'numeric' : 'default',
        onChangeText: (v: string) => edit({ [key]: v } as Partial<LimitsForm>),
        style: styles.input,
      }),
    ];
    body = [
      h(P.View as never, { key: 'modes', ...controlProps(node, props, { role: 'radiogroup', label: 'Approval mode' }), style: { gap: 6 } }, [
        option('always_ask', 'Always ask me'),
        option('auto_approve', 'Start on its own'),
      ]),
      isOn && s.ackAt
        ? h(P.Text as never, { key: 'ack-now', testID: `${base}:ack-now`, style: styles.detail }, ackLine(s.ackAt))
        : null,
      !isOn && s.turnedOff ? h(P.Text as never, { key: 'turned-off', testID: `${base}:turned-off`, style: styles.detail }, s.turnedOff) : null,
      current === 'auto_approve'
        ? [
            h(P.Text as never, { key: 'agents-label', style: styles.detail }, 'Which assistants'),
            ...(s.agents ?? []).map(a =>
              h(Toggle, {
                key: `agent-${a.id}`,
                testID: `${base}:agent-${a.id}`,
                label: a.name,
                checked: limits.agents.includes(a.id),
                onChange: (on: boolean) =>
                  edit({ agents: on ? [...limits.agents.filter(x => x !== a.id), a.id] : limits.agents.filter(x => x !== a.id) }),
              }),
            ),
            ...field('materials', 'Materials', 'PLA, PETG', false),
            ...field('maxNozzleC', 'Hottest nozzle', 'Up to the limit'),
            ...field('maxBedC', 'Hottest bed', 'Up to the limit'),
            ...field('maxDurationMin', 'Longest print (minutes)', 'Up to the limit'),
            ...field('hoursFrom', 'When: from', 'Any time', false),
            ...field('hoursTo', 'When: to', 'Any time', false),
            ...field('perDay', 'Prints a day', '5', true, 'per-day'),
            'error' in checked
              ? h(P.Text as never, { key: 'limits-error', testID: `${base}:limits-error`, style: styles.detail }, checked.error)
              : null,
            h(Toggle, {
              key: 'ack',
              testID: `${base}:bed-clear-ack`,
              label: ackWords(s.printerName),
              checked: ack,
              onChange: setAck,
            }),
            h(
              P.Text as never,
              { key: 'bridge', testID: `${base}:pc`, style: styles.detail },
              s.localAutoApproveAllowed ? 'On the PC: allowed' : 'On the PC: not allowed yet. Tick "Allow auto-approve" in the Windows app.',
            ),
          ]
        : null,
      isOn && current === 'auto_approve'
        ? [
            h(ActionButton, {
              key: 'renew',
              testID: `${base}:renew`,
              label: 'Renew',
              tone: 'primary',
              disabled: busy || !ack || !limitsValid,
              onPress: event => saveAuto(event, 'Renewed.'),
            }),
            h(ActionButton, {
              key: 'off',
              testID: `${base}:turn-off`,
              label: 'Turn off',
              tone: 'secondary',
              disabled: busy,
              onPress: event =>
                run(
                  event,
                  'saveSettings',
                  { printerId, patch: { section: 'approval_mode', approvalMode: 'always_ask', standingBedClearAck: false } },
                  'Saved: Always ask me.',
                  settings.reload,
                ),
            }),
          ]
        : h(ActionButton, {
            key: 'save',
            testID: `${base}:save`,
            label: 'Save',
            tone: 'primary',
            disabled: busy || (current === 'auto_approve' && (!ack || !limitsValid)),
            onPress: event =>
              current === 'auto_approve'
                ? saveAuto(event, 'Saved.')
                : run(
                    event,
                    'saveSettings',
                    { printerId, patch: { section: 'approval_mode', approvalMode: current, standingBedClearAck: false } },
                    'Saved.',
                    settings.reload,
                  ),
          }),
    ];
  } else if (s && shown === 'safety_limits') {
    const nozzleText = nozzle ?? String(s.maxNozzleTempC);
    const bedText = bed ?? String(s.maxBedTempC);
    const nozzleValue = Number(nozzleText);
    const bedValue = Number(bedText);
    const valid = Number.isFinite(nozzleValue) && nozzleValue > 0 && Number.isFinite(bedValue) && bedValue > 0;
    const field = (key: string, label: string, text: string, set: (v: string) => void): unknown => [
      h(P.Text as never, { key: `${key}-label`, style: styles.detail }, label),
      h(P.TextInput as never, {
        key,
        testID: `${base}:${key}`,
        accessibilityLabel: label,
        value: text,
        keyboardType: 'numeric',
        onChangeText: set,
        style: styles.input,
      }),
    ];
    body = [
      h(P.Text as never, { key: 'why', style: styles.detail }, SAFETY_LIMITS_NOTE),
      field('nozzle', "Refab's nozzle limit (°C)", nozzleText, setNozzle),
      field('bed', "Refab's bed limit (°C)", bedText, setBed),
      h(ActionButton, {
        key: 'save',
        testID: `${base}:save`,
        label: 'Save',
        tone: 'primary',
        disabled: busy || !valid,
        onPress: event =>
          run(
            event,
            'saveSettings',
            { printerId, patch: { section: 'safety_limits', maxNozzleTempC: nozzleValue, maxBedTempC: bedValue } },
            'Saved.',
            settings.reload,
          ),
      }),
    ];
  }
  return h(
    P.View as never,
    layoutProps(node, props, styles.card),
    h(
      P.Text as never,
      { style: styles.title, role: 'header' },
      s ? `${SECTION_TITLES[shown]} · ${s.printerName}` : 'Printer settings',
    ),
    body,
    h(Status, { state, error: settings.error }),
  );
};

/** A value's source in plain words, after a dot in its colour (app-ui.md, "This printer"). */
function SourceMark({ testID, source }: { testID: string; source: ProfileSource | null }): unknown {
  const { primitives: P } = useKit();
  const styles = useCardStyles();
  const { color } = useTheme();
  if (!source) return h(P.Text as never, { testID, style: styles.detail }, 'Not known');
  const dot = source === 'detected' ? color.ready : source === 'catalog' ? color.needsYou : color.accent;
  return h(
    P.View as never,
    { testID, style: { flexDirection: 'row', alignItems: 'center', gap: 6 } },
    h(P.View as never, { accessible: false, style: { width: 8, height: 8, borderRadius: 4, backgroundColor: dot } }),
    h(P.Text as never, { style: styles.detail }, SOURCE_WORDS[source]),
  );
}

/** The text a field's input starts with. */
function draftOf(form: ProfileForm, key: string): string {
  const f = form.fields;
  const v = f.build_volume_mm.value;
  switch (key) {
    case 'bed-x':
      return v ? String(v.x) : '';
    case 'bed-y':
      return v ? String(v.y) : '';
    case 'bed-z':
      return v ? String(v.z) : '';
    case 'nozzle-size':
      return f.nozzle_diameter_mm.value !== null ? String(f.nozzle_diameter_mm.value) : '';
    case 'nozzle-material':
      return f.nozzle_material.value ?? '';
    case 'max-nozzle':
      return f.max_nozzle_c.value !== null ? String(f.max_nozzle_c.value) : '';
    case 'max-bed':
      return f.max_bed_c.value !== null ? String(f.max_bed_c.value) : '';
    default:
      return '';
  }
}

/** A typed number: `null` when empty, `undefined` when it is not a number above 0 (or not whole, for °C). */
function parseNumber(text: string, whole: boolean): number | null | undefined {
  const t = text.trim();
  if (t === '') return null;
  const n = Number(t.replace(',', '.'));
  if (!Number.isFinite(n) || n <= 0 || (whole && !Number.isInteger(n))) return undefined;
  return n;
}

const BED_KEYS = ['bed-x', 'bed-y', 'bed-z'] as const;
const LEVELINGS: readonly Leveling[] = ['none', 'manual', 'abl', 'mesh'];
const EXTRUDERS: readonly Extruder[] = ['direct', 'bowden'];

/**
 * The printer profile form (app-ui.md, "The profile form"; ADR-0033): every
 * value comes from the API by the printer ID, prefilled from the person,
 * the printer and the matching catalog profile, each with its source; it
 * saves only from the person's own tap, as one settings change.
 */
const ProfileFormView: ViewComponent = ({ node, props }: ViewProps) => {
  const { primitives: P, humanOnly } = useKit();
  const styles = useCardStyles();
  const printerId = idProp(props, 'printerId');
  const loaded = useApiData<PrinterProfileView>(printerId ? api => api.getPrinterProfile(printerId) : undefined, printerId ?? '');
  const [state, setState] = useState<RunState>({ phase: 'idle' });
  const [edited, setEdited] = useState<ProfileForm | undefined>(undefined);
  const [drafts, setDrafts] = useState<Record<string, string>>({});
  const [note, setNote] = useState<string | undefined>(undefined);
  if (!humanOnly || !printerId) return h(Unavailable, { node, props, what: 'Settings' });
  const data = loaded.data;
  const base = testIdOf(node);
  const busy = state.phase === 'busy';
  let body: unknown = null;
  if (data) {
    const form = edited ?? prefillProfileForm(data.profile, MACHINE_PROFILES, catalogHints(data.printerName, data.profile));
    const draft = (key: string): string => drafts[key] ?? draftOf(form, key);
    const update = (next: ProfileForm): void => {
      setNote(undefined);
      setEdited(next);
    };
    const set = <K extends FormField>(field: K, value: FormValues[K] | null): void => update(editField(form, field, value));
    const bedAxes = (read: (k: string) => string): (number | null | undefined)[] => BED_KEYS.map(k => parseNumber(read(k), false));
    const typed = (key: string, text: string): void => {
      const next = { ...drafts, [key]: text };
      setDrafts(next);
      if (key.startsWith('bed-')) {
        const axes = bedAxes(k => next[k] ?? draftOf(form, k));
        if (axes.every(a => a === null)) set('build_volume_mm', null);
        else if (axes.every(a => typeof a === 'number')) set('build_volume_mm', { x: axes[0] as number, y: axes[1] as number, z: axes[2] as number });
      } else if (key === 'nozzle-material') {
        set('nozzle_material', text.trim() === '' ? null : text.trim());
      } else {
        const field = key === 'nozzle-size' ? 'nozzle_diameter_mm' : key === 'max-nozzle' ? 'max_nozzle_c' : 'max_bed_c';
        const n = parseNumber(text, field !== 'nozzle_diameter_mm');
        if (n !== undefined) set(field, n);
      }
    };
    const axes = bedAxes(draft);
    const invalid =
      !(axes.every(a => a === null) || axes.every(a => typeof a === 'number')) ||
      (['nozzle-size', 'max-nozzle', 'max-bed'] as const).some(k => parseNumber(draft(k), k !== 'nozzle-size') === undefined);
    const label = (key: string, text: string, field: FormField): unknown =>
      h(
        P.View as never,
        { key: `${key}-label`, style: { flexDirection: 'row', alignItems: 'center', justifyContent: 'space-between', gap: 8 } },
        h(P.Text as never, { style: styles.text }, text),
        h(SourceMark, { testID: `${base}:mark:${key}`, source: form.fields[field].source }),
      );
    const input = (key: string, a11y: string, numeric: boolean, grow?: boolean): unknown =>
      h(P.TextInput as never, {
        key,
        testID: `${base}:${key}`,
        accessibilityLabel: a11y,
        value: draft(key),
        keyboardType: numeric ? 'numeric' : 'default',
        maxLength: numeric ? 8 : 32,
        onChangeText: (t: string) => typed(key, t),
        style: grow ? { ...styles.input, flex: 1 } : styles.input,
      });
    const option = (key: string, value: string, text: string, on: boolean, pick: () => void): unknown =>
      h(
        P.Pressable as never,
        {
          key: value,
          testID: `${base}:${key}:${value}`,
          role: 'radio',
          accessibilityLabel: text,
          accessibilityState: { checked: on },
          style: pressable(on ? styles.optionOn : styles.option),
          onPress: pick,
        },
        h(P.Text as never, { style: styles.text }, text),
      );
    const choices = (key: string, a11y: string, items: unknown[]): unknown =>
      h(P.View as never, { key, role: 'radiogroup', accessibilityLabel: a11y, style: { flexDirection: 'row', flexWrap: 'wrap', gap: 6 } }, items);
    const change = profileChange(form, data.profile, MACHINE_PROFILES);
    body = [
      h(P.Text as never, { key: 'model-label', style: styles.text }, 'Model'),
      choices('model', 'Model', [
        ...MACHINE_PROFILES.map(c => option('model', c.id, c.label, form.catalogId === c.id, () => update(chooseCatalog(form, MACHINE_PROFILES, c.id)))),
        option('model', 'none', 'None of these', form.catalogId === null, () => update(chooseCatalog(form, MACHINE_PROFILES, null))),
      ]),
      label('bed', 'Bed size (mm)', 'build_volume_mm'),
      h(
        P.View as never,
        { key: 'bed', style: { flexDirection: 'row', gap: 6 } },
        input('bed-x', 'Bed width (mm)', true, true),
        input('bed-y', 'Bed depth (mm)', true, true),
        input('bed-z', 'Bed height (mm)', true, true),
      ),
      label('nozzle-size', 'Nozzle (mm)', 'nozzle_diameter_mm'),
      input('nozzle-size', 'Nozzle size (mm)', true),
      label('nozzle-material', 'Nozzle material', 'nozzle_material'),
      input('nozzle-material', 'Nozzle material', false),
      label('leveling', 'Bed levelling', 'leveling'),
      choices(
        'leveling',
        'Bed levelling',
        LEVELINGS.map(l => option('leveling', l, LEVELING_WORDS[l], form.fields.leveling.value === l, () => set('leveling', l))),
      ),
      label('extruder', 'Extruder', 'extruder'),
      choices(
        'extruder',
        'Extruder',
        EXTRUDERS.map(e => option('extruder', e, EXTRUDER_WORDS[e], form.fields.extruder.value === e, () => set('extruder', e))),
      ),
      label('max-nozzle', 'Hottest nozzle (°C)', 'max_nozzle_c'),
      input('max-nozzle', 'Hottest nozzle (°C)', true),
      label('max-bed', 'Hottest bed (°C)', 'max_bed_c'),
      input('max-bed', 'Hottest bed (°C)', true),
      invalid ? h(P.Text as never, { key: 'invalid', style: styles.error }, 'Use numbers above 0, and whole degrees.') : null,
      h(ActionButton, {
        key: 'save',
        testID: `${base}:save`,
        label: 'Save',
        tone: 'primary',
        disabled: busy || invalid,
        onPress: event => {
          if (busy) return;
          if (isEmptyChange(change)) {
            setNote('Nothing to change.');
            return;
          }
          let activation;
          try {
            activation = userActivationFromPress(event);
          } catch {
            setState({ phase: 'failed', message: 'Tap the button to do this.' });
            return;
          }
          setState({ phase: 'busy' });
          // Against the version the form was filled from (G-04).
          const patch = { section: 'machine_profile' as const, set: change.set ?? {}, unset: change.unset ?? [], baseVersion: data.profile.version };
          humanOnly.run('saveSettings', { printerId, patch }, activation).then(
            () => {
              setState({ phase: 'done', message: 'Saved.' });
              setEdited(undefined);
              setDrafts({});
              loaded.reload();
            },
            (e: unknown) => {
              if (isVersionConflict(e)) {
                // The profile moved on since: read it again and show the
                // values now; the next Save sends their version.
                setEdited(undefined);
                setDrafts({});
                loaded.reload();
                setState({ phase: 'failed', message: PROFILE_CHANGED_WORDS });
                return;
              }
              // A refused settings change says why, in the server's words (they never hold a secret).
              const code = e instanceof Error ? (e as { code?: unknown }).code : undefined;
              setState({ phase: 'failed', message: typeof code === 'string' && e instanceof Error && e.message ? e.message : 'That did not go through. Try again.' });
            },
          );
        },
      }),
    ];
  }
  return h(
    P.View as never,
    layoutProps(node, props, styles.card),
    h(P.Text as never, { style: styles.title, role: 'header' }, data ? `${SECTION_TITLES.machine_profile} · ${data.printerName}` : 'Printer profile'),
    body,
    note ? h(P.Text as never, { style: styles.detail, accessibilityLiveRegion: 'polite' }, note) : null,
    h(Status, { state, error: loaded.error }),
  );
};

// ---------------------------------------------------------------------------
// The proposal view (SettingsCard `proposal`; app-socket.md, "Proposals";
// ADR-0037)

/** How a proposed value is edited on the card: typed, picked from choices, or shown as is. */
type ValueEditor = { kind: 'number' } | { kind: 'text' } | { kind: 'choice'; options: readonly unknown[] } | { kind: 'fixed' };

const CHOICES: Readonly<Record<string, readonly unknown[]>> = {
  approval_mode: ['always_ask', 'auto_approve'],
  'assistant.provider': PROVIDER_CHOICES.map(c => c.provider),
  'machine.leveling': ['none', 'manual', 'abl', 'mesh'],
  'machine.extruder': ['direct', 'bowden'],
};

function editorOf(item: ProposalItem): ValueEditor {
  const choices = CHOICES[item.key];
  if (choices) return { kind: 'choice', options: choices };
  const sample = item.proposed ?? item.now;
  if (typeof sample === 'boolean') return { kind: 'choice', options: [true, false] };
  if (typeof sample === 'number') return { kind: 'number' };
  if (typeof sample === 'string') return { kind: 'text' };
  return { kind: 'fixed' };
}

function draftText(value: unknown): string {
  return value === null || value === undefined ? '' : String(value);
}

/** The value a typed field stands for (`null`: cleared); `undefined` when it is not a number. */
function typedValue(editor: ValueEditor, text: string): unknown {
  if (editor.kind === 'number') {
    const t = text.trim().replace(',', '.');
    if (t === '') return null;
    const n = Number(t);
    return Number.isFinite(n) ? n : undefined;
  }
  return text.trim() === '' ? null : text;
}

type ProposalRun = { phase: 'idle' } | { phase: 'busy' } | { phase: 'failed'; message: string };

function errorCode(e: unknown): string | undefined {
  const code = e instanceof Error ? (e as { code?: unknown }).code : undefined;
  return typeof code === 'string' ? code : undefined;
}

/**
 * A change an agent proposed, filled in (ADR-0037): each key with its plain
 * name, the value now and the value proposed side by side (a `Safety` mark
 * on a safety key), the agent's reason labelled as its words, then `Not
 * now` and `Save`. Everything is read from the API by the proposal ID; the
 * proposed values are editable, and only the person's own tap on `Save`
 * sends them, as one change by the person with the proposal's ID. Turning
 * on auto-approve asks for the standing bed-clear acknowledgment, unticked.
 * A `409 version_conflict` reloads the values now for the person to decide
 * again. A proposal no longer waiting shows its outcome and no buttons.
 */
const ProposalCardView: ViewComponent = ({ node, props }: ViewProps) => {
  const { primitives: P, humanOnly } = useKit();
  const styles = useCardStyles();
  const { color } = useTheme();
  const proposalId = idProp(props, 'proposalId');
  const printerId = idProp(props, 'printerId');
  const loaded = useApiData<ProposalView>(proposalId ? api => api.getProposal(proposalId) : undefined, proposalId ?? '');
  const [drafts, setDrafts] = useState<Record<string, unknown>>({});
  const [texts, setTexts] = useState<Record<string, string>>({});
  const [ack, setAck] = useState(false);
  const [now, setNow] = useState<{ version: number; values: Record<string, unknown> } | undefined>(undefined);
  const [runState, setRunState] = useState<ProposalRun>({ phase: 'idle' });
  const [checked, setChecked] = useState<{ check?: AssistantCheck; refused?: string } | undefined>(undefined);
  if (!humanOnly || !proposalId) return h(Unavailable, { node, props, what: 'Suggested change' });
  const gate = humanOnly;
  const base = testIdOf(node);
  const data = loaded.data;
  const proposal = data?.proposal;
  // A card placed for a printer shows only that printer's proposal.
  const mismatch = !!proposal && ((proposal.scope === 'printer' && printerId !== undefined && proposal.id !== printerId) || (proposal.scope === 'install' && printerId !== undefined));
  let body: unknown = null;
  if (proposal && !mismatch) {
    const waiting = proposal.state === 'waiting';
    // A proposal of the Assistant's own settings (ADR-0038): saved with
    // `PATCH /v1/assistant/settings`, its values now read from `GET /v1/assistant`.
    const assistant = isAssistantProposal(proposal);
    const items = proposal.items;
    const valueOf = (item: ProposalItem): unknown => (item.key in drafts ? drafts[item.key] : item.proposed);
    const nowOf = (item: ProposalItem): unknown => (now ? now.values[item.key] : item.now);
    const autoApprove = turnsOnAutoApprove(items.map(i => ({ key: i.key, proposed: valueOf(i) })));
    const invalid = items.some(i => valueOf(i) === undefined);
    const busy = runState.phase === 'busy';
    const choose = (key: string, value: unknown): void => setDrafts(d => ({ ...d, [key]: value }));
    const row = (item: ProposalItem, i: number): unknown => {
      const editor = editorOf(item);
      const id = `${base}:item:${i}`;
      let field: unknown;
      if (!waiting || editor.kind === 'fixed') {
        field = h(P.Text as never, { testID: `${id}:proposed`, style: styles.title }, valueWords(item.key, valueOf(item)));
      } else if (editor.kind === 'choice') {
        field = h(
          P.View as never,
          { testID: `${id}:proposed`, role: 'radiogroup', accessibilityLabel: `${keyWords(item.key)}, proposed`, style: { flexDirection: 'row', flexWrap: 'wrap', gap: 6 } },
          editor.options.map(o =>
            h(
              P.Pressable as never,
              {
                key: String(o),
                testID: `${id}:choice:${String(o)}`,
                role: 'radio',
                accessibilityLabel: valueWords(item.key, o),
                accessibilityState: { checked: valueOf(item) === o },
                style: pressable(valueOf(item) === o ? styles.optionOn : styles.option),
                onPress: () => choose(item.key, o),
              },
              h(P.Text as never, { style: styles.text }, valueWords(item.key, o)),
            ),
          ),
        );
      } else {
        field = h(P.TextInput as never, {
          testID: `${id}:input`,
          accessibilityLabel: `${keyWords(item.key)}, proposed`,
          value: texts[item.key] ?? draftText(item.proposed),
          keyboardType: editor.kind === 'number' ? 'numeric' : 'default',
          maxLength: editor.kind === 'number' ? 12 : 200,
          onChangeText: (t: string) => {
            setTexts(x => ({ ...x, [item.key]: t }));
            choose(item.key, typedValue(editor, t));
          },
          style: styles.input,
        });
      }
      return h(
        P.View as never,
        { key: item.key, testID: id, style: { gap: 4, paddingVertical: 4 } },
        h(
          P.View as never,
          { style: { flexDirection: 'row', alignItems: 'center', gap: 8 } },
          h(P.Text as never, { style: { ...styles.text, flex: 1 } }, keyWords(item.key)),
          item.class === 'safety'
            ? h(
                P.View as never,
                { testID: `${id}:safety`, style: { flexDirection: 'row', alignItems: 'center', gap: 6 } },
                h(P.View as never, { accessible: false, style: { width: 8, height: 8, borderRadius: 4, backgroundColor: color.needsYou } }),
                h(P.Text as never, { style: styles.detail }, 'Safety'),
              )
            : null,
        ),
        h(
          P.View as never,
          { style: { flexDirection: 'row', gap: 12, alignItems: 'flex-start' } },
          h(
            P.View as never,
            { style: { flex: 1, gap: 2 } },
            h(P.Text as never, { style: styles.detail }, 'Now'),
            h(P.Text as never, { testID: `${id}:now`, style: styles.text }, valueWords(item.key, nowOf(item))),
          ),
          h(P.View as never, { style: { flex: 1, gap: 2 } }, h(P.Text as never, { style: styles.detail }, 'Proposed'), field),
        ),
      );
    };
    // The activation is made from the press event, synchronously, inside the handler.
    const activate = (event: PressEventLike): ReturnType<typeof userActivationFromPress> | undefined => {
      if (busy) return undefined;
      try {
        return userActivationFromPress(event);
      } catch {
        setRunState({ phase: 'failed', message: 'Tap the button to do this.' });
        return undefined;
      }
    };
    const save = (event: PressEventLike): void => {
      const activation = activate(event);
      if (!activation) return;
      const set: Record<string, unknown> = {};
      const unset: string[] = [];
      for (const item of items) {
        const v = valueOf(item);
        if (v === null) unset.push(item.key);
        else set[item.key] = v;
      }
      setRunState({ phase: 'busy' });
      gate
        .run(
          'saveSettings',
          {
            printerId: proposal.scope === 'printer' ? proposal.id : undefined,
            patch: {
              section: 'proposal',
              proposalId,
              scope: proposal.scope,
              baseVersion: now?.version ?? proposal.base_version,
              set,
              unset,
              standingBedClearAck: autoApprove && ack,
            },
          },
          activation,
        )
        .then(
          result => {
            if (assistant) {
              // Check connection ran from this same tap when the save moved where requests go.
              const saved = result as AssistantSaved | undefined;
              if (saved?.check || saved?.checkRefused) setChecked({ check: saved.check, refused: saved.checkRefused });
            }
            setRunState({ phase: 'idle' });
            loaded.reload();
          },
          (e: unknown) => {
            const code = errorCode(e);
            if (code === 'version_conflict' && assistant) {
              const read = gate.api.assistant ? gate.api.assistant.getAssistant() : Promise.reject(new Error('unavailable'));
              read.then(
                doc => {
                  const values = assistantValues(doc.settings) as Record<string, unknown>;
                  setNow({ version: doc.settings.version, values: Object.fromEntries(items.map(i => [i.key, values[i.key]])) });
                  setRunState({ phase: 'failed', message: 'The settings changed since. Check the values now and save again.' });
                },
                () => setRunState({ phase: 'failed', message: 'The settings changed since. Try again.' }),
              );
              return;
            }
            if (code === 'version_conflict') {
              // The settings changed since: show the values now; the person decides again.
              gate.api.getCurrentSettings(proposal.scope, proposal.scope === 'printer' ? proposal.id : undefined).then(
                cur => {
                  setNow({ version: cur.version, values: Object.fromEntries(items.map(i => [i.key, resolvedAt(cur.resolved, i.key)])) });
                  setRunState({ phase: 'failed', message: 'The settings changed since. Check the values now and save again.' });
                },
                () => setRunState({ phase: 'failed', message: 'The settings changed since. Try again.' }),
              );
              return;
            }
            if (code === 'proposal_closed') loaded.reload();
            // A refused change says why, in the server's words (they never hold a secret).
            setRunState({ phase: 'failed', message: code && e instanceof Error && e.message ? e.message : 'That did not go through. Try again.' });
          },
        );
    };
    const dismiss = (event: PressEventLike): void => {
      const activation = activate(event);
      if (!activation) return;
      setRunState({ phase: 'busy' });
      gate.run('dismissProposal', { proposalId }, activation).then(
        () => {
          setRunState({ phase: 'idle' });
          loaded.reload();
        },
        () => setRunState({ phase: 'failed', message: 'That did not go through. Try again.' }),
      );
    };
    const runCheck = (event: PressEventLike): void => {
      const activation = activate(event);
      if (!activation) return;
      setRunState({ phase: 'busy' });
      gate.run('checkAssistantConnection', {}, activation).then(
        result => {
          setChecked({ check: result as AssistantCheck });
          setRunState({ phase: 'idle' });
        },
        (e: unknown) => {
          setChecked({ refused: errorCodeOf(e) ?? 'unknown' });
          setRunState({ phase: 'idle' });
        },
      );
    };
    const reason = proposalReasonWords(proposal);
    body = [
      h(P.Text as never, { key: 'by', testID: `${base}:by`, style: styles.detail }, proposalByWords(proposal)),
      h(P.View as never, { key: 'items', style: { gap: 4 } }, items.map(row)),
      reason ? h(P.Text as never, { key: 'reason', testID: `${base}:reason`, style: styles.detail }, reason) : null,
      waiting && autoApprove
        ? h(Toggle, { key: 'ack', testID: `${base}:bed-clear-ack`, label: 'I will clear the bed after every print', checked: ack, onChange: setAck })
        : null,
      waiting && invalid ? h(P.Text as never, { key: 'invalid', style: styles.error }, 'Use a number.') : null,
      waiting
        ? h(
            P.View as never,
            { key: 'buttons', style: { ...styles.row, justifyContent: 'flex-end' } },
            h(ActionButton, { testID: `${base}:dismiss`, label: 'Not now', tone: 'secondary', disabled: busy, onPress: dismiss }),
            h(ActionButton, { testID: `${base}:save`, label: 'Save', tone: 'primary', disabled: busy || invalid || (autoApprove && !ack), onPress: save }),
          )
        : h(
            P.Text as never,
            { key: 'outcome', testID: `${base}:outcome`, style: styles.title, accessibilityLiveRegion: 'polite' },
            PROPOSAL_OUTCOME_WORDS[proposal.state as Exclude<ProposalState, 'waiting'>],
          ),
      // A saved Assistant proposal: its check (run by Save's tap when due), and Check connection for the person's own press.
      assistant && checked ? h(CheckLine, { key: 'check', testID: `${base}:check`, check: checked.check, refused: checked.refused }) : null,
      assistant && proposal.state === 'saved' && gate.api.assistant
        ? h(
            P.View as never,
            { key: 'check-buttons', style: { ...styles.row, justifyContent: 'flex-end' } },
            h(ActionButton, { testID: `${base}:check-connection`, label: 'Check connection', tone: 'secondary', disabled: busy, onPress: runCheck }),
          )
        : null,
    ];
  }
  return h(
    P.View as never,
    layoutProps(node, props, styles.card),
    h(P.Text as never, { style: styles.title, role: 'header' }, data?.printerName ? `${SECTION_TITLES.proposal} · ${data.printerName}` : SECTION_TITLES.proposal),
    mismatch ? h(P.Text as never, { style: styles.detail }, 'This suggestion is for something else.') : body,
    runState.phase === 'failed' ? h(P.Text as never, { style: styles.error, accessibilityLiveRegion: 'polite' }, runState.message) : null,
    loaded.error ? h(P.Text as never, { style: styles.error }, loaded.error) : null,
  );
};

/** SettingsCard: a proposal, the Assistant's settings, the profile form for `machine_profile`, else approval mode or safety limits. */
const SettingsCardView: ViewComponent = (viewProps: ViewProps) => {
  const section = idProp(viewProps.props, 'section');
  if (section === 'proposal') return h(ProposalCardView as never, viewProps);
  if (section === 'assistant') return h(AssistantSettingsView as never, viewProps);
  return section === 'machine_profile' ? h(ProfileFormView as never, viewProps) : h(LimitsSettingsView as never, viewProps);
};

/** Refab catalog views by component type. */
export const refabViews: Readonly<Record<string, ViewComponent>> = {
  PrinterPicker: PrinterPickerView,
  SliceSummary: SliceSummaryView,
  PrintProgress: PrintProgressView,
  ApprovalCard: ApprovalCardView,
  BedClearCard: BedClearCardView,
  CancelJobButton: CancelJobButtonView,
  StopPrinterButton: StopPrinterButtonView,
  KillSwitch: KillSwitchView,
  SecureInput: SecureInputView,
  SettingsCard: SettingsCardView,
};
