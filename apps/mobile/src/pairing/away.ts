// Away from home (W-09, ADR-0058; app-ui.md, "Away from home"): whether
// this phone was paired with the PC's welcome-screen tick `Also let this
// phone reach Refab away from home`. The phone only shows it: it never
// turns the link or its own remote access on. The link is set up by itself
// whenever the PC's local address does not answer (link/path.ts).

import type { PairedServer } from '../api/client.ts';

/** The chat's first screen, for a phone paired with away from home on. */
export const AWAY_FROM_HOME_CHAT_LINE = 'Away from home: on. Refab works on mobile data and other Wi-Fi too.';

/** Settings' line, by how this phone was paired. */
export const AWAY_FROM_HOME_WORDS = {
  on: 'Away from home: on',
  off: 'Away from home: off. Turn it on for this phone in Refab on your PC, under Phones & agents.',
  noKeys: 'Away from home: pair this phone again to use it.',
} as const;

/** Settings' line for `paired`. */
export function awayFromHomeLine(paired: Pick<PairedServer, 'link' | 'awayFromHome'>): string {
  if (!paired.link) return AWAY_FROM_HOME_WORDS.noKeys;
  return paired.awayFromHome === true ? AWAY_FROM_HOME_WORDS.on : AWAY_FROM_HOME_WORDS.off;
}
