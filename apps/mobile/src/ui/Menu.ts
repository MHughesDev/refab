// The menu (app-ui.md, "Menu"): Printers, Jobs, Projects and Settings as
// rows that say what they hold, and `Stop everything` (the kill switch) at the bottom.
// Printers (app-ui.md, "Printers and the printer page") lists each printer:
// its mark, its name, its status word and at most one fact; a tap opens its
// page. `Add printer` is the screen's one primary button.

import { useEffect, useState } from 'react';
import type { HumanOnlyGate } from '#a2ui';
import type { RefabClient } from '../api/client.ts';
import type { JobRecord } from '../api/pending.ts';
import type { ProjectSummary } from '../api/projects.ts';
import { chipOf, jobsCount, printerLine, printersCount } from '../status/frame.ts';
import type { StripItem } from '../status/strip.ts';
import { SPACE, useTheme } from '../theme/index.ts';
import { Button, h, LinkRow, usePlatform } from './kit.ts';
import { projectsCount } from './project-words.ts';
import { KillSwitchControl } from './Safety.ts';

export type MenuEntry = 'printers' | 'jobs' | 'projects' | 'settings';

/** The menu's Projects line (`5 saved`): read when the menu opens; nothing while it fails. */
function useProjectsLine(client: RefabClient): string | undefined {
  const [list, setList] = useState<ProjectSummary[] | null>(null);
  useEffect(() => {
    let live = true;
    client.listProjects({ status: 'active' }).then(
      l => live && setList(l),
      () => undefined,
    );
    return () => {
      live = false;
    };
  }, [client]);
  return projectsCount(list);
}

export function MenuBody({
  gate,
  client,
  items,
  jobs,
  killSwitchOn,
  onOpen,
  onChanged,
}: {
  gate: HumanOnlyGate;
  client: RefabClient;
  items: readonly StripItem[];
  jobs: readonly JobRecord[] | null;
  killSwitchOn: boolean;
  onOpen: (entry: MenuEntry) => void;
  onChanged: () => void;
}): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const { styles: s } = useTheme();
  const count = jobsCount(jobs);
  const projects = useProjectsLine(client);
  return h(
    P.View as never,
    { testID: 'menu', style: { gap: SPACE.xxl } },
    h(
      P.View as never,
      null,
      h(LinkRow, { testID: 'menu:printers', icon: 'printer', label: 'Printers', detail: printersCount(items), onPress: () => onOpen('printers') }),
      h(LinkRow, { testID: 'menu:jobs', icon: 'list', label: 'Jobs', detail: count.line, badge: count.badge, onPress: () => onOpen('jobs') }),
      h(LinkRow, { testID: 'menu:projects', icon: 'folder', label: 'Projects', detail: projects, onPress: () => onOpen('projects') }),
      h(LinkRow, { testID: 'menu:settings', icon: 'settings', label: 'Settings', detail: 'Approvals, limits, API key', last: true, onPress: () => onOpen('settings') }),
    ),
    h(P.View as never, { style: { ...s.hairline } }),
    h(KillSwitchControl, { gate, client, engaged: killSwitchOn, onDone: onChanged }),
  );
}

export function PrintersBody({
  printers,
  needsYou,
  nowS,
  onPrinter,
}: {
  printers: readonly StripItem[];
  /** Printers with a job waiting for the person. */
  needsYou: ReadonlySet<string>;
  nowS: number;
  onPrinter: (printerId: string) => void;
}): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const { styles: s } = useTheme();
  if (printers.length === 0) {
    return h(
      P.View as never,
      { testID: 'printers', style: { paddingVertical: SPACE.xxl, alignItems: 'center' } },
      h(P.Text as never, { testID: 'printers:none', style: s.title }, 'No printers yet'),
    );
  }
  return h(
    P.View as never,
    { testID: 'printers' },
    printers.map((p, i) => {
      const chip = chipOf(p, needsYou);
      return h(LinkRow, {
        key: p.printerId,
        testID: `printers:${p.printerId}`,
        label: p.name,
        detail: printerLine(p, needsYou, nowS),
        mark: { mark: chip.mark, progressPct: p.progressPct },
        last: i === printers.length - 1,
        onPress: () => onPrinter(p.printerId),
      });
    }),
  );
}

/** The Printers screen's footer: its one primary button. */
export function AddPrinterButton({ onAdd }: { onAdd: () => void }): ReturnType<typeof h> {
  return h(Button, { testID: 'printers:add', label: 'Add printer', tone: 'primary', icon: 'plus', onPress: onAdd });
}
