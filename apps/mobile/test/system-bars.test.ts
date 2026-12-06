// The app fits inside Android's status and navigation bars (app-ui.md,
// "Look"). Seen in the 0.1.0 test: ☰ under the clock, Stop over the Wi-Fi
// and battery icons, the bottom of Settings under the navigation bar.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mountApp } from '../testkit/app.ts';
import { flush } from '../testkit/render.ts';
import { coveredInsets, NO_INSETS } from '../src/ui/system-bars.ts';
import type { SystemBarsReading } from '../src/ui/system-bars.ts';

// A 1080 × 2400 phone at density 2.75: a 132 px status bar and a 66 px
// gesture bar, and the app drawn edge to edge under both.
const EDGE_TO_EDGE: SystemBarsReading = { bars: [0, 132, 0, 66], content: [0, 0, 1080, 2400], window: [1080, 2400], density: 2.75 };

test('the_app_keeps_out_from_under_the_system_bars', async () => {
  // Drawn under the bars: pad by the bars.
  assert.deepEqual(coveredInsets(EDGE_TO_EDGE), { top: 48, bottom: 24, left: 0, right: 0 });
  // Android already laid the app out between the bars: no padding twice.
  assert.deepEqual(coveredInsets({ ...EDGE_TO_EDGE, content: [0, 132, 1080, 2202] }), NO_INSETS);
  // Landscape with the navigation bar on the right.
  assert.deepEqual(coveredInsets({ bars: [0, 66, 132, 0], content: [0, 0, 2400, 1080], window: [2400, 1080], density: 2.75 }), {
    top: 24,
    bottom: 0,
    left: 0,
    right: 48,
  });
  // Nothing readable yet, or a garbled reading: no padding.
  assert.deepEqual(coveredInsets(null), NO_INSETS);
  assert.deepEqual(coveredInsets({ bars: [], content: [], window: [], density: 0 } as SystemBarsReading), NO_INSETS);

  // The app's root takes the padding, and reads again when told the bars moved.
  let reading: SystemBarsReading | null = null;
  let changed: (() => void) | undefined;
  const app = await mountApp({
    paired: true,
    systemBars: {
      read: async () => reading,
      onChange: listener => {
        changed = listener;
        return () => undefined;
      },
    },
  });
  const root = (): Record<string, unknown> => app.view.find('system-bars')!.props.style as Record<string, unknown>;
  assert.equal(root().paddingTop, 0);
  reading = EDGE_TO_EDGE;
  changed?.();
  await flush();
  assert.equal(root().paddingTop, 48);
  assert.equal(root().paddingBottom, 24);
});
