// The design (app-ui.md, "Design"): colours only from the one theme module,
// light and dark, 44-point touch targets, plain words on every screen, the
// empty chat's suggestions. The app is rendered with the icon primitives
// (react-native-svg's shapes as host types) and the phone's colour scheme.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readdirSync, readFileSync, statSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import type { ReactTestInstance } from 'react-test-renderer';
import type { NativePrimitives } from '#a2ui';
import { suggestions } from '../src/status/frame.ts';
import { contrast, PALETTES } from '../src/theme/index.ts';
import type { ColorScheme, Palette } from '../src/theme/index.ts';
import { App } from '../src/ui/App.ts';
import type { Platform } from '../src/ui/kit.ts';
import { h } from '../src/ui/kit.ts';
import { pairedStorage } from '../testkit/app.ts';
import { NOW_S } from '../testkit/fake-pc.ts';
import type { FakePc } from '../testkit/fake-pc.ts';
import { createElement, flush, mount, press, TEST_PRIMITIVES, textOf } from '../testkit/render.ts';
import type { Mounted } from '../testkit/render.ts';
import { FramePc, withLogbook } from './frame-pc.ts';
import { backToChat, openJobs, openMenu, openPrinter, openPrinters, openProject, openProjects, openSettings } from './nav.ts';

const SRC = fileURLToPath(new URL('../src/', import.meta.url));

/** The app as on a phone set to this scheme, with the icon shapes drawn. */
async function mountThemed(pc: FakePc, scheme: ColorScheme): Promise<Mounted> {
  const primitives: NativePrimitives = { ...TEST_PRIMITIVES, Svg: 'Svg', Path: 'Path', Rect: 'Rect', Circle: 'Circle', useColorScheme: () => scheme };
  const platform: Platform = {
    primitives,
    transport: pc,
    storage: await pairedStorage(pc),
    QrScanner: ({ testID }) => h('View' as never, { testID }),
    pickFile: async () => undefined,
    openUrl: () => undefined,
    defaultPhoneName: 'Test phone',
    now: () => NOW_S * 1000,
    refreshMs: 0,
  };
  const view = await mount(createElement(App as never, { platform }));
  await flush();
  return view;
}

/** A host element's style, as drawn when not pressed. */
function styleOf(i: ReactTestInstance): Record<string, unknown> {
  const raw = typeof i.props.style === 'function' ? (i.props.style as (s: { pressed: boolean }) => unknown)({ pressed: false }) : i.props.style;
  const flat = (s: unknown): Record<string, unknown> => (Array.isArray(s) ? Object.assign({}, ...s.map(flat)) : ((s as Record<string, unknown>) ?? {}));
  return flat(raw);
}

const COLOUR_KEYS = ['color', 'backgroundColor', 'borderColor', 'borderTopColor', 'borderBottomColor', 'tintColor', 'placeholderTextColor', 'shadowColor'];

/** Every colour the screen draws with: styles, and the icons' stroke and fill. */
function coloursOf(view: Mounted): Set<string> {
  const out = new Set<string>();
  for (const i of view.findAll(() => true)) {
    const s = styleOf(i);
    for (const k of COLOUR_KEYS) if (typeof s[k] === 'string') out.add(s[k] as string);
    for (const k of ['stroke', 'fill', 'placeholderTextColor']) if (typeof i.props[k] === 'string') out.add(i.props[k] as string);
  }
  out.delete('none');
  out.delete('transparent');
  return out;
}

/** The screens a person reaches, each visited once; `visit` runs on each. */
async function walk(view: Mounted, visit: (where: string) => void): Promise<void> {
  visit('chat');
  if (view.find('header:stop')) {
    await press(view.find('header:stop'));
    if (view.find('stop-sheet')) visit('stop sheet');
    await backToChat(view);
  }
  await openMenu(view);
  visit('menu');
  await openPrinters(view);
  visit('printers');
  for (const row of view.byTestId(/^printers:prn_[^:]+$/).map(r => String(r.props.testID).slice('printers:'.length))) {
    await openPrinter(view, row);
    visit(`printer ${row}`);
    // The logbook's sheet and screen, and a suggested change.
    await press(view.find(`printer:${row}:log:add`));
    visit(`log a change on ${row}`);
    await press(view.find('log-change:earlier'));
    visit(`log a change earlier on ${row}`);
    await press(view.find('log-change:scrim'));
    if (view.find(`printer:${row}:log:see-all`)) {
      await press(view.find(`printer:${row}:log:see-all`));
      visit(`logbook of ${row}`);
      await openPrinter(view, row);
    }
    for (const p of view.byTestId(new RegExp(`^printer:${row}:proposal:[^:]+$`)).map(r => String(r.props.testID))) {
      await press(view.find(p));
      visit(`suggested change on ${row}`);
      await openPrinter(view, row);
    }
  }
  await openJobs(view);
  visit('jobs');
  await openProjects(view);
  visit('projects');
  for (const row of view.byTestId(/^projects:prj_[^:]+$/).map(r => String(r.props.testID).slice('projects:'.length))) {
    await openProject(view, row);
    visit(`project ${row}`);
  }
  await openSettings(view);
  visit('settings');
  await press(view.find('settings:assistant'));
  visit('assistant settings');
  if (view.find('assistant:model:choose')) {
    await press(view.find('assistant:model:choose'));
    visit('assistant settings, the models');
  }
  await openPrinters(view);
  await press(view.find('printers:add'));
  visit('add printer');
  await backToChat(view);
}

