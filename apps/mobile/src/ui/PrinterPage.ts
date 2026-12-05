// The printer page (app-ui.md, "Printers and the printer page"): a full
// screen for one printer, opened from its chip or from Printers. Back, the
// name (a tap opens Rename, G-01) and the printer's Stop on top; then, each
// only when it applies: its
// status and progress, two big temperature tiles, its controls (M1-18) as
// its state allows, Up next (its running and queued jobs, each with the
// human-only × Cancel), This printer (its profile from the API, each value
// with its source, an agent's value with Undo, `Is this right?` where
// auto-approve needs a person's check, a waiting suggestion, and `Change`,
// which opens the profile form), the Logbook, its approval mode (a
// tap opens its settings), Recent prints, and `Ask about this printer`,
// which only fills the composer. Everything comes from the API the chips
// read; nothing here creates or starts a job, and nothing here sends
// anything to the Assistant.

import { useEffect, useState } from 'react';
import type { HumanOnlyGate, RefabA2uiSession } from '#a2ui';
import type { Proposal } from '@refab/client/api/logbook';
import { POLICY_SETUP_KEYS, proposalByWords, unconfirmedAgentKeys } from '@refab/client/status/logbook';
import type { RefabClient } from '../api/client.ts';
import { RefabApiError } from '../api/client.ts';
import type { PrinterProfile, PrinterRecord, PrinterSettingsDoc } from '../api/types.ts';
import { readPrinterProfile } from '../status/profile.ts';
import type { ProfileFact } from '../status/profile.ts';
import { leftLabel } from '../status/strip.ts';
import type { HeaterReading, StripItem } from '../status/strip.ts';
import { SPACE, useTheme } from '../theme/index.ts';
import { ControlRow } from './Controls.ts';
import type { ControlTarget } from './Controls.ts';
import type { HeaderChip } from './Header.ts';
import { PrinterJobs, RecentPrints } from './Jobs.ts';
import { BottomSheet, Button, GroupLabel, h, LinkRow, Mark, Screen, usePlatform } from './kit.ts';
import { LogbookPart } from './Logbook.ts';
import { ProfileRows } from './Profile.ts';
import { StopButton } from './Safety.ts';

/** The composer text `Ask about this printer` puts in. */
export function askAbout(name: string): string {
  return `${name}: `;
}

/** What to check when a printer is offline: one line. */
export const OFFLINE_HINT = 'Check that the printer is on and plugged in, and that Refab is running on the PC.';

function TempTile({ testID, label, reading }: { testID: string; label: string; reading?: HeaterReading }): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const { styles: s } = useTheme();
  return h(
    P.View as never,
    {
      testID,
      style: { ...s.tile, flex: 1 },
      accessibilityLabel: reading ? `${label} ${reading.actual} degrees${reading.target ? `, target ${reading.target}` : ', off'}` : `${label}: no reading`,
    },
    h(P.Text as never, { style: s.secondary }, label),
    h(P.Text as never, { style: s.big }, reading ? `${reading.actual}°` : '–'),
    h(P.Text as never, { style: s.meta }, reading?.target ? `of ${reading.target}°` : 'Off'),
  );
}

/**
 * The printer's effective profile (`GET /v1/printers/{printer_id}/profile`),
 * read again on each refresh of the frame; a read that fails keeps the last.
 */
function usePrinterProfile(client: RefabClient, printerId: string, tick: number): PrinterProfile | undefined {
  const [profile, setProfile] = useState<{ printerId: string; profile: PrinterProfile } | undefined>(undefined);
  useEffect(() => {
    let live = true;
    client.getPrinterProfile(printerId).then(
      p => live && setProfile({ printerId, profile: p }),
      () => undefined,
    );
    return () => {
      live = false;
    };
  }, [client, printerId, tick]);
  return profile?.printerId === printerId ? profile.profile : undefined;
}

