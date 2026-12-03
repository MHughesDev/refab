// Views for the Photos → CAD cards (app-socket.md, "Cards"; photos-to-cad.md):
//
// - CaptureCard (human-only): the scale card step, the check bar, the camera
//   with the guidance and the two rings, the photos with remove, and Done.
// - DesignPreview (agent card, IDs only): the design in 3D, its key
//   dimensions, bounding box, target printer, pieces and renders, with the
//   human-only Approve for printing pinned to it when the API says the
//   version may be approved.
// - ApproveDesignButton (human-only): the same button on its own.
//
// Every value shown is read from the Refab API by the IDs the Assistant gave
// (DesignKit.api, over the person's paired connection). Every change runs
// through HumanOnlyGate with an activation made from the tap itself; nothing
// here dispatches anything to the agent. Photos and models never pass
// through the socket or the Assistant.

import { useEffect, useRef, useState } from 'react';
import { ringCoverage, RING_SEGMENTS } from '../core/capture-rings.ts';
import { MODEL_MAX_BYTES, SCALE_BAR_MAX_MM, SCALE_BAR_MIN_MM } from '../core/design.ts';
import type {
  CameraHandle,
  CameraProps,
  CapturedPhoto,
  DesignInfo,
  DesignKit,
  DesignVersionInfo,
  ModelSource,
  ModelViewProps,
  Paper,
  PhotoInfo,
  PhotoPose,
  Size,
} from '../core/design.ts';
import { userActivationFromPress } from '../core/human-only.ts';
import type { HumanOnlyCalls, HumanOnlyFunctionName, PressEventLike } from '../core/human-only.ts';
import { h, layoutProps, testIdOf, useKit } from './kit.ts';
import type { ViewComponent, ViewProps } from './kit.ts';
import { ActionButton, idProp, Unavailable, useCardStyles } from './refab-views.ts';
import { pressable, SPACE, useTheme } from '../../theme/index.ts';

/** How often a card reads the design again while a run is in progress (app-socket.md, "Cards"). */
export const DESIGN_POLL_MS = 3000;

function useDesignKit(): DesignKit | undefined {
  return useKit().humanOnly?.design;
}

function noop(): void {}

// ---------------------------------------------------------------------------
// Words

const STATE_WORDS: Record<DesignInfo['state'], string> = {
  created: 'Getting ready',
  capturing: 'Taking photos',
  reconstructing: 'Building the 3D scan on your PC',
  cleaning: 'Cleaning up the scan',
  intake: 'Scan ready: the Assistant has a few questions',
  modeling: 'Modelling the part',
  review: 'Ready for review',
  approved: 'Approved for printing',
  failed: 'Failed',
  abandoned: 'Abandoned',
};

/** `state_reason` when a design is back in review because its approval was withdrawn (photos-to-cad.md, "Approval of a design version"). */
export const REAPPROVAL_NEEDED = 'reapproval_needed';

/** The app's own words for a design whose approval must be given again (app-socket.md, `ApproveDesignButton`). */
export const REAPPROVAL_TITLE = 'Needs your approval again';
export const REAPPROVAL_WORDS =
  "This design's files changed after it was approved, or it was approved before an update. Check it, then approve it again before it can be printed. If a file was changed on purpose, ask the Assistant for a new version instead.";

/** Does the design need the person's approval again? */
export function needsReapproval(design: DesignInfo | undefined): boolean {
  return design?.state === 'review' && design.state_reason?.code === REAPPROVAL_NEEDED;
}

/** The design's state in words. */
function stateWords(design: DesignInfo): string {
  return needsReapproval(design) ? REAPPROVAL_TITLE : STATE_WORDS[design.state];
}

/** Why the design is in its state, in words: the app's own for a withdrawn approval, else the server's. */
function reasonWords(design: DesignInfo): string | undefined {
  if (!design.state_reason) return undefined;
  return needsReapproval(design) ? REAPPROVAL_WORDS : design.state_reason.message;
}

const ERROR_WORDS: Record<string, string> = {
  not_enough_photos: 'A scan needs at least 20 photos; 40–60 is better.',
  engine_missing: 'Scans need the optional scan engine on the PC: add it from the Refab tray.',
  not_capturing: 'This capture is closed.',
  too_many_photos: 'That is the most photos a scan takes (200).',
  too_large: 'That photo is too large. Take another.',
  bad_photo: 'That photo could not be used. Take another.',
  version_not_latest: 'There is a newer version: approve that one.',
  version_not_built: 'This version is not built, so it cannot be approved.',
  design_not_in_review: 'This design is not waiting for review.',
  human_only: 'Only you can do this, from your phone or the PC.',
};

