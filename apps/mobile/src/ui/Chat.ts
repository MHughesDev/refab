// The Assistant chat (ADR-0021), the home screen (ADR-0029, app-ui.md): the
// person's messages, the Assistant's replies, and the A2UI cards it places,
// drawn by the M1-15 renderer. Above it, the in-app events while the app is
// open (ADR-0028: no push), with the approval and bed-clear cards they call
// for. Above the composer, the frame's approvals banner. The composer's text
// belongs to the home screen, so `Ask about this printer` can fill it; only
// Send sends it.
//
// Agent cards answer the Assistant over the app socket. Human-only cards
// (approval, cancel, stop, kill switch, secure input, settings) are filled
// from the API by ID and their taps go to the API, never to the Assistant.

import { useState } from 'react';
import type { ReactNode } from 'react';
import { RefabSurfaceView, userActivationFromPress } from '#a2ui';
import type { RefabClient } from '../api/client.ts';
import type { AppEvent } from '../api/pending.ts';
import { degradedNotice } from '../assistant/link.ts';
import type { AppLink, ChatEntry, LinkSnapshot } from '../assistant/link.ts';
import { Button, Checkbox, colors, h, Notice, styles, usePlatform } from './kit.ts';
import { LocalCardView } from './local-cards.ts';

/** The one line an empty conversation shows (app-ui.md). */
export const EMPTY_CHAT_HINT = 'Ask me to print a file, check a printer or add one.';

/** Bed-clear at start time (ADR-0015): a person confirms it, here or in the tray. */
function BedClearPrompt({ client, jobId }: { client: RefabClient; jobId: string }): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const [clear, setClear] = useState(false);
  const [state, setState] = useState<{ phase: 'idle' | 'busy' | 'done' | 'failed'; text?: string }>({ phase: 'idle' });
  return h(
    P.View as never,
    { testID: `bed-clear:${jobId}`, style: { gap: 6 } },
    h(Checkbox, { testID: `bed-clear:${jobId}:check`, label: 'I checked: the print bed is clear', checked: clear, onChange: setClear }),
    h(Button, {
      testID: `bed-clear:${jobId}:confirm`,
      label: 'Confirm and start',
      tone: 'secondary',
      disabled: !clear || state.phase === 'busy' || state.phase === 'done',
      onPress: event => {
        try {
          userActivationFromPress(event);
        } catch {
          return;
        }
        setState({ phase: 'busy' });
        client.confirmBedClear(jobId).then(
          () => setState({ phase: 'done', text: 'Confirmed.' }),
          (e: unknown) => setState({ phase: 'failed', text: e instanceof Error ? e.message : 'That did not go through.' }),
        );
      },
    }),
    state.text ? h(P.Text as never, { style: state.phase === 'failed' ? styles.error : styles.detail }, state.text) : null,
  );
}

function EventCard({ event, link, client }: { event: AppEvent; link: AppLink; client: RefabClient }): ReturnType<typeof h> {
  const platform = usePlatform();
  const P = platform.primitives;
  const [reviewing, setReviewing] = useState(false);
  const base = `event:${event.event_id}`;
  return h(
    P.View as never,
    { testID: base, style: styles.section },
    h(P.Text as never, { style: styles.strong }, event.title),
    event.detail ? h(P.Text as never, { style: styles.detail }, event.detail) : null,
    event.kind === 'job.awaiting_approval' && event.approval_request_id && !reviewing
      ? h(Button, { testID: `${base}:review`, label: 'Review', tone: 'secondary', onPress: () => setReviewing(true) })
      : null,
    reviewing && event.approval_request_id
      ? h(LocalCardView, { session: link.session, card: { component: 'ApprovalCard', approvalRequestId: event.approval_request_id } })
      : null,
    event.kind === 'job.awaiting_bed_clear' && event.job_id ? h(BedClearPrompt, { client, jobId: event.job_id }) : null,
    h(Button, { testID: `${base}:dismiss`, label: 'Dismiss', tone: 'secondary', onPress: () => link.dismissEvent(event.event_id) }),
  );
}

function Entry({ entry, link }: { entry: ChatEntry; link: AppLink }): ReturnType<typeof h> {
  const platform = usePlatform();
  const P = platform.primitives;
  if (entry.kind === 'surface') {
    return h(
      P.View as never,
      { testID: `chat:${entry.id}` },
      h(RefabSurfaceView as never, { session: link.session, surfaceId: entry.surfaceId, primitives: P, openUrl: platform.openUrl }),
    );
  }
  const mine = entry.kind === 'me' || entry.kind === 'file';
  return h(
    P.View as never,
    {
      testID: `chat:${entry.id}`,
      style: {
        alignSelf: mine ? 'flex-end' : 'flex-start',
        maxWidth: '85%',
        padding: 10,
        borderRadius: 12,
        backgroundColor: mine ? colors.fill : colors.page,
      },
    },
    h(P.Text as never, { style: styles.body }, entry.kind === 'file' ? `Uploaded ${entry.text}` : entry.text),
  );
}

export function Chat({
  link,
  snapshot,
  client,
  draft,
  setDraft,
  banner,
  onEnterApiKey,
}: {
  link: AppLink;
  snapshot: LinkSnapshot;
  client: RefabClient;
  /** The composer's text, held by the home screen. */
  draft: string;
  setDraft: (text: string) => void;
  /** The approvals banner, above the composer. */
  banner?: ReactNode;
  /** Opens Settings at the model API key. */
  onEnterApiKey: () => void;
}): ReturnType<typeof h> {
  const platform = usePlatform();
  const P = platform.primitives;
  const [upload, setUpload] = useState<{ phase: 'idle' | 'busy' | 'failed'; text?: string }>({ phase: 'idle' });
  const notice = degradedNotice(snapshot);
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

  return h(
    P.View as never,
    { testID: 'chat', style: { flex: 1, gap: 12 } },
    notice ? h(Notice, { testID: 'degraded', text: notice }) : null,
    notice && snapshot.assistant.reason === 'no_api_key'
      ? h(Button, { testID: 'degraded:enter-key', label: 'Enter your API key', tone: 'secondary', onPress: onEnterApiKey })
      : null,
    snapshot.events.map(event => h(EventCard, { key: event.event_id, event, link, client })),
    h(
      P.ScrollView as never,
      { testID: 'chat:messages', style: { flex: 1 }, contentContainerStyle: { gap: 12 } },
      snapshot.chat.length === 0 && canTalk ? h(P.Text as never, { testID: 'chat:hint', style: styles.detail }, EMPTY_CHAT_HINT) : null,
      snapshot.chat.map(entry => h(Entry, { key: entry.id, entry, link })),
    ),
    banner ?? null,
    upload.text ? h(P.Text as never, { testID: 'upload:status', style: upload.phase === 'failed' ? styles.error : styles.detail }, upload.text) : null,
    h(
      P.View as never,
      { style: styles.row },
      h(Button, {
        testID: 'chat:upload',
        label: 'Upload',
        tone: 'secondary',
        disabled: !canTalk || upload.phase === 'busy',
        onPress: pickAndUpload,
      }),
      h(P.TextInput as never, {
        testID: 'chat:input',
        accessibilityLabel: 'Message to the Refab Assistant',
        placeholder: canTalk ? 'Message the Refab Assistant' : 'The Assistant is not available',
        editable: canTalk,
        value: draft,
        onChangeText: setDraft,
        onSubmitEditing: send,
        style: { ...styles.input, flex: 1 },
      }),
      h(Button, { testID: 'chat:send', label: 'Send', tone: 'primary', disabled: !canTalk || draft.trim().length === 0, onPress: send }),
    ),
  );
}
