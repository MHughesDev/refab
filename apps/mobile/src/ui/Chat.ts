// The Assistant chat (ADR-0021), the home screen (ADR-0029, app-ui.md): the
// person's messages, the Assistant's replies, and the A2UI cards it places,
// drawn by the M1-15 renderer. Above it, the in-app events while the app is
// open (ADR-0028: no push), with the approval and bed-clear cards they call
// for. An empty conversation shows a heading, one muted line and three
// suggestions that only fill the composer. Above the composer, the pinned
// approval card while a print waits for this person. The composer's text
// belongs to the home screen, so a suggestion or `Ask about this printer`
// can fill it; only Send sends it. When the Assistant is off (ADR-0038,
// the provider `none`), a short notice takes the composer's place and
// points to the Windows app, where an agent on the PC is connected; when it
// cannot answer, one line says why with the one button that fixes it.
//
// Agent cards answer the Assistant over the app socket. Human-only cards
// (approval, cancel, stop, kill switch, secure input, settings) are filled
// from the API by ID and their taps go to the API, never to the Assistant.

import { useContext, useState } from 'react';
import type { ReactNode } from 'react';
import { AWAY_BED_CLEAR_TEXT, AwayFromHomeContext, RefabSurfaceView, userActivationFromPress } from '#a2ui';
import type { RefabClient } from '../api/client.ts';
import type { AppEvent } from '../api/pending.ts';
import { ASSISTANT_OFF_HEADING, ASSISTANT_OFF_LINE, chatNoticeButton } from '@refab/client/assistant/settings';
import { degradedNotice } from '../assistant/link.ts';
import type { AppLink, ChatEntry, LinkSnapshot } from '../assistant/link.ts';
import type { Suggestion } from '../status/frame.ts';
import { pressable, RADIUS, SPACE, TOUCH, useTheme } from '../theme/index.ts';
import { Icon } from '../theme/icons.ts';
import { Button, Checkbox, h, IconButton, Notice, usePlatform } from './kit.ts';
import { LocalCardView } from './local-cards.ts';

/** The empty conversation's heading and its one line (app-ui.md). */
export const EMPTY_CHAT_HEADING = 'What shall we make?';
export const EMPTY_CHAT_LINE = 'Print a file, fix a broken part, or ask about your printers.';

/** Bed-clear at start time (ADR-0015): a person confirms it, here or in the tray. */
function BedClearPrompt({ client, jobId }: { client: RefabClient; jobId: string }): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const { styles: s } = useTheme();
  const [clear, setClear] = useState(false);
  const [state, setState] = useState<{ phase: 'idle' | 'busy' | 'done' | 'failed'; text?: string }>({ phase: 'idle' });
  const away = useContext(AwayFromHomeContext);
  return h(
    P.View as never,
    { testID: `bed-clear:${jobId}`, style: { gap: SPACE.s } },
    away ? h(P.Text as never, { testID: `bed-clear:${jobId}:away`, style: s.secondaryStrong }, AWAY_BED_CLEAR_TEXT) : null,
    h(Checkbox, { testID: `bed-clear:${jobId}:check`, label: 'The bed is clear', checked: clear, onChange: setClear }),
    h(Button, {
      testID: `bed-clear:${jobId}:confirm`,
      label: 'Start the print',
      tone: 'primary',
      compact: true,
      disabled: !clear || state.phase === 'busy' || state.phase === 'done',
      onPress: event => {
        try {
          userActivationFromPress(event);
        } catch {
          return;
        }
        setState({ phase: 'busy' });
        client.confirmBedClear(jobId).then(
          () => setState({ phase: 'done', text: 'Sent' }),
          (e: unknown) => setState({ phase: 'failed', text: e instanceof Error ? e.message : 'That did not go through.' }),
        );
      },
    }),
    state.text ? h(P.Text as never, { style: state.phase === 'failed' ? s.error : s.secondaryStrong, accessibilityLiveRegion: 'polite' }, state.text) : null,
  );
}

function EventCard({ event, link, client }: { event: AppEvent; link: AppLink; client: RefabClient }): ReturnType<typeof h> {
  const platform = usePlatform();
  const P = platform.primitives;
  const { styles: s } = useTheme();
  const [reviewing, setReviewing] = useState(false);
  const base = `event:${event.event_id}`;
  return h(
    P.View as never,
    { testID: base, style: s.card },
    h(
      P.View as never,
      { style: { ...s.inline, alignItems: 'flex-start' } },
      h(
        P.View as never,
        { style: { flex: 1, gap: 2 } },
        h(P.Text as never, { style: s.strong }, event.title),
        event.detail ? h(P.Text as never, { style: s.secondary }, event.detail) : null,
      ),
      h(IconButton, { testID: `${base}:dismiss`, icon: 'close', label: 'Dismiss', onPress: () => link.dismissEvent(event.event_id) }),
    ),
    event.kind === 'job.awaiting_approval' && event.approval_request_id && !reviewing
      ? h(Button, { testID: `${base}:review`, label: 'Review', tone: 'secondary', onPress: () => setReviewing(true) })
      : null,
    reviewing && event.approval_request_id
      ? h(LocalCardView, { session: link.session, card: { component: 'ApprovalCard', approvalRequestId: event.approval_request_id } })
      : null,
    event.kind === 'job.awaiting_bed_clear' && event.job_id ? h(BedClearPrompt, { client, jobId: event.job_id }) : null,
  );
}