/** What to tell the person when a call failed: the server's reason in words, or the connection's message. */
export function failureWords(e: unknown): string {
  if (e && typeof e === 'object') {
    const err = e as { code?: unknown; name?: unknown; message?: unknown };
    if (typeof err.code === 'string' && ERROR_WORDS[err.code]) return ERROR_WORDS[err.code];
    if ((err.name === 'PcUnreachableError' || err.name === 'CertificateMismatchError') && typeof err.message === 'string') {
      return err.message;
    }
  }
  return 'That did not go through. Try again.';
}

export function formatSize(size: Size | null | undefined): string | undefined {
  if (!size) return undefined;
  const n = (v: number): string => String(Math.round(v * 10) / 10);
  return `${n(size.x)} × ${n(size.y)} × ${n(size.z)} mm`;
}

function formatDimension(d: DesignVersionInfo['key_dimensions'][number]): string {
  const v = Math.round(d.value * 100) / 100;
  switch (d.unit) {
    case 'mm':
      return `${v} mm`;
    case 'deg':
      return `${v}°`;
    case 'ratio':
      return `${v}`;
    default:
      return `${v}`;
  }
}

const JOINT_WORDS: Record<string, string> = {
  pin: 'pins',
  dowel: 'dowels',
  dovetail: 'a dovetail',
  none: 'flat faces, to glue',
};

/** How the pieces of a split join, from the version's design document. */
export function jointOf(version: DesignVersionInfo): string | undefined {
  const split = version.document?.split;
  if (!split || typeof split !== 'object') return undefined;
  const joint = (split as { joint?: { kind?: unknown } }).joint;
  return typeof joint?.kind === 'string' ? JOINT_WORDS[joint.kind] : undefined;
}

function isWorking(design: DesignInfo | undefined, version: DesignVersionInfo | undefined): boolean {
  if (!design) return false;
  if (design.progress) return true;
  if (version?.state === 'building') return true;
  return design.state === 'reconstructing' || design.state === 'cleaning' || design.state === 'modeling';
}

// ---------------------------------------------------------------------------
// Loading and running

interface DesignData {
  design?: DesignInfo;
  /** The version the card shows: the one named, or none (the scan). */
  version?: DesignVersionInfo;
  error?: string;
}

/**
 * Reads a design (and a version of it) from the API, and again every
 * DESIGN_POLL_MS while a run is in progress.
 */
function useDesignData(kit: DesignKit | undefined, designId: string | undefined, versionId: string | undefined): DesignData & { reload: () => void } {
  const [state, setState] = useState<DesignData>({});
  const [round, setRound] = useState(0);
  useEffect(() => {
    if (!kit || (!designId && !versionId)) return undefined;
    let live = true;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const load = async (): Promise<DesignData> => {
      const version = versionId ? await kit.api.getDesignVersion(versionId) : undefined;
      const id = designId ?? version?.design_id;
      if (!id) throw new Error('no design');
      const { design } = await kit.api.getDesign(id);
      if (version && version.design_id !== design.design_id) throw new Error('version of another design');
      return { design, version };
    };
    load().then(
      data => {
        if (!live) return;
        setState(data);
        if (isWorking(data.design, data.version)) {
          timer = setTimeout(() => live && setRound(r => r + 1), kit.pollMs ?? DESIGN_POLL_MS);
        }
      },
      () => live && setState(s => ({ ...s, error: 'Could not load this design from Refab.' })),
    );
    return () => {
      live = false;
      if (timer !== undefined) clearTimeout(timer);
    };
  }, [kit, designId, versionId, round]);
  // The socket's progress frames for this design move the card at once; a card
  // that was not reading again (the run just started) reads the design now.
  const shownId = state.design?.design_id ?? designId;
  const working = useRef(false);
  working.current = isWorking(state.design, state.version);
  useEffect(() => {
    if (!kit?.progress || !shownId) return undefined;
    return kit.progress.subscribe(shownId, update => {
      const progress = { task: update.task, stage: update.stage, fraction: update.fraction, message: update.message, queued: update.queued };
      setState(s => (s.design ? { ...s, design: { ...s.design, progress } } : s));
      if (!working.current) setRound(r => r + 1);
    });
  }, [kit, shownId]);
  return { ...state, reload: () => setRound(r => r + 1) };
}

type RunState = { phase: 'idle' } | { phase: 'busy'; name: string } | { phase: 'done'; message: string } | { phase: 'failed'; message: string };

