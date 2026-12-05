// Third-party notices (docs/licensing.md item 7): A2UI's licence and NOTICE
// in full, @a2ui/web_core's licence, and every production package with its
// licence, and every Java and Kotlin library in the Android app with its
// licence. Opened from the `Open-source licences` link in Settings.

import { useState } from 'react';
import { A2UI_LICENCE, A2UI_NOTICE, A2UI_WEB_CORE_LICENCE, A2UI_WEB_CORE_NOTICE, MAVEN_MODULES, PACKAGES } from '../notices/generated.ts';
import { useTheme } from '../theme/index.ts';
import { Button, h, Screen, usePlatform } from './kit.ts';

export function NoticesScreen({ onBack }: { onBack: () => void }): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const { styles } = useTheme();
  const mono = styles.meta;
  const [showAll, setShowAll] = useState(false);
  return h(
    Screen,
    { testID: 'notices', title: 'Open-source licences', onBack },
    h(
      P.Text as never,
      { style: styles.body },
      'Refab uses open-source software. The A2UI specification and catalog (Google LLC, Apache License 2.0) define the cards in the Assistant chat.',
    ),
    h(P.Text as never, { style: styles.strong, role: 'header' }, 'A2UI: NOTICE'),
    h(P.Text as never, { testID: 'notices:a2ui-notice', style: mono, selectable: true }, A2UI_NOTICE),
    h(P.Text as never, { style: styles.strong, role: 'header' }, 'A2UI: Apache License 2.0'),
    h(P.Text as never, { testID: 'notices:a2ui-licence', style: mono, selectable: true }, A2UI_LICENCE),
    A2UI_WEB_CORE_NOTICE ? h(P.Text as never, { style: mono, selectable: true }, A2UI_WEB_CORE_NOTICE) : null,
    A2UI_WEB_CORE_LICENCE && A2UI_WEB_CORE_LICENCE !== A2UI_LICENCE
      ? h(P.Text as never, { testID: 'notices:web-core-licence', style: mono, selectable: true }, A2UI_WEB_CORE_LICENCE)
      : null,
    h(P.Text as never, { style: styles.strong, role: 'header' }, `Packages (${PACKAGES.length})`),
    showAll
      ? PACKAGES.map(p => h(P.Text as never, { key: p.name, style: styles.meta }, p.usedUnder === p.licence ? `${p.name} ${p.versions}: ${p.licence}` : `${p.name} ${p.versions}: ${p.usedUnder} (offered as ${p.licence})`))
      : null,
    showAll ? h(P.Text as never, { style: styles.strong, role: 'header' }, `Android libraries (${MAVEN_MODULES.length})`) : null,
    showAll
      ? MAVEN_MODULES.map(m => h(P.Text as never, { key: m.module, style: styles.meta }, `${m.module} ${m.version}: ${m.licence}`))
      : h(Button, { testID: 'notices:show-packages', label: 'Show every package and its licence', tone: 'secondary', onPress: () => setShowAll(true) }),
  );
}