/** Every frame the walk covers: printing, waiting, offline, paused by a fault, heating, an error. */
function states(): FramePc[] {
  const base = withLogbook(new FramePc());
  const fault = new FramePc();
  fault.printers[0].state = { kind: 'paused', reason: 'runout' };
  fault.printers[1].state = { kind: 'offline' };
  const heating = new FramePc();
  heating.printers[0].state = { kind: 'preparing' };
  heating.printers[1].telemetry = { temps: [{ heater: 'bed', actual_c: 30, target_c: 60 }] };
  const error = new FramePc();
  error.printers[0].state = { kind: 'error', code: 'E_THERMAL', message: 'Heater failed' };
  error.devices[0].online = false;
  const empty = new FramePc();
  empty.printers = [];
  empty.jobList = [];
  // Settings → Assistant: an OpenAI-compatible address with estimated usage and its last check;
  // Off; and Anthropic without a key.
  Object.assign(fault.assistant.settings, { provider: 'openai_compatible', base_url: 'https://openrouter.ai/api/v1', model: 'meta-llama/llama-3.1-8b-instruct' });
  fault.assistant.openaiKeyOrigin = 'http://127.0.0.1:11434';
  fault.assistant.usage.estimated = true;
  fault.assistant.lastCheck = { outcome: 'no_tool_calls', detail: 'no_tool_call', message: "Reached, but this model can't use tools. Choose a model that supports tool calling.", at: '2030-03-17T17:46:40Z', provider: 'openai_compatible', base_url: 'https://openrouter.ai/api/v1', model: 'meta-llama/llama-3.1-8b-instruct' };
  heating.assistant.settings.provider = 'none';
  error.assistant.anthropicKey = false;
  return [base, fault, heating, error, empty];
}

function sourcesUnder(dir: string): string[] {
  return readdirSync(dir).flatMap(name => {
    const p = join(dir, name);
    if (statSync(p).isDirectory()) return name === 'vendor' || name === 'tests' ? [] : sourcesUnder(p);
    return p.endsWith('.ts') && !p.endsWith('.d.ts') && !p.endsWith('.test.ts') ? [p] : [];
  });
}

test('theme_is_the_only_source_of_colours', async () => {
  // In the code: no colour written anywhere but src/theme.
  const literal = /#[0-9A-Fa-f]{3,8}\b|\brgba?\(|\bhsla?\(|['"](white|black|red|green|blue|gray|grey|orange|yellow)['"]/;
  const files = ['ui', 'status', 'a2ui/native', 'native'].flatMap(d => sourcesUnder(join(SRC, d)));
  assert.ok(files.length > 10);
  for (const file of files) {
    readFileSync(file, 'utf8')
      .split('\n')
      .forEach((line, n) => assert.doesNotMatch(line, literal, `${file.slice(SRC.length)}:${n + 1} writes a colour; take it from src/theme`));
  }
  // On the screen: every colour drawn is one of the theme's.
  const palette = new Set(Object.values(PALETTES.light));
  const pc = states()[0];
  const view = await mountThemed(pc, 'light');
  const drawn = new Set<string>();
  await walk(view, where => {
    for (const c of coloursOf(view)) {
      drawn.add(c);
      assert.ok(palette.has(c), `${where} draws ${c}, which is not in the theme`);
    }
  });
  assert.ok(drawn.size >= 8, `the walk saw ${drawn.size} colours`);
  await view.unmount();
});