/** Runs a human-only design function from a tap; the activation is made from the press event, synchronously. */
function useDesignRun(): {
  state: RunState;
  run: <N extends HumanOnlyFunctionName>(event: PressEventLike, name: N, args: HumanOnlyCalls[N], done?: string, after?: () => void) => void;
} {
  const { humanOnly } = useKit();
  const [state, setState] = useState<RunState>({ phase: 'idle' });
  const live = useRef(true);
  useEffect(
    () => () => {
      live.current = false;
    },
    [],
  );
  const run = <N extends HumanOnlyFunctionName>(event: PressEventLike, name: N, args: HumanOnlyCalls[N], done?: string, after?: () => void): void => {
    if (!humanOnly || state.phase === 'busy') return;
    let activation;
    try {
      activation = userActivationFromPress(event);
    } catch {
      setState({ phase: 'failed', message: 'Tap the button to do this.' });
      return;
    }
    setState({ phase: 'busy', name });
    humanOnly.run(name, args, activation).then(
      () => {
        if (!live.current) return;
        setState(done ? { phase: 'done', message: done } : { phase: 'idle' });
        after?.();
      },
      e => {
        if (!live.current) return;
        setState({ phase: 'failed', message: failureWords(e) });
        after?.();
      },
    );
  };
  return { state, run };
}

function Line({ text, tone = 'detail', testID }: { text: string | undefined; tone?: 'detail' | 'text' | 'error' | 'title'; testID?: string }): unknown {
  const { primitives: P } = useKit();
  const styles = useCardStyles();
  if (!text) return null;
  return h(P.Text as never, { testID, style: styles[tone], accessibilityLiveRegion: tone === 'error' ? 'polite' : undefined }, text);
}

function RunStatus({ state }: { state: RunState }): unknown {
  if (state.phase === 'done') return h(Line, { text: state.message, tone: 'detail' });
  if (state.phase === 'failed') return h(Line, { text: state.message, tone: 'error' });
  return null;
}

function ProgressBar({ testID, label, fraction }: { testID: string; label: string; fraction: number }): unknown {
  const { primitives: P } = useKit();
  const styles = useCardStyles();
  const percent = Math.round(Math.max(0, Math.min(1, fraction)) * 100);
  return h(
    P.View as never,
    { style: { gap: 4 } },
    h(
      P.View as never,
      { testID, role: 'progressbar', accessibilityLabel: label, accessibilityValue: { min: 0, max: 100, now: percent }, style: styles.track },
      h(P.View as never, { style: { ...styles.fill, width: `${percent}%` } }),
    ),
    h(P.Text as never, { style: styles.detail, accessibilityLiveRegion: 'polite' }, `${label} · ${percent}%`),
  );
}

/** The design's run in progress, if any: its stage and fraction, or that it waits for the PC. */
function DesignProgress({ base, design }: { base: string; design: DesignInfo }): unknown {
  const p = design.progress;
  if (!p) return null;
  if (p.queued) return h(Line, { text: 'Waiting for the PC to be free…' });
  return h(ProgressBar, { testID: `${base}:progress`, label: p.message ?? STATE_WORDS[design.state], fraction: p.fraction });
}

// ---------------------------------------------------------------------------
// CaptureCard

const TIPS_SHORT = [
  'Lay the card flat and put the object on its middle. Move the phone, never the object or the card.',
  'Walk round it twice: low (about 30°) and high (about 60°), a photo every step, then a few from above.',
];
const TIPS_MORE = [
  'Even, bright light without hard shadows; no flash.',
  'Matte objects with some texture work best; shiny, clear, very dark or plain ones scan badly.',
  'Keep the object about half the frame, the card in view, the photo sharp, and the zoom the same.',
  'The underside is not captured: it is closed flat where the object stands.',
];

function Rings({ base, poses }: { base: string; poses: readonly PhotoPose[] }): unknown {
  const { primitives: P } = useKit();
  const styles = useCardStyles();
  const { color } = useTheme();
  const coverage = ringCoverage(poses);
  const ring = (key: 'low' | 'high', label: string): unknown => {
    const filled = coverage[key].filter(Boolean).length;
    return h(
      P.View as never,
      { key, style: { gap: 4 } },
      h(P.Text as never, { style: styles.detail, accessible: false }, `${label}: ${filled} of ${RING_SEGMENTS}`),
      h(
        P.View as never,
        { testID: `${base}:ring:${key}`, accessible: true, accessibilityLabel: `${label}: ${filled} of ${RING_SEGMENTS} directions taken`, style: { flexDirection: 'row', gap: 2 } },
        coverage[key].map((on, i) =>
          h(P.View as never, { key: i, style: { flex: 1, height: 10, borderRadius: 2, backgroundColor: on ? color.accent : color.track } }),
        ),
      ),
    );
  };
  return h(
    P.View as never,
    { style: { gap: SPACE.s } },
    ring('low', 'Low ring (about 30°)'),
    ring('high', 'High ring (about 60°)'),
    h(P.Text as never, { style: styles.detail }, `From above: ${coverage.above}`),
  );
}

