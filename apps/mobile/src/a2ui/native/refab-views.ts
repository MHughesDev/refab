// Views for the Refab catalog.
//
// Agent cards (PrinterPicker, SliceSummary, PrintProgress) show what the
// agent sent and answer it with A2UI `action` events.
//
// Human-only cards (ApprovalCard, CancelJobButton, StopPrinterButton,
// KillSwitch, SecureInput, SettingsCard) take only IDs from the agent. They
// fetch what they show from the Refab API, and their buttons run through
// HumanOnlyGate with an activation made from the tap itself. They never
// dispatch anything to the agent. These are working defaults; the app (M1-11)
// can register its own designs for the same types through `views`, and must
// keep the same rules.

import { useEffect, useState } from 'react';
import type { ComponentNode } from '@a2ui/web_core';
import { MACHINE_PROFILES } from '../catalogs/refab-catalog.ts';
import { invokeNodeAction } from '../core/actions.ts';
import { userActivationFromPress } from '../core/human-only.ts';
import type {
  ApprovalMode,
  ApprovalRequestView,
  HumanOnlyApi,
  HumanOnlyCalls,
  HumanOnlyFunctionName,
  JobView,
  PressEventLike,
  PrinterSettingsView,
  PrinterView,
  SecretKind,
  SettingsSection,
} from '../core/human-only.ts';
import { asNumber, asString, controlProps, h, hostProps, layoutProps, testIdOf, unwrap, useKit, writable } from './kit.ts';
import type { ViewComponent, ViewProps } from './kit.ts';

const styles = {
  card: { padding: 12, borderRadius: 12, borderWidth: 1, borderColor: '#D0D5DD', backgroundColor: '#FFFFFF', gap: 8 },
  title: { fontSize: 16, fontWeight: '600' },
  detail: { fontSize: 13, color: '#475467' },
  error: { fontSize: 13, color: '#B42318' },
  row: { flexDirection: 'row', alignItems: 'center', gap: 8 },
  option: { padding: 10, borderRadius: 8, borderWidth: 1, borderColor: '#D0D5DD' },
  optionOn: { padding: 10, borderRadius: 8, borderWidth: 2, borderColor: '#1D4ED8' },
  primary: { padding: 12, borderRadius: 8, backgroundColor: '#1D4ED8', alignItems: 'center' },
  secondary: { padding: 12, borderRadius: 8, borderWidth: 1, borderColor: '#D0D5DD', alignItems: 'center' },
  danger: { padding: 12, borderRadius: 8, backgroundColor: '#B42318', alignItems: 'center' },
  buttonText: { color: '#FFFFFF', fontWeight: '600' },
  track: { height: 8, borderRadius: 4, backgroundColor: '#EAECF0', overflow: 'hidden' },
  input: { borderWidth: 1, borderColor: '#D0D5DD', borderRadius: 8, padding: 8, fontSize: 16 },
};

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
            style: on ? styles.optionOn : styles.option,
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
            style: styles.primary,
            onPress: () => void invokeNodeAction(node, 'action', { userActivation: true }).catch(noop),
          },
          h(P.Text as never, { style: styles.buttonText }, actionLabel ?? 'Continue'),
        )
      : null,
  );
};

const PrintProgressView: ViewComponent = ({ node, props }: ViewProps) => {
  const { primitives: P } = useKit();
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
      h(P.View as never, { style: { width: `${percent}%`, height: 8, backgroundColor: '#1D4ED8' } }),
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
  run: <N extends HumanOnlyFunctionName>(event: PressEventLike, name: N, args: HumanOnlyCalls[N], done: string, after?: () => void) => void;
} {
  const { humanOnly } = useKit();
  const [state, setState] = useState<RunState>({ phase: 'idle' });
  const run = <N extends HumanOnlyFunctionName>(
    event: PressEventLike,
    name: N,
    args: HumanOnlyCalls[N],
    done: string,
    after?: () => void,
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
      () => setState({ phase: 'failed', message: 'That did not go through. Try again.' }),
    );
  };
  return { state, run };
}

function Unavailable({ node, props, what }: { node: ComponentNode; props: Record<string, unknown>; what: string }): unknown {
  const { primitives: P } = useKit();
  return h(P.View as never, layoutProps(node, props, styles.card), h(P.Text as never, { style: styles.detail }, `${what} is not available here.`));
}

function Status({ state, error }: { state: RunState; error?: string }): unknown {
  const { primitives: P } = useKit();
  const text = error ?? (state.phase === 'done' || state.phase === 'failed' ? state.message : undefined);
  if (!text) return null;
  return h(
    P.Text as never,
    { style: state.phase === 'failed' || error ? styles.error : styles.detail, accessibilityLiveRegion: 'polite' },
    text,
  );
}

