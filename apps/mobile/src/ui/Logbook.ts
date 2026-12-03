// The printer's logbook on the phone (app-ui.md, "Printers and the printer
// page", part 6; printer-logbook.md; ADR-0037): the reminders due, the
// latest five entries, each one line with its kind, text, when and source,
// its set-up changes with Undo, and an open `Did you…?` with Yes and No;
// then `Log a change` (one-tap kinds, an optional line, `Earlier…`, Save)
// and `See all` (the whole logbook with kind and source filters). A long
// press on an entry offers Edit and Delete.
//
// Every tap here is the person's own request to the PC's API with the
// phone's credential. Nothing in the logbook sends anything to the
// Assistant, and an entry's text is shown as data, never acted on.

import { useEffect, useState } from 'react';
import type { PrinterId } from '@refab/protocol';
import type { RefabClient } from '../api/client.ts';
import { RefabApiError } from '../api/client.ts';
import type { LogEntry, LogFilter, LogKind, LogPage, LogSource } from '@refab/client/api/logbook';
import {
  deleteAsksFirst,
  dueLines,
  KIND_WORDS,
  logLine,
  PAGE_ENTRIES,
  PICKABLE_KINDS,
  SOURCE_FILTER_WORDS,
} from '@refab/client/status/logbook';
import { pressable, SPACE, TOUCH, useTheme } from '../theme/index.ts';
import { BottomSheet, Button, GroupLabel, h, usePlatform } from './kit.ts';

type PickableKind = Exclude<LogKind, 'setup_changed'>;

/** `GET /v1/printers/{printer_id}/log`, read on open and again whenever `tick` or the filter changes; a read that fails keeps the last. */
function usePrinterLog(client: RefabClient, printerId: PrinterId, tick: number, filter: LogFilter): { page?: LogPage; failed: boolean; reload: () => void } {
  const [state, setState] = useState<{ key: string; page?: LogPage; failed: boolean }>({ key: '', failed: false });
  const [round, setRound] = useState(0);
  const key = `${printerId}|${JSON.stringify(filter)}`;
  useEffect(() => {
    let live = true;
    client.getPrinterLog(printerId, filter).then(
      page => live && setState({ key, page, failed: false }),
      () => live && setState(s => ({ ...s, key, failed: true })),
    );
    return () => {
      live = false;
    };
  }, [client, key, tick, round]);
  return { page: state.key === key ? state.page : undefined, failed: state.failed, reload: () => setRound(r => r + 1) };
}

/** A refusal in one line: the server's words where it gave some, else a plain line. */
function refusalWords(e: unknown): string {
  if (e instanceof RefabApiError) {
    if (e.code === 'changed_since') return 'That value changed since, so it was not undone.';
    if (e.code === 'already_undone') return 'That change was already undone.';
    return e.message;
  }
  return e instanceof Error ? e.message : 'That did not go through. Try again.';
}

/**
 * One entry: its kind and text, when and who, its changes with Undo, and
 * an open question with Yes and No. A long press opens Edit and Delete.
 */