const CaptureCardView: ViewComponent = ({ node, props }: ViewProps) => {
  const { primitives: P, humanOnly } = useKit();
  const kit = useDesignKit();
  const styles = useCardStyles();
  const designId = idProp(props, 'designId');
  const data = useDesignData(kit, designId, undefined);
  const { state, run } = useDesignRun();
  const [photos, setPhotos] = useState<PhotoInfo[] | undefined>(undefined);
  const [printed, setPrinted] = useState<boolean | undefined>(undefined);
  const [haveCard, setHaveCard] = useState(false);
  const [paper, setPaper] = useState<Paper>('a4');
  const [bar, setBar] = useState('100');
  const [moreTips, setMoreTips] = useState(false);
  const [camera, setCamera] = useState<CameraHandle | undefined>(undefined);
  // Where the phone was for each photo taken here, and its local file for a thumbnail.
  const [taken, setTaken] = useState<Record<string, { pose?: PhotoPose; uri: string }>>({});
  const pending = useRef<CapturedPhoto | undefined>(undefined);
  const known = useRef<Set<string>>(new Set());
  const [photoRound, setPhotoRound] = useState(0);

  const capturing = data.design?.state === 'capturing';
  useEffect(() => {
    if (!kit || !designId || !capturing) return undefined;
    let live = true;
    kit.api.listPhotos(designId).then(
      list => {
        if (!live) return;
        const photo = pending.current;
        pending.current = undefined;
        const fresh = list.filter(p => !known.current.has(p.file_id));
        if (photo && fresh.length === 1) {
          setTaken(t => ({ ...t, [fresh[0].file_id]: { pose: photo.pose, uri: photo.uri } }));
        }
        known.current = new Set(list.map(p => p.file_id));
        setPhotos(list);
      },
      () => live && setPhotos(p => p ?? []),
    );
    return () => {
      live = false;
    };
  }, [kit, designId, capturing, photoRound]);
  useEffect(() => {
    if (!kit || !capturing || printed !== undefined) return undefined;
    let live = true;
    kit.api.hasFinishedCapture().then(
      done => live && setPrinted(done),
      () => live && setPrinted(false),
    );
    return () => {
      live = false;
    };
  }, [kit, capturing, printed]);

  if (!humanOnly || !kit || !designId) return h(Unavailable, { node, props, what: 'Taking photos' });
  const base = testIdOf(node);
  const design = data.design;
  const busy = state.phase === 'busy';
  const header = [
    h(P.Text as never, { key: 'label', style: styles.label }, 'Scan with photos'),
    h(P.Text as never, { key: 'title', style: styles.title, role: 'header' }, design?.name ?? 'Scan'),
  ];
  if (!design) {
    return h(P.View as never, layoutProps(node, props, styles.card), header, h(Line, { text: data.error ?? 'Loading…', tone: data.error ? 'error' : 'detail' }));
  }
  const reason = design.state_reason ? h(Line, { key: 'reason', text: reasonWords(design), tone: 'text', testID: `${base}:reason` }) : null;
  if (design.state !== 'capturing') {
    return h(
      P.View as never,
      layoutProps(node, props, styles.card),
      header,
      h(Line, { text: stateWords(design), tone: 'text', testID: `${base}:state` }),
      reason,
      h(DesignProgress, { base, design }),
      h(Line, { text: data.error, tone: 'error' }),
    );
  }

  const capture = design.capture ?? { photos: 0, min_photos: 20, recommended_photos: 40, max_photos: 200, scale_bar_mm: null };
  const list = photos ?? [];
  const count = photos ? list.length : capture.photos;
  const barValue = Number(bar.replace(',', '.'));
  const barValid = bar.trim().length > 0 && Number.isFinite(barValue) && barValue >= SCALE_BAR_MIN_MM && barValue <= SCALE_BAR_MAX_MM;
  const enough = count >= capture.min_photos;
  const refresh = (): void => {
    setPhotoRound(r => r + 1);
    data.reload();
  };

  if (printed === undefined) {
    return h(P.View as never, layoutProps(node, props, styles.card), header, reason, h(Line, { text: 'Loading…' }));
  }
  // Step 1: the printed scale card (until a capture on this install has finished).
  if (printed === false && !haveCard) {
    const option = (value: Paper, label: string): unknown =>
      h(
        P.Pressable as never,
        {
          key: value,
          testID: `${base}:paper:${value}`,
          role: 'radio',
          accessibilityLabel: label,
          accessibilityState: { checked: paper === value },
          style: pressable({ ...(paper === value ? styles.optionOn : styles.option), flex: 1 }),
          onPress: () => setPaper(value),
        },
        h(P.Text as never, { style: styles.text }, label),
      );
    return h(
      P.View as never,
      layoutProps(node, props, styles.card),
      header,
      reason,
      h(P.Text as never, { style: styles.text }, 'First, print the Refab scale card once, at 100 % (actual size). You will reuse it for every scan.'),
      h(P.View as never, { role: 'radiogroup', accessibilityLabel: 'Paper', style: styles.row }, option('a4', 'A4'), option('letter', 'Letter')),
      h(
        P.View as never,
        { style: { ...styles.row, justifyContent: 'flex-end' } },
        h(ActionButton, {
          testID: `${base}:open-scale-card`,
          label: 'Open the scale card',
          tone: 'secondary',
          disabled: busy,
          onPress: event => run(event, 'openScaleCard', { paper }),
        }),
        h(ActionButton, { testID: `${base}:have-card`, label: 'I have it', tone: 'primary', onPress: () => setHaveCard(true) }),
      ),
      h(RunStatus, { state }),
    );
  }

  const device = kit.device;
  const Camera = device?.Camera as ((p: CameraProps) => unknown) | undefined;
  const poses = list.map(p => taken[p.file_id]?.pose).filter((p): p is PhotoPose => !!p);
  const takePhoto = (event: PressEventLike): void => {
    const handle = camera;
    if (!handle) return;
    run(
      event,
      'uploadPhoto',
      {
        designId,
        take: async () => {
          const photo = await handle.takePhoto();
          pending.current = photo;
          return photo;
        },
      },
      undefined,
      refresh,
    );
  };
  const tips = moreTips ? [...TIPS_SHORT, ...TIPS_MORE] : TIPS_SHORT;
  return h(
    P.View as never,
    layoutProps(node, props, styles.card),
    header,
    reason,
    // The check bar.
    h(P.Text as never, { style: styles.detail }, 'Measure the 100 mm bar on your printed card with a ruler:'),
    h(
      P.View as never,
      { style: styles.row },
      h(P.TextInput as never, {
        testID: `${base}:bar`,
        accessibilityLabel: 'The check bar measures, in mm',
        value: bar,
        keyboardType: 'numeric',
        onChangeText: setBar,
        style: { ...styles.input, flex: 1 },
      }),
      h(P.Text as never, { style: styles.text }, 'mm'),
    ),
    barValid ? null : h(Line, { text: `Enter what the bar measures, ${SCALE_BAR_MIN_MM}–${SCALE_BAR_MAX_MM} mm.`, tone: 'error', testID: `${base}:bar-hint` }),
    // The guidance.
    h(
      P.View as never,
      { style: { gap: 4 } },
      tips.map((tip, i) => h(P.Text as never, { key: i, style: styles.detail }, `• ${tip}`)),
      h(
        P.Pressable as never,
        { testID: `${base}:tips`, role: 'button', accessibilityLabel: moreTips ? 'Fewer tips' : 'More tips', style: pressable({ minHeight: 44, justifyContent: 'center' }), onPress: () => setMoreTips(m => !m) },
        h(P.Text as never, { style: styles.label }, moreTips ? 'Fewer tips' : 'More tips'),
      ),
    ),
    // The camera.
    Camera ? h(Camera as never, { testID: `${base}:camera`, onReady: setCamera }) : h(Line, { text: 'This phone has no camera Refab can use here.', tone: 'text' }),
    h(Rings, { base, poses }),
    h(
      P.Text as never,
      { testID: `${base}:count`, style: styles.text, accessibilityLiveRegion: 'polite' },
      `${count} ${count === 1 ? 'photo' : 'photos'} · ${capture.recommended_photos}–60 recommended, at least ${capture.min_photos}`,
    ),
    h(ActionButton, {
      testID: `${base}:shutter`,
      label: state.phase === 'busy' && state.name === 'uploadPhoto' ? 'Sending…' : 'Take photo',
      tone: 'primary',
      disabled: busy || !camera || count >= capture.max_photos,
      onPress: takePhoto,
    }),
    // The photos, newest first, each removable.
    list.length > 0
      ? h(
          P.View as never,
          { style: { gap: 2 } },
          [...list]
            .sort((a, b) => b.index - a.index)
            .map(p =>
              h(
                P.View as never,
                { key: p.file_id, style: { ...styles.row, justifyContent: 'space-between' } },
                taken[p.file_id] ? h(P.Image as never, { source: { uri: taken[p.file_id].uri }, accessible: false, style: { width: 40, height: 40, borderRadius: 6 } }) : null,
                h(P.Text as never, { style: { ...styles.text, flex: 1 } }, `Photo ${p.index}`),
                h(
                  P.Pressable as never,
                  {
                    testID: `${base}:remove:${p.file_id}`,
                    role: 'button',
                    accessibilityLabel: `Remove photo ${p.index}`,
                    disabled: busy,
                    style: pressable({ ...styles.iconButton, ...styles.secondary, paddingHorizontal: 0 }),
                    onPress: (event: PressEventLike) => run(event, 'removePhoto', { designId, fileId: p.file_id }, undefined, refresh),
                  },
                  h(P.Text as never, { accessible: false, style: { ...styles.secondaryText, fontSize: 20, lineHeight: 22 } }, '×'),
                ),
              ),
            ),
        )
      : null,
    h(ActionButton, {
      testID: `${base}:done`,
      label: 'Done',
      tone: enough ? 'primary' : 'secondary',
      disabled: busy || !enough || !barValid,
      onPress: event => run(event, 'finishCapture', { designId, scaleBarMm: barValue }, 'Sent. Your PC is building the scan.', refresh),
    }),
    enough ? null : h(Line, { text: `Take at least ${capture.min_photos - count} more to finish.`, testID: `${base}:need` }),
    h(RunStatus, { state }),
  );
};