function ActionButton({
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
  return h(
    P.Pressable as never,
    {
      testID,
      role: 'button',
      accessibilityLabel: label,
      accessibilityState: { disabled: !!disabled },
      disabled: !!disabled,
      style: styles[tone],
      onPress,
    },
    h(P.Text as never, { style: tone === 'secondary' ? undefined : styles.buttonText }, label),
  );
}

function Toggle({ testID, label, checked, onChange }: { testID: string; label: string; checked: boolean; onChange: (v: boolean) => void }): unknown {
  const { primitives: P } = useKit();
  return h(
    P.Pressable as never,
    { testID, role: 'checkbox', accessibilityLabel: label, accessibilityState: { checked }, style: styles.row, onPress: () => onChange(!checked) },
    h(P.Text as never, { accessible: false }, checked ? '☑' : '☐'),
    h(P.Text as never, { accessible: false }, label),
  );
}

function idProp(props: Record<string, unknown>, key: string): string | undefined {
  const v = unwrap(props[key]);
  return typeof v === 'string' && v.length > 0 ? v : undefined;
}

const ApprovalCardView: ViewComponent = ({ node, props }: ViewProps) => {
  const { primitives: P, humanOnly } = useKit();
  const id = idProp(props, 'approvalRequestId');
  const request = useApiData<ApprovalRequestView>(id ? api => api.getApprovalRequest(id) : undefined, id ?? '');
  const { state, run } = useHumanOnlyRun();
  const [bedClear, setBedClear] = useState(false);
  if (!humanOnly || !id) return h(Unavailable, { node, props, what: 'Approval' });
  const r = request.data;
  const base = testIdOf(node);
  const pending = r?.status === 'pending' && state.phase !== 'done';
  return h(
    P.View as never,
    layoutProps(node, props, styles.card),
    h(P.Text as never, { style: styles.title, role: 'header' }, r ? `Start “${r.jobName}”?` : 'Print approval'),
    r
      ? h(
          P.Text as never,
          { style: styles.detail },
          [
            r.printerName,
            r.material,
            `nozzle ${r.nozzleTempC} °C, bed ${r.bedTempC} °C`,
            formatDuration(r.estimatedSeconds),
            `asked by ${r.requestedBy}`,
          ]
            .filter(Boolean)
            .join(' · '),
        )
      : null,
    r && r.status !== 'pending' ? h(P.Text as never, { style: styles.detail }, `This request is ${r.status}.`) : null,
    r && pending && r.bedClearRequired
      ? h(Toggle, { testID: `${base}:bed-clear`, label: 'The print bed is clear', checked: bedClear, onChange: setBedClear })
      : null,
    r && pending
      ? h(
          P.View as never,
          { style: styles.row },
          h(ActionButton, {
            testID: `${base}:approve`,
            label: 'Approve and start',
            tone: 'primary',
            disabled: state.phase === 'busy' || (r.bedClearRequired && !bedClear),
            onPress: event =>
              run(event, 'approveJob', { approvalRequestId: id, bedClearConfirmed: r.bedClearRequired ? bedClear : false }, 'Approved.', request.reload),
          }),
          h(ActionButton, {
            testID: `${base}:deny`,
            label: 'Deny',
            tone: 'secondary',
            disabled: state.phase === 'busy',
            onPress: event => run(event, 'denyJob', { approvalRequestId: id }, 'Denied.', request.reload),
          }),
        )
      : null,
    h(Status, { state, error: request.error }),
  );
};

/** The human-only Cancel for one job; also pinned to PrintProgress cards. */
export function CancelJobControl({ jobId, testID }: { jobId: string; testID: string }): unknown {
  const { primitives: P, humanOnly } = useKit();
  const job = useApiData<JobView>(humanOnly ? api => api.getJob(jobId) : undefined, jobId);
  const { state, run } = useHumanOnlyRun();
  if (!humanOnly) return null;
  const name = job.data?.name;
  return h(
    P.View as never,
    { style: { gap: 4 } },
    h(ActionButton, {
      testID,
      label: name ? `Cancel “${name}”` : 'Cancel print',
      tone: 'danger',
      disabled: state.phase === 'busy' || state.phase === 'done',
      onPress: event => run(event, 'cancelJob', { jobId }, 'Cancelled.'),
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
  machine_profile: 'Machine profile',
};

const SettingsCardView: ViewComponent = ({ node, props }: ViewProps) => {
  const { primitives: P, humanOnly } = useKit();
  const printerId = idProp(props, 'printerId');
  const section = idProp(props, 'section') as SettingsSection | undefined;
  const settings = useApiData<PrinterSettingsView>(
    printerId ? api => api.getPrinterSettings(printerId) : undefined,
    printerId ?? '',
  );
  const { state, run } = useHumanOnlyRun();
  const [mode, setMode] = useState<ApprovalMode | undefined>(undefined);
  const [ack, setAck] = useState(false);
  const [nozzle, setNozzle] = useState<string | undefined>(undefined);
  const [bed, setBed] = useState<string | undefined>(undefined);
  // machine_profile: the profile picked, or 'none' ("None of these" opens the safety limits).
  const [profile, setProfile] = useState<string | undefined>(undefined);
  if (!humanOnly || !printerId || (section !== 'approval_mode' && section !== 'safety_limits' && section !== 'machine_profile')) {
    return h(Unavailable, { node, props, what: 'Settings' });
  }
  const s = settings.data;
  const base = testIdOf(node);
  const busy = state.phase === 'busy';
  const shown: SettingsSection = section === 'machine_profile' && profile === 'none' ? 'safety_limits' : section;
  let body: unknown = null;
  if (s && shown === 'machine_profile') {
    const option = (value: string, label: string): unknown =>
      h(
        P.Pressable as never,
        {
          key: value,
          testID: `${base}:profile:${value}`,
          role: 'radio',
          accessibilityLabel: label,
          accessibilityState: { checked: profile === value },
          style: profile === value ? styles.optionOn : styles.option,
          onPress: () => setProfile(value),
        },
        h(P.Text as never, null, label),
      );
    const picked = MACHINE_PROFILES.find(p => p.id === profile);
    body = [
      h(P.View as never, { key: 'profiles', ...controlProps(node, props, { role: 'radiogroup', label: 'Machine profile' }), style: { gap: 6 } }, [
        ...MACHINE_PROFILES.map(p => option(p.id, p.label)),
        option('none', 'None of these'),
      ]),
      h(ActionButton, {
        key: 'save',
        testID: `${base}:save`,
        label: 'Save',
        tone: 'primary',
        disabled: busy || !picked,
        onPress: event => {
          if (!picked) return;
          run(event, 'saveSettings', { printerId, patch: { section: 'machine_profile', profileId: picked.id } }, 'Saved.', settings.reload);
        },
      }),
    ];
  } else if (s && shown === 'approval_mode') {
    const current = mode ?? s.approvalMode;
    const option = (value: ApprovalMode, label: string): unknown =>
      h(
        P.Pressable as never,
        {
          key: value,
          testID: `${base}:mode:${value}`,
          role: 'radio',
          accessibilityLabel: label,
          accessibilityState: { checked: current === value },
          style: current === value ? styles.optionOn : styles.option,
          onPress: () => setMode(value),
        },
        h(P.Text as never, null, label),
      );
    body = [
      h(P.View as never, { key: 'modes', ...controlProps(node, props, { role: 'radiogroup', label: 'Approval mode' }), style: { gap: 6 } }, [
        option('always_ask', 'Always ask me'),
        option('auto_approve', 'Auto-approve'),
      ]),
      current === 'auto_approve'
        ? h(Toggle, {
            key: 'ack',
            testID: `${base}:bed-clear-ack`,
            label: 'I will clear the bed after every print',
            checked: ack,
            onChange: setAck,
          })
        : null,
      current === 'auto_approve' && !s.localAutoApproveAllowed
        ? h(P.Text as never, { key: 'bridge', style: styles.detail }, 'Auto-approve also needs "Allow auto-approve" ticked for this printer in the bridge on its PC.')
        : null,
      h(ActionButton, {
        key: 'save',
        testID: `${base}:save`,
        label: 'Save',
        tone: 'primary',
        disabled: busy || (current === 'auto_approve' && !ack),
        onPress: event =>
          run(
            event,
            'saveSettings',
            { printerId, patch: { section: 'approval_mode', approvalMode: current, standingBedClearAck: current === 'auto_approve' && ack } },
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
      field('nozzle', 'Max nozzle temperature (°C)', nozzleText, setNozzle),
      field('bed', 'Max bed temperature (°C)', bedText, setBed),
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

/** Refab catalog views by component type. */
export const refabViews: Readonly<Record<string, ViewComponent>> = {
  PrinterPicker: PrinterPickerView,
  SliceSummary: SliceSummaryView,
  PrintProgress: PrintProgressView,
  ApprovalCard: ApprovalCardView,
  CancelJobButton: CancelJobButtonView,
  StopPrinterButton: StopPrinterButtonView,
  KillSwitch: KillSwitchView,
  SecureInput: SecureInputView,
  SettingsCard: SettingsCardView,
};
