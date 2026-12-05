// Settings › Agent access (app-ui.md, "Settings → Agent access"; ADR-0059,
// W-10): the same one choice as the Windows app's Phones & agents › Agent
// access, Limited or Full, for every agent on this install.
//
// The app's own card, placed by the app and never by an agent: no A2UI
// message, tool or Assistant reply shows, fills or presses it, and nothing
// about it goes to the Assistant (CLAUDE.md rule 6). Opening Settings only
// reads `GET /v1/agents/access`; a tap on the other option, the person's own
// press, sends one `PUT /v1/agents/access` with the phone's credential. The
// shown value changes only when the PC answers; a refusal shows in its own
// words and the old value stays.

import { useEffect, useRef, useState } from 'react';
import { userActivationFromPress } from '#a2ui';
import type { AgentAccessLevel, RefabClient } from '../api/client.ts';
import { pressable, SPACE, useTheme } from '../theme/index.ts';
import { GroupLabel, h, usePlatform } from './kit.ts';
import type { PressEvent } from './kit.ts';

/** The card's words, exactly as app-ui.md gives them. */
export const AGENT_ACCESS_WORDS = {
  title: 'Agent access',
  limited: 'Limited',
  full: 'Full',
  limitedLine: 'Agents can look, design and prepare prints.',
  fullLine: 'Agents can also ask to print and control printers. You still approve every print.',
} as const;

const OPTIONS: ReadonlyArray<{ level: AgentAccessLevel; label: string; line: string }> = [
  { level: 'limited', label: AGENT_ACCESS_WORDS.limited, line: AGENT_ACCESS_WORDS.limitedLine },
  { level: 'full', label: AGENT_ACCESS_WORDS.full, line: AGENT_ACCESS_WORDS.fullLine },
];

/** True only for a real press (rule 6): a call without the press's event does nothing. */
function pressed(event: PressEvent | undefined): boolean {
  try {
    userActivationFromPress(event as never);
    return true;
  } catch {
    return false;
  }
}

export function AgentAccessCard({ client }: { client: Pick<RefabClient, 'getAgentAccess' | 'setAgentAccess'> }): ReturnType<typeof h> | null {
  const { primitives: P } = usePlatform();
  const { styles: s } = useTheme();
  const [level, setLevel] = useState<AgentAccessLevel | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const live = useRef(true);
  useEffect(() => {
    live.current = true;
    client.getAgentAccess().then(
      l => live.current && setLevel(l),
      () => undefined,
    );
    return () => {
      live.current = false;
    };
  }, [client]);

  // An older PC without the route: no card.
  if (level === null) return null;

  const choose = (next: AgentAccessLevel, event: PressEvent | undefined): void => {
    if (busy || next === level || !pressed(event)) return;
    setBusy(true);
    setError(null);
    client.setAgentAccess(next).then(
      now => {
        if (!live.current) return;
        setLevel(now);
        setBusy(false);
      },
      (e: unknown) => {
        if (!live.current) return;
        setError(e instanceof Error ? e.message : 'That did not go through. Nothing changed.');
        setBusy(false);
      },
    );
  };

  return h(
    P.View as never,
    { testID: 'settings:agent-access', style: { gap: SPACE.s } },
    h(GroupLabel, { text: AGENT_ACCESS_WORDS.title }),
    OPTIONS.map(o =>
      h(
        P.Pressable as never,
        {
          key: o.level,
          testID: `settings:agent-access:${o.level}`,
          role: 'radio',
          accessibilityLabel: `${o.label}. ${o.line}`,
          accessibilityState: { checked: level === o.level, disabled: busy },
          disabled: busy,
          style: pressable({ ...(level === o.level ? s.optionOn : s.option), paddingVertical: SPACE.s }),
          onPress: (e: PressEvent) => choose(o.level, e),
        },
        h(P.Text as never, { style: s.strong }, o.label),
        h(P.Text as never, { style: s.secondary }, o.line),
      ),
    ),
    error ? h(P.Text as never, { testID: 'settings:agent-access:error', style: s.secondary, accessibilityLiveRegion: 'polite' }, error) : null,
  );
}