// ---------------------------------------------------------------------------
// The approval button

/** May this version be approved, by the API: the design's latest, built, and the design in review. */
export function approvable(design: DesignInfo | undefined, version: DesignVersionInfo | undefined): boolean {
  return !!design && !!version && version.state === 'built' && design.state === 'review' && design.latest_version === version.version;
}

function ApproveDesignControl({ base, design, version, reload }: { base: string; design?: DesignInfo; version?: DesignVersionInfo; reload: () => void }): unknown {
  const { primitives: P, humanOnly } = useKit();
  const styles = useCardStyles();
  const { state, run } = useDesignRun();
  if (!humanOnly || !version) return null;
  if (version.state === 'approved' || version.approved) {
    return h(Line, { text: 'Approved for printing. Each print still asks for your OK.', tone: 'text', testID: `${base}:approved` });
  }
  if (!approvable(design, version)) return h(RunStatus, { state });
  // Approved before, and withdrawn (its files changed, or an update): said
  // plainly. Words only: the button below is the same human-only one.
  const again = needsReapproval(design)
    ? h(
        P.View as never,
        { testID: `${base}:reapproval`, accessibilityLiveRegion: 'polite', style: { gap: 2 } },
        h(P.Text as never, { style: styles.title }, REAPPROVAL_TITLE),
        h(P.Text as never, { style: styles.text }, REAPPROVAL_WORDS),
      )
    : null;
  return h(
    P.View as never,
    { style: { gap: 4 } },
    again,
    h(P.Text as never, { style: styles.detail }, 'Approving accepts this shape for printing. Each print still asks for your OK.'),
    h(ActionButton, {
      testID: `${base}:approve`,
      label: 'Approve for printing',
      tone: 'primary',
      disabled: state.phase === 'busy',
      onPress: event => run(event, 'approveDesign', { designVersionId: version.version_id }, 'Approved for printing.', reload),
    }),
    h(RunStatus, { state }),
  );
}