function EntryRow({
  client,
  printerId,
  base,
  entry,
  nowS,
  last,
  onChanged,
  onEdit,
}: {
  client: RefabClient;
  printerId: PrinterId;
  base: string;
  entry: LogEntry;
  nowS: number;
  last?: boolean;
  onChanged: () => void;
  onEdit: (entry: LogEntry) => void;
}): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const { styles: s } = useTheme();
  const [busy, setBusy] = useState(false);
  const [said, setSaid] = useState<{ text: string; error: boolean } | undefined>(undefined);
  const line = logLine(entry, nowS);
  const id = `${base}:${entry.entry_id}`;
  const act = (request: () => Promise<unknown>, done: string): void => {
    if (busy) return;
    setBusy(true);
    setSaid(undefined);
    request().then(
      () => {
        setBusy(false);
        setSaid({ text: done, error: false });
        onChanged();
      },
      (e: unknown) => {
        setBusy(false);
        setSaid({ text: refusalWords(e), error: true });
      },
    );
  };
  return h(
    P.View as never,
    { style: { gap: SPACE.s, paddingVertical: SPACE.s, ...(last ? {} : { borderBottomWidth: 1, borderColor: s.hairline.backgroundColor }) } },
    h(
      P.Pressable as never,
      {
        testID: id,
        accessibilityLabel: [line.kind, line.text, line.meta].filter(Boolean).join(', '),
        accessibilityHint: 'Long press to edit or delete',
        accessibilityActions: [{ name: 'longpress', label: 'Edit or delete' }],
        onAccessibilityAction: () => onEdit(entry),
        onLongPress: () => onEdit(entry),
        delayLongPress: 400,
        style: pressable({ minHeight: TOUCH.min, gap: 2, justifyContent: 'center' }),
      },
      h(P.Text as never, { style: s.body }, line.text ? `${line.kind} · ${line.text}` : line.kind),
      h(P.Text as never, { testID: `${id}:meta`, style: s.meta }, line.meta),
    ),
    // The set-up changes the entry caused, each version with its Undo while not undone.
    line.changes.map(c =>
      h(
        P.View as never,
        { key: c.version, testID: `${id}:change:${c.version}`, style: { ...s.inline, gap: SPACE.m } },
        h(P.Text as never, { style: { ...s.secondary, flex: 1 } }, c.undone ? `${c.lines.join(', ')} · Undone` : c.lines.join(', ')),
        c.undone
          ? null
          : h(Button, {
              testID: `${id}:undo:${c.version}`,
              label: 'Undo',
              tone: 'secondary',
              compact: true,
              disabled: busy,
              accessibilityLabel: `Undo ${c.lines.join(', ')}`,
              onPress: () => act(() => client.undoPrinterVersion(printerId, c.version), 'Undone.'),
            }),
      ),
    ),
    // An open question, answered with a tap.
    line.question
      ? h(
          P.View as never,
          { testID: `${id}:question`, style: { ...s.inline, gap: SPACE.m } },
          h(P.Text as never, { style: { ...s.strong, flex: 1 } }, line.question),
          h(Button, { testID: `${id}:no`, label: 'No', tone: 'secondary', compact: true, disabled: busy, onPress: () => act(() => client.answerLogEntry(printerId, entry.entry_id, 'no'), 'Noted.') }),
          h(Button, { testID: `${id}:yes`, label: 'Yes', tone: 'secondary', compact: true, disabled: busy, onPress: () => act(() => client.answerLogEntry(printerId, entry.entry_id, 'yes'), 'Noted.') }),
        )
      : null,
    said ? h(P.Text as never, { testID: `${id}:said`, style: said.error ? s.error : s.meta, accessibilityLiveRegion: 'polite' }, said.text) : null,
  );
}

/** The one-tap kinds, as pills; `on` is the chosen one. */
function KindChoices({ base, on, onPick }: { base: string; on: PickableKind | undefined; onPick: (k: PickableKind) => void }): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const { styles: s } = useTheme();
  return h(
    P.View as never,
    { role: 'radiogroup', accessibilityLabel: 'What did you do?', style: { flexDirection: 'row', flexWrap: 'wrap', gap: SPACE.s } },
    PICKABLE_KINDS.map(k =>
      h(
        P.Pressable as never,
        {
          key: k,
          testID: `${base}:kind:${k}`,
          role: 'radio',
          accessibilityLabel: KIND_WORDS[k],
          accessibilityState: { checked: on === k },
          style: pressable(on === k ? s.optionOn : s.option),
          onPress: () => onPick(k),
        },
        h(P.Text as never, { style: s.body }, KIND_WORDS[k]),
      ),
    ),
  );
}

/** `Earlier…`: how long ago, from a few one-tap choices. */
export const EARLIER: readonly { id: string; label: string; agoS: number }[] = [
  { id: '1h', label: 'An hour ago', agoS: 3600 },
  { id: '1d', label: 'Yesterday', agoS: 86400 },
  { id: '2d', label: '2 days ago', agoS: 2 * 86400 },
  { id: '1w', label: 'A week ago', agoS: 7 * 86400 },
];

