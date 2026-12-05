// The design tokens (app-ui.md, "Design" → "Look"): the colours of the spec,
// readable text in light and dark, and the spec's set of icons.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { ICONS } from '../src/theme/icons.ts';
import { contrast, PALETTES, STROKE, TOUCH, TYPE } from '../src/theme/tokens.ts';

test('tokens: the spec\'s colours, light and dark', () => {
  const spec = {
    light: { background: '#FAFAF8', surface: '#FFFFFF', text: '#16181B', muted: '#5E636B', hairline: '#E6E6E1', accent: '#2457D6', stop: '#C62828' },
    dark: { background: '#111214', surface: '#1A1C1F', text: '#F2F2F0', muted: '#A3A8B0', hairline: '#2C2F34', accent: '#6F95F2', stop: '#E05252' },
  } as const;
  for (const scheme of ['light', 'dark'] as const) {
    for (const [name, value] of Object.entries(spec[scheme])) assert.equal(PALETTES[scheme][name as keyof (typeof spec)['light']], value, `${scheme} ${name}`);
    assert.equal(PALETTES[scheme].ready, '#2E7D4F');
    assert.equal(PALETTES[scheme].needsYou, '#B26A00');
    assert.equal(PALETTES[scheme].offline, '#8A8F98');
  }
  assert.deepEqual(Object.keys(PALETTES.dark).sort(), Object.keys(PALETTES.light).sort());
});

test('tokens: text meets 4.5:1 on what it sits on', () => {
  for (const scheme of ['light', 'dark'] as const) {
    const p = PALETTES[scheme];
    for (const [fg, bg] of [
      [p.text, p.background],
      [p.text, p.surface],
      [p.muted, p.surface],
      [p.muted, p.background],
      [p.text, p.tile],
      [p.onAccent, p.accent],
      [p.onStop, p.stop],
    ] as const) {
      assert.ok(contrast(fg, bg) >= 4.5, `${scheme}: ${fg} on ${bg} is ${contrast(fg, bg).toFixed(2)}`);
    }
  }
  assert.equal(contrast('#FFFFFF', '#000000').toFixed(0), '21');
});

test('tokens: sizes, strokes and the icon set', () => {
  assert.deepEqual(TYPE, { meta: 13, secondary: 15, body: 16, title: 20, heading: 26, big: 30 });
  assert.equal(TOUCH.min, 44);
  assert.ok(STROKE >= 1.8 && STROKE <= 2);
  for (const name of ['menu', 'back', 'close', 'stop', 'pause', 'play', 'plus', 'send', 'printer', 'list', 'folder', 'settings', 'file', 'camera', 'chat', 'share']) {
    assert.ok(name in ICONS, `the icon ${name}`);
  }
});