const ApproveDesignButtonView: ViewComponent = ({ node, props }: ViewProps) => {
  const { primitives: P, humanOnly } = useKit();
  const kit = useDesignKit();
  const styles = useCardStyles();
  const versionId = idProp(props, 'designVersionId');
  const data = useDesignData(kit, undefined, versionId);
  if (!humanOnly || !kit || !versionId) return h(Unavailable, { node, props, what: 'Design approval' });
  const base = testIdOf(node);
  const { design, version } = data;
  return h(
    P.View as never,
    layoutProps(node, props, styles.card),
    h(P.Text as never, { style: styles.title, role: 'header' }, design && version ? `${design.name} · version ${version.version}` : 'Design approval'),
    version && !approvable(design, version) && version.state !== 'approved'
      ? h(Line, { text: 'This version cannot be approved now: only the latest built version, while the design waits for review.', testID: `${base}:not-approvable` })
      : null,
    h(ApproveDesignControl, { base, design, version, reload: data.reload }),
    h(Line, { text: data.error, tone: 'error' }),
  );
};

// ---------------------------------------------------------------------------
// DesignPreview

/** Loads the model bytes the 3D view shows. */
function useModel(kit: DesignKit | undefined, glbId: string | undefined, pieces: { index: number; fileId: string }[] | undefined): { model?: ModelSource; error?: string } {
  const [state, setState] = useState<{ key?: string; model?: ModelSource; error?: string }>({});
  const key = pieces ? `pieces:${pieces.map(p => p.fileId).join(',')}` : glbId ? `glb:${glbId}` : undefined;
  useEffect(() => {
    if (!kit?.device || !key) return undefined;
    let live = true;
    const load = async (): Promise<ModelSource> => {
      if (pieces) {
        const stls = await Promise.all(pieces.map(async p => ({ index: p.index, bytes: await kit.api.fileBytes(p.fileId, MODEL_MAX_BYTES) })));
        return { kind: 'pieces', stls };
      }
      return { kind: 'glb', bytes: await kit.api.fileBytes(glbId as string, MODEL_MAX_BYTES) };
    };
    load().then(
      model => live && setState({ key, model }),
      () => live && setState({ key, error: 'Could not load the 3D preview.' }),
    );
    return () => {
      live = false;
    };
  }, [kit, key]);
  return state.key === key ? { model: state.model, error: state.error } : {};
}