const LINE_HINT = 'Not for passwords or codes.';

/**
 * `Log a change`: a kind (one tap), an optional line, `Earlier…` for
 * another time, and Save: one `POST /v1/printers/{printer_id}/log`, the
 * person's own entry.
 */
function LogChangeSheet({ client, printerId, nowS, onClose, onSaved }: { client: RefabClient; printerId: PrinterId; nowS: number; onClose: () => void; onSaved: () => void }): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const { styles: s } = useTheme();
  const [kind, setKind] = useState<PickableKind | undefined>(undefined);
  const [text, setText] = useState('');
  const [earlier, setEarlier] = useState(false);
  const [when, setWhen] = useState<string | undefined>(undefined);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | undefined>(undefined);
  const base = 'log-change';
  const save = (): void => {
    if (!kind || busy) return;
    const ago = EARLIER.find(e => e.id === when)?.agoS;
    const line = text.trim();
    setBusy(true);
    setError(undefined);
    client
      .addLogEntry(printerId, { kind, ...(line ? { text: line } : {}), ...(ago !== undefined ? { at: nowS - ago } : {}) })
      .then(
        () => {
          setBusy(false);
          onSaved();
        },
        (e: unknown) => {
          setBusy(false);
          setError(refusalWords(e));
        },
      );
  };
  return h(
    BottomSheet,
    { testID: base, title: 'Log a change', onClose },
    h(KindChoices, { base, on: kind, onPick: setKind }),
    h(P.TextInput as never, {
      testID: `${base}:text`,
      accessibilityLabel: 'A line about it (optional)',
      placeholder: 'A line about it (optional)',
      value: text,
      maxLength: 500,
      onChangeText: setText,
      style: s.input,
    }),
    h(P.Text as never, { style: s.meta }, LINE_HINT),
    earlier
      ? h(
          P.View as never,
          { role: 'radiogroup', accessibilityLabel: 'When', style: { flexDirection: 'row', flexWrap: 'wrap', gap: SPACE.s } },
          EARLIER.map(e =>
            h(
              P.Pressable as never,
              {
                key: e.id,
                testID: `${base}:when:${e.id}`,
                role: 'radio',
                accessibilityLabel: e.label,
                accessibilityState: { checked: when === e.id },
                style: pressable(when === e.id ? s.optionOn : s.option),
                onPress: () => setWhen(when === e.id ? undefined : e.id),
              },
              h(P.Text as never, { style: s.body }, e.label),
            ),
          ),
        )
      : h(Button, { testID: `${base}:earlier`, label: 'Earlier…', tone: 'secondary', compact: true, onPress: () => setEarlier(true) }),
    error ? h(P.Text as never, { testID: `${base}:error`, style: s.error, accessibilityLiveRegion: 'polite' }, error) : null,
    h(Button, { testID: `${base}:save`, label: 'Save', tone: 'primary', disabled: !kind || busy, onPress: save }),
  );
}

/**
 * Edit and Delete for one entry (a long press): its kind and line, saved as
 * one `PATCH`; Delete asks first when the entry lists changes not undone,
 * and never undoes them.
 */
