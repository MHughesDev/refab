// A printer's profile rows (app-ui.md, "This printer" on the printer page,
// and Add printer's `Is this right?`): each value with its small source
// mark, a dot in the source's colour and its plain word (`From printer`,
// `Usual for this model`, `Set by you`, `Told the Assistant`
// or `Checked by you` for a value an agent set). The status colours are for
// the dot, never for text.

import type { ReactNode } from 'react';
import { factSourceWords, SOURCE_WORDS } from '../status/profile.ts';
import type { ProfileFact, ProfileSource } from '../status/profile.ts';
import { SPACE, useTheme } from '../theme/index.ts';
import { h, usePlatform } from './kit.ts';

export function SourceMark({ testID, source, words }: { testID?: string; source: ProfileSource; words?: string }): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const { styles: s, color } = useTheme();
  const dot = source === 'detected' ? color.ready : source === 'catalog' ? color.needsYou : color.accent;
  return h(
    P.View as never,
    { testID, style: { ...s.inline, gap: SPACE.xs } },
    h(P.View as never, { accessible: false, style: { width: 8, height: 8, borderRadius: 4, backgroundColor: dot } }),
    h(P.Text as never, { style: s.meta }, words ?? SOURCE_WORDS[source]),
  );
}

/**
 * The rows, each `label · value` with the value's mark under it; `base`
 * names them (`<base>:<id>`). `under` adds a row's own controls beneath it
 * (Undo under a value an agent set).
 */
export function ProfileRows({ base, facts, under }: { base: string; facts: readonly ProfileFact[]; under?: (fact: ProfileFact) => ReactNode }): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const { styles: s } = useTheme();
  return h(
    P.View as never,
    null,
    facts.map((f, i) => {
      const last = i === facts.length - 1;
      const extra = under?.(f) ?? null;
      return h(
        P.View as never,
        { key: f.id, style: extra && !last ? { borderBottomWidth: 1, borderColor: s.hairline.backgroundColor, paddingBottom: SPACE.s } : undefined },
        h(
          P.View as never,
          {
            testID: `${base}:${f.id}`,
            accessibilityLabel: [f.label, f.value, factSourceWords(f)].filter(Boolean).join(', '),
            style: { ...s.row, minHeight: 48, ...(last || extra ? { borderBottomWidth: 0 } : {}) },
          },
          h(P.Text as never, { style: { ...s.body, flex: 1 } }, f.label),
          h(
            P.View as never,
            { style: { alignItems: 'flex-end', gap: 2 } },
            h(P.Text as never, { style: s.secondaryStrong }, f.value),
            f.source ? h(SourceMark, { testID: `${base}:${f.id}:mark`, source: f.source, words: factSourceWords(f) }) : null,
          ),
        ),
        extra,
      );
    }),
  );
}