function Renders({ base, renders }: { base: string; renders: { view: string; file_id: string }[] }): unknown {
  const { primitives: P } = useKit();
  const kit = useDesignKit();
  const [uris, setUris] = useState<Record<string, string>>({});
  const ids = renders.map(r => r.file_id).join(',');
  useEffect(() => {
    if (!kit || renders.length === 0) return undefined;
    let live = true;
    for (const r of renders) {
      kit.api.renderUri(r.file_id).then(uri => live && setUris(u => ({ ...u, [r.file_id]: uri })), noop);
    }
    return () => {
      live = false;
    };
  }, [kit, ids]);
  if (renders.length === 0) return null;
  return h(
    P.View as never,
    { style: { flexDirection: 'row', gap: SPACE.s } },
    renders.map(r =>
      uris[r.file_id]
        ? h(P.Image as never, {
            key: r.file_id,
            testID: `${base}:render:${r.view}`,
            source: { uri: uris[r.file_id] },
            accessibilityLabel: `Render, ${r.view} view`,
            style: { flex: 1, aspectRatio: 1, borderRadius: 8 },
          })
        : h(P.View as never, { key: r.file_id, style: { flex: 1, aspectRatio: 1 } }),
    ),
  );
}

const DesignPreviewView: ViewComponent = ({ node, props }: ViewProps) => {
  const { primitives: P } = useKit();
  const kit = useDesignKit();
  const styles = useCardStyles();
  const { color } = useTheme();
  const designId = idProp(props, 'designId');
  const versionId = idProp(props, 'designVersionId');
  const data = useDesignData(kit, designId, versionId);
  const [apart, setApart] = useState(false);
  const { design, version } = data;
  const builtPieces = version && version.pieces.length > 1 && version.pieces.every(p => p.file_id) ? version.pieces.map(p => ({ index: p.index, fileId: p.file_id as string })) : undefined;
  const glbId = version ? (version.files.glb ?? undefined) : design?.scan?.preview_file_id;
  const model = useModel(kit, glbId, apart ? builtPieces : undefined);
  if (!kit || !designId) return h(Unavailable, { node, props, what: 'The 3D preview' });
  const base = testIdOf(node);
  if (!design || (versionId && !version)) {
    return h(
      P.View as never,
      layoutProps(node, props, styles.card),
      h(P.Text as never, { style: styles.title, role: 'header' }, 'Design'),
      h(Line, { text: data.error ?? 'Loading…', tone: data.error ? 'error' : 'detail' }),
    );
  }
  const which = version ? `Version ${version.version}` : design.scan?.quality === 'model' ? 'Your model' : 'The scan';
  const size = version ? version.bounding_box_mm : design.scan?.bounding_box_mm;
  const ModelView = kit.device?.ModelView as ((p: ModelViewProps) => unknown) | undefined;
  const lines: unknown[] = [];

  if (version?.state === 'building') {
    lines.push(design.progress ? h(DesignProgress, { key: 'progress', base, design }) : h(Line, { key: 'building', text: `Building version ${version.version}…` }));
  } else if (version?.state === 'build_failed') {
    lines.push(h(Line, { key: 'failed', text: `Version ${version.version} could not be built.`, tone: 'error', testID: `${base}:build-failed` }));
    if (version.errors[0]) lines.push(h(Line, { key: 'error', text: version.errors[0].message }));
  } else if (ModelView && glbId) {
    lines.push(
      model.model
        ? h(ModelView as never, {
            key: 'model',
            testID: `${base}:model`,
            model: model.model,
            accessibilityLabel: `3D view of ${design.name}, ${which.toLowerCase()}${size ? `, ${formatSize(size)}` : ''}`,
          })
        : h(Line, { key: 'model-loading', text: model.error ?? 'Loading the 3D view…', tone: model.error ? 'error' : 'detail' }),
    );
  }
  if (size) lines.push(h(Line, { key: 'size', text: `Size: ${formatSize(size)}`, tone: 'text', testID: `${base}:size` }));

  if (version) {
    if (version.key_dimensions.length > 0) {
      lines.push(
        h(
          P.View as never,
          { key: 'dims', testID: `${base}:dimensions`, style: { gap: 2 } },
          h(P.Text as never, { style: styles.label }, 'Key dimensions'),
          version.key_dimensions.map((d, i) =>
            h(
              P.View as never,
              { key: i, style: { flexDirection: 'row', justifyContent: 'space-between', gap: SPACE.s } },
              h(P.Text as never, { style: { ...styles.text, flex: 1 } }, d.name),
              h(P.Text as never, { style: styles.title }, formatDimension(d)),
            ),
          ),
        ),
      );
    }
    const t = version.target;
    if (t) {
      const fit = version.fits_target === true ? 'it fits' : version.fits_target === false ? (version.pieces.length > 0 ? 'split to fit' : 'too large: it needs a split') : undefined;
      lines.push(
        h(Line, {
          key: 'target',
          testID: `${base}:target`,
          text: `For ${t.printer_name} (${formatSize(t.build_volume_mm)})${t.chosen === 'largest' ? ', the largest printer, as none was chosen' : ''}${fit ? `: ${fit}` : ''}`,
        }),
      );
    } else {
      lines.push(h(Line, { key: 'target', testID: `${base}:target`, text: 'No printer to fit it to yet.' }));
    }
    if (version.pieces.length > 0) {
      const joint = jointOf(version);
      lines.push(
        h(
          P.View as never,
          { key: 'pieces', testID: `${base}:pieces`, style: { gap: 2 } },
          h(P.Text as never, { style: styles.label }, `${version.pieces.length} pieces${joint ? `, joined with ${joint}` : ''}`),
          version.pieces.map(p => {
            const tooLarge = p.fits_target === false;
            return h(
              P.Text as never,
              { key: p.index, testID: `${base}:piece:${p.index}`, style: tooLarge ? { ...styles.text, color: color.stop } : styles.text },
              `${p.index} · ${p.kind === 'dowels' ? 'dowels, ' : ''}${formatSize(p.bounding_box_mm)}${tooLarge ? ' · too large for the printer' : ''}`,
            );
          }),
          builtPieces && ModelView
            ? h(
                P.Pressable as never,
                {
                  testID: `${base}:apart`,
                  role: 'switch',
                  accessibilityLabel: 'Show the pieces apart',
                  accessibilityState: { checked: apart },
                  style: pressable({ minHeight: 44, justifyContent: 'center' }),
                  onPress: () => setApart(a => !a),
                },
                h(P.Text as never, { style: styles.label }, apart ? 'Show the whole part' : 'Show the pieces apart'),
              )
            : null,
        ),
      );
    }
    for (const w of version.warnings) lines.push(h(Line, { key: `w:${w.code}`, text: w.message }));
  } else if (design.scan) {
    const s = design.scan;
    const notes = [
      s.quality === 'draft' ? 'A coarse draft scan' : s.quality === 'full' ? 'A full-quality scan' : undefined,
      s.fell_back ? 'made on the processor' : undefined,
      s.scale?.confidence === 'low' ? 'the scale is less certain than usual' : undefined,
    ].filter(Boolean);
    if (notes.length > 0) lines.push(h(Line, { key: 'scan', text: notes.join(', ') + '.' }));
  } else {
    lines.push(h(Line, { key: 'no-scan', text: stateWords(design) }));
    lines.push(h(DesignProgress, { key: 'progress', base, design }));
  }

  return h(
    P.View as never,
    layoutProps(node, props, styles.card),
    h(P.Text as never, { style: styles.label }, which),
    h(P.Text as never, { testID: `${base}:title`, style: styles.title, role: 'header' }, `${design.name} · ${which}`),
    version?.change.summary ? h(Line, { text: version.change.summary }) : null,
    lines,
    h(Renders, { base, renders: version ? version.renders : (design.scan?.renders ?? []) }),
    // Pinned by the app, not the agent: the API decides whether it shows.
    version ? h(ApproveDesignControl, { base, design, version, reload: data.reload }) : null,
    h(Line, { text: data.error, tone: 'error' }),
  );
};

/** Views of the Photos → CAD cards, by component type (registered with the Refab catalog's). */
export const designViews: Readonly<Record<string, ViewComponent>> = {
  CaptureCard: CaptureCardView,
  DesignPreview: DesignPreviewView,
  ApproveDesignButton: ApproveDesignButtonView,
};