function EditEntrySheet({
  client,
  printerId,
  entry,
  onClose,
  onDone,
}: {
  client: RefabClient;
  printerId: PrinterId;
  entry: LogEntry;
  onClose: () => void;
  onDone: () => void;
}): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const { styles: s } = useTheme();
  const [kind, setKind] = useState<PickableKind | undefined>(entry.kind === 'setup_changed' ? undefined : entry.kind);
  const [text, setText] = useState(entry.text);
  const [confirming, setConfirming] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | undefined>(undefined);
  const base = 'log-entry';
  const run = (request: () => Promise<unknown>): void => {
    if (busy) return;
    setBusy(true);
    setError(undefined);
    request().then(
      () => {
        setBusy(false);
        onDone();
      },
      (e: unknown) => {
        setBusy(false);
        setError(refusalWords(e));
      },
    );
  };
  const changed = (kind !== undefined && kind !== entry.kind) || text.trim() !== entry.text;
  const save = (): void =>
    run(() =>
      client.editLogEntry(printerId, entry.entry_id, {
        ...(kind !== undefined && kind !== entry.kind ? { kind } : {}),
        ...(text.trim() !== entry.text ? { text: text.trim() } : {}),
      }),
    );
  const remove = (): void => {
    if (deleteAsksFirst(entry) && !confirming) {
      setConfirming(true);
      return;
    }
    run(() => client.deleteLogEntry(printerId, entry.entry_id));
  };
  return h(
    BottomSheet,
    { testID: base, title: 'Edit entry', onClose },
    h(KindChoices, { base, on: kind, onPick: setKind }),
    h(P.TextInput as never, {
      testID: `${base}:text`,
      accessibilityLabel: 'A line about it',
      value: text,
      maxLength: 500,
      onChangeText: setText,
      style: s.input,
    }),
    h(P.Text as never, { style: s.meta }, LINE_HINT),
    confirming
      ? h(P.Text as never, { testID: `${base}:asks`, style: s.body }, 'Its set-up changes stay as they are. Undo them first if you want them gone.')
      : null,
    error ? h(P.Text as never, { testID: `${base}:error`, style: s.error, accessibilityLiveRegion: 'polite' }, error) : null,
    h(
      P.View as never,
      { style: { ...s.inline, gap: SPACE.m } },
      h(Button, { testID: `${base}:delete`, label: confirming ? 'Delete anyway' : 'Delete', tone: 'secondary', grow: true, disabled: busy, onPress: remove }),
      h(Button, { testID: `${base}:save`, label: 'Save', tone: 'primary', grow: true, disabled: busy || !changed, onPress: save }),
    ),
  );
}

/** Entries with their sheets: `Log a change` and the long press's Edit. */
function useSheets(): {
  sheet: { kind: 'add' } | { kind: 'edit'; entry: LogEntry } | undefined;
  open: (s: { kind: 'add' } | { kind: 'edit'; entry: LogEntry }) => void;
  close: () => void;
} {
  const [sheet, setSheet] = useState<{ kind: 'add' } | { kind: 'edit'; entry: LogEntry } | undefined>(undefined);
  return { sheet, open: setSheet, close: () => setSheet(undefined) };
}

/**
 * Part 6 of the printer page: the reminders due first, the latest five
 * entries, then `Log a change` and `See all`.
 */
export function LogbookPart({
  client,
  printerId,
  tick,
  nowS,
  onSeeAll,
  onChanged,
}: {
  client: RefabClient;
  printerId: PrinterId;
  tick: number;
  nowS: number;
  onSeeAll: () => void;
  /** A change here may change the printer's settings (Undo): the frame reads them again. */
  onChanged: () => void;
}): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const { styles: s } = useTheme();
  const base = `printer:${printerId}:log`;
  const log = usePrinterLog(client, printerId, tick, { limit: PAGE_ENTRIES });
  const { sheet, open, close } = useSheets();
  const changed = (): void => {
    log.reload();
    onChanged();
  };
  const page = log.page;
  const entries = page?.entries.slice(0, PAGE_ENTRIES) ?? [];
  return h(
    P.View as never,
    { testID: base, style: { gap: SPACE.s } },
    h(GroupLabel, { text: 'Logbook' }),
    page
      ? dueLines(page).map((d, i) =>
          h(
            P.View as never,
            { key: d, testID: `${base}:due:${i}`, style: { ...s.notice } },
            h(P.Text as never, { style: s.strong }, d),
          ),
        )
      : null,
    page && entries.length === 0 ? h(P.Text as never, { testID: `${base}:empty`, style: s.secondary }, 'Nothing logged yet') : null,
    !page && log.failed ? h(P.Text as never, { style: s.secondary }, 'The logbook could not be read.') : null,
    entries.map((e, i) =>
      h(EntryRow, {
        key: e.entry_id,
        client,
        printerId,
        base,
        entry: e,
        nowS,
        last: i === entries.length - 1,
        onChanged: changed,
        onEdit: entry => open({ kind: 'edit', entry }),
      }),
    ),
    h(
      P.View as never,
      { style: { ...s.inline, gap: SPACE.m } },
      h(Button, { testID: `${base}:add`, label: 'Log a change', tone: 'secondary', icon: 'plus', compact: true, grow: true, onPress: () => open({ kind: 'add' }) }),
      page && page.entries.length > 0
        ? h(Button, { testID: `${base}:see-all`, label: 'See all', tone: 'secondary', compact: true, grow: true, onPress: onSeeAll })
        : null,
    ),
    sheet?.kind === 'add'
      ? h(LogChangeSheet, {
          client,
          printerId,
          nowS,
          onClose: close,
          onSaved: () => {
            close();
            changed();
          },
        })
      : null,
    sheet?.kind === 'edit'
      ? h(EditEntrySheet, {
          client,
          printerId,
          entry: sheet.entry,
          onClose: close,
          onDone: () => {
            close();
            changed();
          },
        })
      : null,
  );
}

