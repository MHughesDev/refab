// Third-party notices (docs/licensing.md item 7): A2UI's licence and NOTICE
// in full, @a2ui/web_core's licence, and every production package with its
// licence.

import { useState } from 'react';
import { A2UI_LICENCE, A2UI_NOTICE, A2UI_WEB_CORE_LICENCE, A2UI_WEB_CORE_NOTICE, PACKAGES } from '../notices/generated.ts';
import { Button, h, styles, usePlatform } from './kit.ts';

const mono = { fontFamily: 'monospace', fontSize: 11 } as const;

export function NoticesScreen(): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const [showAll, setShowAll] = useState(false);
  return h(
    P.ScrollView as never,
    { testID: 'notices', contentContainerStyle: { gap: 12 } },
    h(P.Text as never, { style: styles.title, role: 'header' }, 'Third-party notices'),
    h(
      P.Text as never,
      { style: styles.body },
      'Refab uses open-source software. The A2UI specification and catalog (Google LLC, Apache License 2.0) define the cards in the Assistant chat.',
    ),
    h(P.Text as never, { style: styles.heading, role: 'header' }, 'A2UI: NOTICE'),
    h(P.Text as never, { testID: 'notices:a2ui-notice', style: mono, selectable: true }, A2UI_NOTICE),
    h(P.Text as never, { style: styles.heading, role: 'header' }, 'A2UI: Apache License 2.0'),
    h(P.Text as never, { testID: 'notices:a2ui-licence', style: mono, selectable: true }, A2UI_LICENCE),
    A2UI_WEB_CORE_NOTICE ? h(P.Text as never, { style: mono, selectable: true }, A2UI_WEB_CORE_NOTICE) : null,
    A2UI_WEB_CORE_LICENCE && A2UI_WEB_CORE_LICENCE !== A2UI_LICENCE
      ? h(P.Text as never, { testID: 'notices:web-core-licence', style: mono, selectable: true }, A2UI_WEB_CORE_LICENCE)
      : null,
    h(P.Text as never, { style: styles.heading, role: 'header' }, `Packages (${PACKAGES.length})`),
    showAll
      ? PACKAGES.map(p => h(P.Text as never, { key: p.name, style: styles.detail }, p.usedUnder === p.licence ? `${p.name} ${p.versions}: ${p.licence}` : `${p.name} ${p.versions}: ${p.usedUnder} (offered as ${p.licence})`))
      : h(Button, { testID: 'notices:show-packages', label: 'Show every package and its licence', tone: 'secondary', onPress: () => setShowAll(true) }),
  );
}