test('frame_renders_in_light_and_dark', async () => {
  for (const scheme of ['light', 'dark'] as const) {
    const p: Palette = PALETTES[scheme];
    const palette = new Set(Object.values(p));
    const view = await mountThemed(new FramePc(), scheme);
    assert.equal(styleOf(view.find('home')!).backgroundColor, p.background, `${scheme}: the page`);
    assert.equal(styleOf(view.find('header')!).backgroundColor, p.surface, `${scheme}: the header`);
    await walk(view, where => {
      for (const c of coloursOf(view)) assert.ok(palette.has(c), `${scheme}, ${where}: ${c} is not in the ${scheme} palette`);
    });
    await view.unmount();
    // Text is readable on each surface it sits on (WCAG AA for body text).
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
  // The two palettes name the same colours.
  assert.deepEqual(Object.keys(PALETTES.dark).sort(), Object.keys(PALETTES.light).sort());
});

test('every_pressable_is_at_least_44', async () => {
  const size = (s: Record<string, unknown>, keys: string[]): number | undefined => {
    for (const k of keys) if (typeof s[k] === 'number') return s[k] as number;
    return undefined;
  };
  let checked = 0;
  for (const pc of states()) {
    const view = await mountThemed(pc, 'light');
    await walk(view, where => {
      for (const p of view.findAll(i => (i.type as unknown) === 'Pressable')) {
        checked++;
        const s = styleOf(p);
        const id = String(p.props.testID ?? p.props.accessibilityLabel);
        const tall = size(s, ['height', 'minHeight']);
        assert.ok(tall !== undefined && tall >= 44, `${where}: ${id} is ${tall ?? 'unsized'} tall`);
        const wide = size(s, ['width', 'minWidth']);
        if (wide !== undefined) assert.ok(wide >= 44, `${where}: ${id} is ${wide} wide`);
      }
    });
    await view.unmount();
  }
  assert.ok(checked > 200, `${checked} pressables checked`);
});

test('no_raw_state_names_or_ids_in_frame_text', async () => {
  const RAW = new Set(['idle', 'preparing', 'printing', 'paused', 'finishing', 'busy', 'offline', 'error', 'draft', 'slicing', 'ready', 'queued', 'delivering', 'starting', 'completed', 'failed', 'cancelled', 'runout', 'thermal', 'command', 'usb', 'network']);
  const ID = /\b(prn|job|apr|dev|ph|pho|prj|dsn|dsv|fil|nte|agt)_[A-Za-z0-9]+/;
  const SNAKE = /\b[a-z]+_[a-z_]+\b/;
  const CODE = /\bE_[A-Z_]+\b/;
  for (const pc of states()) {
    const view = await mountThemed(pc, 'light');
    await walk(view, where => {
      for (const t of view.findAll(i => (i.type as unknown) === 'Text')) {
        // The conversation is the Assistant's words, not the frame's.
        let inChat = false;
        for (let p: ReactTestInstance | null = t.parent; p; p = p.parent) if (p.props.testID === 'chat:messages') inChat = true;
        if (inChat) continue;
        const own = t.children.filter((c): c is string => typeof c === 'string').join('');
        if (!own) continue;
        assert.ok(!RAW.has(own.trim()), `${where}: "${own}" is a raw state name`);
        assert.doesNotMatch(own, ID, `${where}: "${own}" shows an ID`);
        assert.doesNotMatch(own, SNAKE, `${where}: "${own}" shows a raw name`);
        assert.doesNotMatch(own, CODE, `${where}: "${own}" shows a code`);
      }
    });
    await view.unmount();
  }
});

test('empty_chat_suggestions_follow_what_exists', async () => {
  const shown = async (pc: FramePc): Promise<string[]> => {
    const view = await mountThemed(pc, 'light');
    const texts = view.byTestId(/^suggestion:/).map(s => textOf(s));
    await view.unmount();
    return texts;
  };
  // No printer: add one first.
  const none = new FramePc();
  none.printers = [];
  none.jobList = [];
  assert.deepEqual(await shown(none), ['Add my printer', 'Print a file', 'Design something new']);
  // A print running: how it is going, first.
  assert.deepEqual(await shown(new FramePc()), ['How is my print going?', 'Print a file', 'Design something new']);
  // Printers, nothing printing.
  const idle = new FramePc();
  idle.printers[0].state = { kind: 'idle' };
  idle.printers[0].telemetry = null;
  idle.jobList = idle.jobList.filter(j => j.state !== 'printing');
  assert.deepEqual(await shown(idle), ['Print a file', 'Check my printer', 'Design something new']);
  // Once Photos → CAD is served, it takes the middle place; never more than three.
  const items = [{ printerId: 'p', mark: 'ready' }] as never;
  assert.deepEqual(suggestions(items, [], true).map(s => s.text), ['Print a file', 'Make a part from photos', 'Design something new']);
  assert.equal(suggestions([], [], true).length, 3);
});
