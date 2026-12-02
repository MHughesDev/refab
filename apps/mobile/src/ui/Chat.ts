// The Assistant chat (ADR-0021): the person's messages, the Assistant's
// replies, and the A2UI cards it places, drawn by the M1-15 renderer. Above
// it, the in-app events while the app is open (ADR-0028: no push), with the
// approval and bed-clear cards they call for.
//
// Agent cards answer the Assistant over the app socket. Human-only cards
// (approval, cancel, stop, kill switch, secure input, settings) are filled
// from the API by ID and their taps go to the API, never to the Assistant.

import { useState } from 'react';
import { BASIC_CATALOG_ID, REFAB_CATALOG_ID, RefabSurfaceView, userActivationFromPress } from '#a2ui';
import type { RefabClient } from '../api/client.ts';
import type { AppEvent } from '../api/pending.ts';
import { degradedNotice } from '../assistant/link.ts';
import type { AppLink, ChatEntry, LinkSnapshot } from '../assistant/link.ts';
import { Button, Checkbox, colors, h, Notice, styles, usePlatform } from './kit.ts';

/** Shows the approval card for a request the PC announced (not the agent): placed by ID, filled from the API. */
export function localApprovalSurfaceId(approvalRequestId: string): string {
  return `local:approval:${approvalRequestId}`;
}

function openLocalApproval(link: AppLink, approvalRequestId: string): string {
  const surfaceId = localApprovalSurfaceId(approvalRequestId);
  if (!link.session.getSurface(surfaceId)) {
    link.session.receive({
      version: '1.0',
      createSurface: {
        surfaceId,
        catalogId: BASIC_CATALOG_ID,
        components: [{ id: 'root', component: 'ApprovalCard', '@catalogId': REFAB_CATALOG_ID, approvalRequestId }],
      },
    });
  }
  return surfaceId;
}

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
      tone: 'primary',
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
  const [surfaceId, setSurfaceId] = useState<string | undefined>(undefined);
  const base = `event:${event.event_id}`;
  return h(
    P.View as never,
    { testID: base, style: styles.card },
    h(P.Text as never, { style: styles.heading }, event.title),
    event.detail ? h(P.Text as never, { style: styles.detail }, event.detail) : null,
    event.kind === 'job.awaiting_approval' && event.approval_request_id && !surfaceId
      ? h(Button, {
          testID: `${base}:review`,
          label: 'Review',
          tone: 'primary',
          onPress: () => setSurfaceId(openLocalApproval(link, event.approval_request_id as string)),
        })
      : null,
    surfaceId ? h(RefabSurfaceView as never, { session: link.session, surfaceId, primitives: P, openUrl: platform.openUrl }) : null,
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
        backgroundColor: mine ? colors.primary : colors.surface,
        borderWidth: mine ? 0 : 1,
        borderColor: colors.border,
      },
    },
    h(P.Text as never, { style: { fontSize: 15, color: mine ? '#FFFFFF' : colors.text } }, entry.kind === 'file' ? `Uploaded ${entry.text}` : entry.text),
  );
}

export function Chat({ link, snapshot, client }: { link: AppLink; snapshot: LinkSnapshot; client: RefabClient }): ReturnType<typeof h> {
  const platform = usePlatform();
  const P = platform.primitives;
  const [draft, setDraft] = useState('');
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
    { testID: 'chat', style: { flex: 1, gap: 8 } },
    notice ? h(Notice, { testID: 'degraded', text: notice }) : null,
    snapshot.events.map(event => h(EventCard, { key: event.event_id, event, link, client })),
    h(
      P.ScrollView as never,
      { testID: 'chat:messages', style: { flex: 1 }, contentContainerStyle: { gap: 8 } },
      snapshot.chat.length === 0 && canTalk
        ? h(P.Text as never, { style: styles.detail }, 'Ask the Refab Assistant to print something, or upload a G-code file.')
        : null,
      snapshot.chat.map(entry => h(Entry, { key: entry.id, entry, link })),
    ),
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