function Entry({ entry, link, openUrl }: { entry: ChatEntry; link: AppLink; openUrl: (url: string) => void }): ReturnType<typeof h> {
  const platform = usePlatform();
  const P = platform.primitives;
  const { styles: s, color } = useTheme();
  if (entry.kind === 'surface') {
    return h(
      P.View as never,
      { testID: `chat:${entry.id}` },
      h(RefabSurfaceView as never, { session: link.session, surfaceId: entry.surfaceId, primitives: P, openUrl }),
    );
  }
  const mine = entry.kind === 'me' || entry.kind === 'file';
  // The person's messages in an accent bubble on the right; the Assistant's as plain text.
  return h(
    P.View as never,
    {
      testID: `chat:${entry.id}`,
      style: mine
        ? { alignSelf: 'flex-end', maxWidth: '80%', paddingHorizontal: 14, paddingVertical: 10, borderRadius: 18, borderBottomRightRadius: 4, backgroundColor: color.accent }
        : { alignSelf: 'flex-start', maxWidth: '90%' },
    },
    h(P.Text as never, { style: mine ? { ...s.body, color: color.onAccent } : s.body }, entry.kind === 'file' ? `Uploaded ${entry.text}` : entry.text),
  );
}

/**
 * The Assistant is off (`turned_off`): in place of the composer and the
 * suggestions, what to use instead and the way back to Settings → Assistant.
 */
function AssistantOff({ onSettings }: { onSettings: () => void }): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const { styles: s, color } = useTheme();
  return h(
    P.View as never,
    {
      testID: 'assistant-off',
      style: { gap: SPACE.s, paddingHorizontal: SPACE.xl, paddingTop: SPACE.l, paddingBottom: SPACE.l, backgroundColor: color.surface, borderTopWidth: 1, borderColor: color.hairline },
    },
    h(P.Text as never, { testID: 'assistant-off:heading', style: s.strong, role: 'header' }, ASSISTANT_OFF_HEADING),
    h(P.Text as never, { testID: 'assistant-off:line', style: s.muted }, ASSISTANT_OFF_LINE),
    h(Button, { testID: 'assistant-off:settings', label: 'Assistant settings', tone: 'secondary', onPress: onSettings }),
  );
}

/** The empty conversation: a heading, one muted line, three suggestions that fill the composer. */
function EmptyChat({
  suggestions,
  onSuggest,
  awayLine,
}: {
  suggestions: readonly Suggestion[];
  onSuggest: (text: string) => void;
  awayLine?: string;
}): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const { styles: s, color } = useTheme();
  return h(
    P.View as never,
    { testID: 'chat:empty', style: { gap: SPACE.xl, paddingTop: SPACE.xxl } },
    h(
      P.View as never,
      { style: { gap: SPACE.xs + 2 } },
      h(P.Text as never, { testID: 'chat:heading', style: s.heading, role: 'header' }, EMPTY_CHAT_HEADING),
      h(P.Text as never, { testID: 'chat:hint', style: s.muted }, EMPTY_CHAT_LINE),
      awayLine ? h(P.Text as never, { testID: 'chat:away', style: s.muted }, awayLine) : null,
    ),
    h(
      P.View as never,
      { style: { gap: SPACE.s, alignItems: 'flex-start' } },
      suggestions.map(sg =>
        h(
          P.Pressable as never,
          {
            key: sg.id,
            testID: `suggestion:${sg.id}`,
            role: 'button',
            accessibilityLabel: sg.text,
            accessibilityHint: 'Puts this in the message box',
            style: pressable({ ...s.inline, gap: SPACE.m - 2, minHeight: TOUCH.min, paddingHorizontal: SPACE.l, borderRadius: RADIUS.pill, borderWidth: 1, borderColor: color.outline, backgroundColor: color.surface }),
            onPress: () => onSuggest(sg.text),
          },
          h(Icon, { primitives: P, name: sg.icon, size: 18, color: color.muted }),
          h(P.Text as never, { style: { ...s.secondary, color: color.text } }, sg.text),
        ),
      ),
    ),
  );
}