/** The waiting proposals for this printer (`GET /v1/settings/proposals?printer_id=`), read on each refresh; a read that fails keeps the last. */
function usePrinterProposals(client: RefabClient, printerId: string, tick: number): Proposal[] {
  const [state, setState] = useState<{ printerId: string; proposals: Proposal[] } | undefined>(undefined);
  useEffect(() => {
    let live = true;
    client.listProposals({ printerId }).then(
      proposals => live && setState({ printerId, proposals: proposals.filter(p => p.state === 'waiting') }),
      () => undefined,
    );
    return () => {
      live = false;
    };
  }, [client, printerId, tick]);
  return state?.printerId === printerId ? state.proposals : [];
}

/** A person's tap on the page's own settings controls (Undo, `Is this right?`): what it said, in one line. */
function useTap(onChanged: () => void): { said?: { id: string; text: string; error: boolean }; busy: boolean; run: (id: string, request: () => Promise<unknown>, done: string) => void } {
  const [said, setSaid] = useState<{ id: string; text: string; error: boolean } | undefined>(undefined);
  const [busy, setBusy] = useState(false);
  const run = (id: string, request: () => Promise<unknown>, done: string): void => {
    if (busy) return;
    setBusy(true);
    setSaid(undefined);
    request().then(
      () => {
        setBusy(false);
        setSaid({ id, text: done, error: false });
        onChanged();
      },
      (e: unknown) => {
        setBusy(false);
        const text =
          e instanceof RefabApiError && e.code === 'changed_since'
            ? 'That value changed since, so it was not undone.'
            : e instanceof RefabApiError && e.code === 'version_conflict'
              ? 'The settings changed. Look again and tap once more.'
              : e instanceof Error
                ? e.message
                : 'That did not go through. Try again.';
        setSaid({ id, text, error: true });
      },
    );
  };
  return { said, busy, run };
}

/** The longest printer name the server takes (printers-api.md). */
export const NAME_MAX = 64;

/** Can `text` be saved as a printer's name: 1 to 64 characters once trimmed? */
export function nameSavable(text: string): boolean {
  const n = [...text.trim()].length;
  return n >= 1 && n <= NAME_MAX;
}

/**
 * Rename (app-ui.md, "The printer page"; G-01): the name in a field, and
 * `Save`, the person's own tap, which sends `PATCH /v1/printers/{printer_id}`
 * once. A refusal shows the server's words and keeps the sheet.
 */
function RenameSheet({
  base,
  client,
  printerId,
  name,
  onClose,
  onRenamed,
}: {
  base: string;
  client: RefabClient;
  printerId: string;
  name: string;
  onClose: () => void;
  onRenamed: () => void;
}): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const { styles: s } = useTheme();
  const [text, setText] = useState(name);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | undefined>(undefined);
  const id = `${base}:rename`;
  const save = (): void => {
    if (busy || !nameSavable(text)) return;
    setBusy(true);
    setError(undefined);
    client.renamePrinter(printerId, text.trim()).then(
      () => {
        setBusy(false);
        onRenamed();
      },
      (e: unknown) => {
        setBusy(false);
        setError(e instanceof Error && e.message ? e.message : 'That did not go through. Try again.');
      },
    );
  };
  return h(
    BottomSheet,
    { testID: id, title: 'Rename', onClose },
    h(P.TextInput as never, {
      testID: `${id}:name`,
      accessibilityLabel: 'Printer name',
      value: text,
      onChangeText: setText,
      maxLength: NAME_MAX,
      autoFocus: true,
      style: s.input,
    }),
    error ? h(P.Text as never, { testID: `${id}:error`, style: s.error, accessibilityLiveRegion: 'polite' }, error) : null,
    h(
      P.View as never,
      { style: { ...s.inline, gap: SPACE.m } },
      h(Button, { testID: `${id}:cancel`, label: 'Cancel', tone: 'secondary', grow: true, onPress: onClose }),
      h(Button, { testID: `${id}:save`, label: 'Save', tone: 'primary', grow: true, disabled: busy || !nameSavable(text), onPress: save }),
    ),
  );
}

