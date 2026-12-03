// The printer page (app-ui.md, "Printers and the printer page"): a full
// screen for one printer, opened from its chip or from Printers. Back, the
// name and the printer's Stop on top; then, each only when it applies: its
// status and progress, two big temperature tiles, its controls (M1-18) as
// its state allows, Up next (its running and queued jobs, each with the
// human-only × Cancel), This printer (its profile from the API, each value
// with its source, and `Change`, which opens the profile form), its
// approval mode (a tap opens its settings), Recent prints, and `Ask about this printer`, which
// only fills the composer. Everything comes from the API the chips read;
// nothing here creates or starts a job.

import { useEffect, useState } from 'react';
import type { HumanOnlyGate, RefabA2uiSession } from '#a2ui';
import type { RefabClient } from '../api/client.ts';
import type { PrinterProfile, PrinterRecord } from '../api/types.ts';
import { readPrinterProfile } from '../status/profile.ts';
import { leftLabel } from '../status/strip.ts';
import type { HeaterReading, StripItem } from '../status/strip.ts';
import { SPACE, useTheme } from '../theme/index.ts';
import { ControlRow } from './Controls.ts';
import type { ControlTarget } from './Controls.ts';
import type { HeaderChip } from './Header.ts';
import { PrinterJobs, RecentPrints } from './Jobs.ts';
import { Button, GroupLabel, h, LinkRow, Mark, Screen, usePlatform } from './kit.ts';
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
  onAsk,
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
  onAsk: () => void;
}): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const { styles: s } = useTheme();
  const base = `printer:${item.printerId}`;
  const job = target?.job;
  const running = target?.printer === 'printing' || target?.printer === 'paused';
  const pct = item.progressPct !== undefined ? Math.round(item.progressPct) : undefined;
  const profile = usePrinterProfile(client, item.printerId, tick);
  const facts = printer ? readPrinterProfile(printer, profile) : [];
  const offline = item.mark === 'offline';
  const progressLine = [item.layer !== undefined ? `Layer ${item.layer}` : undefined, leftLabel(item.etaS)].filter(Boolean).join(' · ');

  return h(
    Screen,
    {
      testID: base,
      title: item.name,
      onBack,
      // Stop is always on the printer's page, whatever its state (human-only, one tap).
      right: h(StopButton, { gate, printerId: item.printerId, name: item.name, short: true, compact: true, onDone: onChanged }),
    },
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
          h(ProfileRows, { base: `${base}:profile`, facts }),
          h(Button, { testID: `${base}:profile:change`, label: 'Change', tone: 'secondary', compact: true, onPress: onProfile }),
        )
      : null,
    // 6. Approvals
    h(LinkRow, { testID: `${base}:settings`, icon: 'settings', label: 'Before each print', detail: item.approvalLabel, onPress: onSettings }),
    // 7. Recent prints
    h(RecentPrints, { client, printerId: item.printerId, tick, nowS }),
    // 8. Ask: fills the composer, sends nothing
    h(LinkRow, { testID: `${base}:ask`, icon: 'chat', label: 'Ask about this printer', last: true, onPress: onAsk }),
  );
}