export function Chat({
  link,
  snapshot,
  client,
  draft,
  setDraft,
  suggestions,
  pinned,
  openUrl,
  onAssistantSettings,
  awayLine,
}: {
  link: AppLink;
  snapshot: LinkSnapshot;
  client: RefabClient;
  /** The composer's text, held by the home screen. */
  draft: string;
  setDraft: (text: string) => void;
  /** What an empty conversation offers (status/frame.ts `suggestions`). */
  suggestions: readonly Suggestion[];
  /** The approval card pinned above the composer, while a print waits for this person. */
  pinned?: ReactNode;
  /** Opens a link a card's media points to. */
  openUrl: (url: string) => void;
  /** Opens Settings → Assistant (the key, the provider, the address). */
  onAssistantSettings: () => void;
  /** W-09: `Away from home: on…` on the first screen, for a phone paired with it. */
  awayLine?: string;
}): ReturnType<typeof h> {
  const platform = usePlatform();
  const P = platform.primitives;
  const { styles: s, color } = useTheme();
  const [upload, setUpload] = useState<{ phase: 'idle' | 'busy' | 'failed'; text?: string }>({ phase: 'idle' });
  // The PC's reason may be one this app's link types do not list (ADR-0038's `turned_off`, `tools_unsupported`).
  const reason = snapshot.assistant.reason;
  const off = snapshot.assistant.available === false && reason === 'turned_off';
  const own = degradedNotice(snapshot);
  const said = snapshot.assistant.available === false ? snapshot.assistant.message?.trim() : undefined;
  // The status's message, shown as is; the app's own words when the PC sent none.
  const notice = off ? undefined : own && said ? said : own;
  const fix = notice && snapshot.assistant.available === false ? chatNoticeButton(reason, snapshot.assistant.message) : null;
  const canTalk = snapshot.link === 'open' && snapshot.assistant.available !== false;

  const send = (): void => {
    if (link.sendText(draft)) setDraft('');
  };

  const pickAndUpload = (): void => {
    setUpload({ phase: 'busy', text: 'Uploading…' });
    platform
      .pickFile()
      .then(async file => {
        if (!file) {
          setUpload({ phase: 'idle' });
          return;
        }
        const kind = /\.(gcode|gco|g)$/i.test(file.name) ? 'gcode' : 'mesh';
        const record = await client.uploadFile(file.uri, file.name, kind, file.mimeType || 'application/octet-stream');
        link.sendFile(record.file_id, record.name);
        setUpload({ phase: 'idle' });
      })
      .catch((e: unknown) => setUpload({ phase: 'failed', text: e instanceof Error ? e.message : 'The upload failed.' }));
  };

  const empty = snapshot.chat.length === 0 && snapshot.events.length === 0 && canTalk;
  return h(
    P.View as never,
    { testID: 'chat', style: { flex: 1, backgroundColor: color.background } },
    h(
      P.ScrollView as never,
      {
        testID: 'chat:messages',
        style: { flex: 1 },
        contentContainerStyle: { flexGrow: 1, justifyContent: 'flex-end', gap: SPACE.m, paddingHorizontal: SPACE.l, paddingVertical: SPACE.l },
      },
      notice
        ? h(
            Notice,
            { testID: 'degraded', text: notice },
            fix === 'enter_key'
              ? h(Button, { testID: 'degraded:enter-key', label: 'Enter your API key', tone: 'secondary', compact: true, onPress: onAssistantSettings })
              : fix === 'settings'
                ? h(Button, { testID: 'degraded:settings', label: 'Assistant settings', tone: 'secondary', compact: true, onPress: onAssistantSettings })
                : null,
          )
        : null,
      snapshot.events.map(event => h(EventCard, { key: event.event_id, event, link, client })),
      snapshot.chat.map(entry => h(Entry, { key: entry.id, entry, link, openUrl })),
    ),
    // Outside the scrolling conversation: suggestions only fill the composer.
    empty ? h(P.View as never, { style: { paddingHorizontal: SPACE.xl, paddingBottom: SPACE.l } }, h(EmptyChat, { suggestions, onSuggest: setDraft, awayLine })) : null,
    pinned ? h(P.View as never, { testID: 'approval-pin', style: { paddingHorizontal: SPACE.m, paddingBottom: SPACE.s + 2, gap: SPACE.s } }, pinned) : null,
    upload.text && !off
      ? h(P.Text as never, { testID: 'upload:status', style: { ...(upload.phase === 'failed' ? s.error : s.secondary), paddingHorizontal: SPACE.l } }, upload.text)
      : null,
    // Nothing can be typed to the Assistant while it is off: no composer.
    off
      ? h(AssistantOff, { onSettings: onAssistantSettings })
      : h(
        P.View as never,
        {
          testID: 'composer',
          style: { flexDirection: 'row', alignItems: 'flex-end', gap: SPACE.s, paddingHorizontal: SPACE.m, paddingTop: SPACE.s + 2, paddingBottom: SPACE.l, backgroundColor: color.surface, borderTopWidth: 1, borderColor: color.hairline },
        },
        h(IconButton, { testID: 'chat:upload', icon: 'plus', label: 'Add a file', variant: 'outlined', disabled: !canTalk || upload.phase === 'busy', onPress: pickAndUpload }),
        h(P.TextInput as never, {
          testID: 'chat:input',
          accessibilityLabel: 'Message to the Refab Assistant',
          placeholder: canTalk ? 'Message' : 'The Assistant is not available',
          placeholderTextColor: color.muted,
          editable: canTalk,
          value: draft,
          onChangeText: setDraft,
          onSubmitEditing: send,
          style: { ...s.input, flex: 1, borderRadius: RADIUS.pill },
        }),
        h(IconButton, { testID: 'chat:send', icon: 'send', label: 'Send', variant: 'accent', disabled: !canTalk || draft.trim().length === 0, onPress: send }),
        ),
  );
}