export function PrinterPage({
  gate,
  client,
  session,
  item,
  chip,
  printer,
  target,
  tick,
  nowS,
  onBack,
  onChanged,
  onSettings,
  onProfile,
  onProposal,
  onLogbook,
  onAsk,
  settings,
}: {
  gate: HumanOnlyGate;
  client: RefabClient;
  session: RefabA2uiSession;
  item: StripItem;
  /** The chip's word and mark, with `Needs you` for a job waiting here. */
  chip: HeaderChip;
  printer: PrinterRecord | undefined;
  target: ControlTarget | undefined;
  /** Changes on each frame refresh: the jobs are read again. */
  tick: number;
  nowS: number;
  onBack: () => void;
  onChanged: () => void;
  onSettings: () => void;
  /** `Change` under This printer: the profile form. */
  onProfile: () => void;
  /** A waiting suggestion: its SettingsCard proposal view. */
  onProposal: (proposalId: string) => void;
  /** The logbook's `See all`. */
  onLogbook: () => void;
  onAsk: () => void;
  /** The printer's settings document as the frame last read it (its marks and approval mode). */
  settings?: PrinterSettingsDoc;
}): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const { styles: s } = useTheme();
  const base = `printer:${item.printerId}`;
  const job = target?.job;
  const running = target?.printer === 'printing' || target?.printer === 'paused';
  const pct = item.progressPct !== undefined ? Math.round(item.progressPct) : undefined;
  const profile = usePrinterProfile(client, item.printerId, tick);
  const facts = printer ? readPrinterProfile(printer, profile, settings?.marks) : [];
  const proposals = usePrinterProposals(client, item.printerId, tick);
  const tap = useTap(onChanged);
  const [renaming, setRenaming] = useState(false);
  // Under auto-approve, a nozzle or loaded material an agent set waits for a person's check (safety-policy.md, "Setting classes").
  const toCheck = settings?.resolved.approval_mode === 'auto_approve' ? unconfirmedAgentKeys(settings.marks, POLICY_SETUP_KEYS) : [];
  const said = (id: string): ReturnType<typeof h> | null =>
    tap.said?.id === id ? h(P.Text as never, { testID: `${id}:said`, style: tap.said.error ? s.error : s.meta, accessibilityLiveRegion: 'polite' }, tap.said.text) : null;
  // Under a value an agent set: its change's Undo, one tap (a change by the person).
  const undoUnder = (fact: ProfileFact): ReturnType<typeof h> | null => {
    if (fact.agent?.kind !== 'told' || !fact.keys || !settings?.marks) return null;
    const versions = [...new Set(fact.keys.map(k => settings.marks?.[k]?.version).filter((v): v is number => typeof v === 'number' && v > 0))];
    if (versions.length === 0) return null;
    const id = `${base}:profile:${fact.id}`;
    return h(
      P.View as never,
      { style: { gap: SPACE.xs, alignItems: 'flex-end' } },
      versions.map(v =>
        h(Button, {
          key: v,
          testID: `${id}:undo:${v}`,
          label: 'Undo',
          tone: 'secondary',
          compact: true,
          disabled: tap.busy,
          accessibilityLabel: `Undo ${fact.label}`,
          onPress: () => tap.run(id, () => client.undoPrinterVersion(item.printerId, v), 'Undone.'),
        }),
      ),
      said(id),
    );
  };
  const offline = item.mark === 'offline';
  const progressLine = [item.layer !== undefined ? `Layer ${item.layer}` : undefined, leftLabel(item.etaS)].filter(Boolean).join(' · ');

  return h(
    Screen,
    {
      testID: base,
      title: item.name,
      onBack,
      // A tap on the name opens Rename (G-01).
      onTitle: { testID: `${base}:rename`, label: `Rename ${item.name}`, onPress: () => setRenaming(true) },
      // Stop is always on the printer's page, whatever its state (human-only, one tap).
      right: h(StopButton, { gate, printerId: item.printerId, name: item.name, short: true, compact: true, onDone: onChanged }),
    },
    renaming
      ? h(RenameSheet, {
          base,
          client,
          printerId: item.printerId,
          name: item.name,
          onClose: () => setRenaming(false),
          onRenamed: () => {
            setRenaming(false);
            onChanged();
          },
        })
      : null,
    // 1. Status
    h(
      P.View as never,
      { testID: `${base}:status`, style: { gap: SPACE.s } },
      h(
        P.View as never,
        { style: s.inline },
        h(Mark, { mark: chip.mark, progressPct: item.progressPct }),
        h(P.Text as never, { testID: `${base}:state`, style: { ...s.strong, flex: 1 } }, running && job ? `${item.stateLabel} · ${job.name}` : item.stateLabel),
      ),
      running && pct !== undefined
        ? h(
            P.View as never,
            { style: { gap: SPACE.s } },
            h(
              P.View as never,
              { testID: `${base}:progress`, role: 'progressbar', accessibilityValue: { min: 0, max: 100, now: pct }, style: s.track },
              h(P.View as never, { style: { ...s.fill, width: `${pct}%` } }),
            ),
            h(
              P.View as never,
              { style: { ...s.inline, justifyContent: 'space-between' } },
              h(P.Text as never, { testID: `${base}:pct`, style: s.secondary }, `${pct}%`),
              progressLine ? h(P.Text as never, { style: s.secondary }, progressLine) : null,
            ),
          )
        : null,
      offline ? h(P.Text as never, { testID: `${base}:last-seen`, style: s.secondary }, item.lastSeenLabel) : null,
      offline ? h(P.Text as never, { testID: `${base}:hint`, style: s.secondary }, OFFLINE_HINT) : null,
    ),
    // 2. Temperatures
    item.nozzle || item.bed
      ? h(
          P.View as never,
          { testID: `${base}:temps`, style: { flexDirection: 'row', gap: SPACE.m }, accessibilityLabel: item.temps },
          h(TempTile, { testID: `${base}:temp:nozzle`, label: 'Nozzle', reading: item.nozzle }),
          h(TempTile, { testID: `${base}:temp:bed`, label: 'Bed', reading: item.bed }),
        )
      : null,
    // 3. Controls
    target ? h(ControlRow, { client, target, onChanged }) : null,
    // 4. Up next
    h(PrinterJobs, { client, session, printerId: item.printerId, progressPct: item.progressPct, runningInStatus: running ? job?.jobId : undefined, tick, nowS }),
    // 5. This printer: the effective profile with each value's source, and Change (the profile form)
    facts.length > 0
      ? h(
          P.View as never,
          { testID: `${base}:profile` },
          h(GroupLabel, { text: 'This printer' }),
          h(ProfileRows, { base: `${base}:profile`, facts, under: undoUnder }),
          toCheck.length > 0 && settings
            ? h(
                P.View as never,
                { testID: `${base}:profile:check`, style: { gap: SPACE.xs } },
                h(
                  P.View as never,
                  { style: { ...s.inline, gap: SPACE.m } },
                  h(P.Text as never, { style: { ...s.strong, flex: 1 } }, 'Is this right?'),
                  h(Button, {
                    testID: `${base}:profile:confirm`,
                    label: 'Yes',
                    tone: 'secondary',
                    compact: true,
                    disabled: tap.busy,
                    accessibilityLabel: 'Yes, the nozzle and material are right',
                    onPress: () => tap.run(`${base}:profile:check`, () => client.confirmPrinterValues(item.printerId, { keys: toCheck, version: settings.version }), 'Thanks.'),
                  }),
                ),
                h(P.Text as never, { style: s.meta }, 'Auto-approve asks you until you check these.'),
                said(`${base}:profile:check`),
              )
            : null,
          proposals.map(p =>
            h(LinkRow, { key: p.proposal_id, testID: `${base}:proposal:${p.proposal_id}`, icon: 'settings', label: 'Suggested change', detail: proposalByWords(p), onPress: () => onProposal(p.proposal_id) }),
          ),
          h(Button, { testID: `${base}:profile:change`, label: 'Change', tone: 'secondary', compact: true, onPress: onProfile }),
        )
      : null,
    // 6. Logbook
    h(LogbookPart, { client, printerId: item.printerId, tick, nowS, onSeeAll: onLogbook, onChanged }),
    // 6. Approvals
    h(LinkRow, { testID: `${base}:settings`, icon: 'settings', label: 'Before each print', detail: item.approvalLabel, onPress: onSettings }),
    // 7. Recent prints
    h(RecentPrints, { client, printerId: item.printerId, tick, nowS }),
    // 8. Ask: fills the composer, sends nothing
    h(LinkRow, { testID: `${base}:ask`, icon: 'chat', label: 'Ask about this printer', last: true, onPress: onAsk }),
  );
}