const FILTER_SOURCES: readonly LogSource[] = ['person', 'told', 'detected', 'suggested'];

/** `See all`: the whole logbook, newest first, with kind and source filters and `Show more`. */
export function LogbookBody({ client, printerId, tick, nowS, onChanged }: { client: RefabClient; printerId: PrinterId; tick: number; nowS: number; onChanged: () => void }): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const { styles: s } = useTheme();
  const base = `logbook:${printerId}`;
  const [kind, setKind] = useState<LogKind | undefined>(undefined);
  const [source, setSource] = useState<LogSource | undefined>(undefined);
  const [limit, setLimit] = useState(50);
  const log = usePrinterLog(client, printerId, tick, { ...(kind ? { kinds: [kind] } : {}), ...(source ? { sources: [source] } : {}), limit });
  const { sheet, open, close } = useSheets();
  const changed = (): void => {
    log.reload();
    onChanged();
  };
  const chip = (id: string, label: string, on: boolean, onPress: () => void): ReturnType<typeof h> =>
    h(
      P.Pressable as never,
      { key: id, testID: `${base}:filter:${id}`, role: 'radio', accessibilityLabel: label, accessibilityState: { checked: on }, style: pressable(on ? s.optionOn : s.option), onPress },
      h(P.Text as never, { style: s.body }, label),
    );
  const entries = log.page?.entries ?? [];
  return h(
    P.View as never,
    { testID: base, style: { gap: SPACE.m } },
    h(
      P.ScrollView as never,
      { horizontal: true, contentContainerStyle: { gap: SPACE.s }, accessibilityLabel: 'Who' },
      chip('source:all', 'Everyone', source === undefined, () => setSource(undefined)),
      FILTER_SOURCES.map(x => chip(`source:${x}`, SOURCE_FILTER_WORDS[x], source === x, () => setSource(source === x ? undefined : x))),
    ),
    h(
      P.ScrollView as never,
      { horizontal: true, contentContainerStyle: { gap: SPACE.s }, accessibilityLabel: 'What' },
      chip('kind:all', 'Everything', kind === undefined, () => setKind(undefined)),
      [...PICKABLE_KINDS, 'setup_changed' as const].map(k => chip(`kind:${k}`, KIND_WORDS[k], kind === k, () => setKind(kind === k ? undefined : k))),
    ),
    log.page && entries.length === 0 ? h(P.Text as never, { testID: `${base}:empty`, style: s.secondary }, 'Nothing logged here') : null,
    entries.map((e, i) =>
      h(EntryRow, { key: e.entry_id, client, printerId, base, entry: e, nowS, last: i === entries.length - 1, onChanged: changed, onEdit: entry => open({ kind: 'edit', entry }) }),
    ),
    log.page?.next_before && limit < 200 ? h(Button, { testID: `${base}:more`, label: 'Show more', tone: 'secondary', compact: true, onPress: () => setLimit(200) }) : null,
    sheet?.kind === 'edit'
      ? h(EditEntrySheet, {
          client,
          printerId,
          entry: sheet.entry,
          onClose: close,
          onDone: () => {
            close();
            changed();
          },
        })
      : null,
  );
}
