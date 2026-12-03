// The frame around the chat (app-ui.md, ADR-0029): the header, the approvals
// banner, Stop and the kill switch, the hint line and the composer, the
// printer sheet, the Jobs screen, and the parity of every frame action with
// the chat.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import type { ReactTestInstance } from 'react-test-renderer';
import { HUMAN_ONLY_COMPONENTS, REFAB_CATALOG_DOCUMENT } from '#a2ui';
import { EMPTY_CHAT_HINT } from '../src/ui/Chat.ts';
import { classifyControl, FRAME_ACTIONS, NOT_FROM_CHAT } from '../src/ui/parity.ts';
import { mountApp } from '../testkit/app.ts';
import type { Mounted } from '../testkit/render.ts';
import { fire, flush, isDisabled, press, textOf } from '../testkit/render.ts';
import { FramePc } from './frame-pc.ts';
import { backToChat, openJobs, openMenu, openPrinter, openPrinters, openSettings } from './nav.ts';

const gets = (pc: FramePc): string[] => pc.requests.filter(r => r.method === 'GET').map(r => r.path);
const actions = (pc: FramePc): string[] => pc.actions.map(r => `${r.method} ${r.path}`);

/** The only pressable inside the human-only card of this component under `root`. */
function cardButton(root: ReactTestInstance | undefined, component: string, suffix: RegExp): ReactTestInstance {
  assert.ok(root, 'the row is shown');
  const cards = root.findAll(i => typeof i.type === 'string' && typeof i.props.testID === 'string' && i.props.testID.startsWith(`card:${component}:`));
  assert.equal(cards.length, 1, `one ${component} card`);
  const buttons = cards[0].findAll(i => typeof i.type === 'string' && typeof i.props.onPress === 'function' && suffix.test(String(i.props.testID)));
  assert.equal(buttons.length, 1, `one ${suffix} button in the ${component} card`);
  return buttons[0];
}

test('header_and_banner_render_without_the_socket', async () => {
  const pc = new FramePc();
  pc.socketMode = 'refuse';
  const { view } = await mountApp({ paired: true, pc });
  assert.equal(pc.socket, undefined, 'no app socket is open');

  // The header: menu, one chip per printer with its status, Stop.
  assert.ok(view.find('menu:open'));
  assert.equal(textOf(view.find('chip:prn_ender3:status')), 'Printing 42%');
  assert.equal(textOf(view.find('chip:prn_mk4:status')), 'Idle');
  assert.match(textOf(view.find('header:stop')), /Stop Ender 3/);

  // The banner, from the job list alone.
  assert.equal(textOf(view.find('approvals-banner')), 'Waiting for your approval: Cable clip on Workshop Mk4');
  assert.ok(gets(pc).includes('/v1/jobs?active_only=true'));
  assert.ok(gets(pc).includes('/v1/kill-switch'));
  await press(view.find('approvals-banner'));
  assert.ok(view.find('sheet:approvals'));
  assert.ok(view.byTestId(/^card:ApprovalCard:local:approval:apr_mk4$/).length === 1, 'the approval card, placed by ID');
  assert.match(textOf(view.find('sheet:approvals')), /Cable clip/);
  assert.equal(pc.framesFromApp.length, 0);
  await view.unmount();

  // Two waiting: `+1 more`.
  const pc2 = new FramePc();
  pc2.socketMode = 'refuse';
  pc2.jobList.push({ job_id: 'job_x', name: 'Spool clip', printer_id: 'prn_ender3', printer_name: 'Ender 3', state: 'awaiting_approval', approval_request_id: 'apr_ender' });
  const b = await mountApp({ paired: true, pc: pc2 });
  assert.equal(textOf(b.view.find('approvals-banner')), 'Waiting for your approval: Cable clip on Workshop Mk4 +1 more');
  await b.view.unmount();

  // No job list: no banner, and the header still works; a kill-switch read failing leaves Stop.
  const pc3 = new FramePc();
  pc3.socketMode = 'refuse';
  pc3.failing.add('jobs');
  pc3.failing.add('kill-switch');
  const c = await mountApp({ paired: true, pc: pc3 });
  assert.equal(c.view.find('approvals-banner'), undefined);
  assert.ok(c.view.find('header:stop'));
  await c.view.unmount();
});

test('stop_one_active_printer_is_one_tap', async () => {
  const pc = new FramePc();
  const { view } = await mountApp({ paired: true, pc });
  // The Ender prints; the Mk4 is idle and cold: one active printer.
  const stop = view.find('header:stop');
  assert.match(textOf(stop), /^Stop Ender 3$/);
  assert.equal(isDisabled(stop), false);
  await press(stop);
  assert.deepEqual(actions(pc), ['POST /v1/printers/prn_ender3/stop']);
  assert.equal(view.find('sheet:stop'), undefined, 'no sheet: one tap');
  assert.equal(pc.framesFromApp.length, 0, 'nothing to the Assistant');
  // A programmatic call without a press event does nothing.
  const onPress = view.find('header:stop')!.props.onPress as (e: unknown) => void;
  onPress({});
  await flush();
  assert.equal(pc.actions.length, 1);
  await view.unmount();
});

test('stop_several_printers_opens_the_sheet_without_a_request', async () => {
  const pc = new FramePc();
  // The Mk4 heats its bed: two active printers.
  pc.printers[1].telemetry = { temps: [{ heater: 'bed', actual_c: 30, target_c: 60 }] };
  const { view } = await mountApp({ paired: true, pc });
  assert.equal(textOf(view.find('chip:prn_mk4:status')), 'Heating');
  assert.equal(textOf(view.find('header:stop')), 'Stop');
  const before = pc.requests.length;
  await press(view.find('header:stop'));
  assert.equal(pc.requests.length, before, 'the sheet opens from what the app holds');
  assert.ok(view.find('stop-sheet'));
  assert.match(textOf(view.find('stop:prn_ender3')), /Stop Ender 3/);
  assert.match(textOf(view.find('stop:prn_mk4')), /Stop Workshop Mk4/);
  assert.match(textOf(view.find('kill-switch')), /Stop everything \(kill switch\)/);
  await press(view.find('stop:prn_mk4'));
  assert.deepEqual(actions(pc), ['POST /v1/printers/prn_mk4/stop']);
  await view.unmount();

  // No active printer: Stop still shows and opens the sheet.
  const idle = new FramePc();
  idle.printers[0].state = { kind: 'idle' };
  idle.printers[0].telemetry = null;
  const b = await mountApp({ paired: true, pc: idle });
  assert.equal(textOf(b.view.find('header:stop')), 'Stop');
  await press(b.view.find('header:stop'));
  assert.ok(b.view.find('stop-sheet'));
  assert.equal(idle.actions.length, 0);
  await b.view.unmount();
});

test('kill_switch_engaged_shows_in_header_and_menu', async () => {
  const pc = new FramePc();
  const { view } = await mountApp({ paired: true, pc });
  await openMenu(view);
  await press(view.find('kill-switch'));
  assert.deepEqual(actions(pc), ['POST /v1/kill-switch']);
  // The frame reads it again after the tap.
  assert.equal(textOf(view.find('header:kill-switch-on')), 'Kill switch on');
  assert.equal(view.find('header:stop'), undefined, 'in place of Stop');
  assert.ok(view.find('kill-switch:release'));
  assert.equal(view.find('kill-switch'), undefined, 'the release, in place of the kill switch');
  // From the chat, the header opens the menu.
  await backToChat(view);
  await press(view.find('header:kill-switch-on'));
  assert.ok(view.find('menu'));
  assert.ok(view.find('kill-switch:release'));
  // Each printer's sheet keeps its Stop.
  await openPrinter(view, 'prn_ender3');
  assert.equal(isDisabled(view.find('stop:prn_ender3')), false);
  await view.unmount();

  // Engaged before the app opened.
  const pc2 = new FramePc();
  pc2.killSwitch = true;
  const b = await mountApp({ paired: true, pc: pc2 });
  assert.ok(b.view.find('header:kill-switch-on'));
  await b.view.unmount();
});

test('kill_switch_release_is_a_person_tap', async () => {
  const pc = new FramePc();
  pc.killSwitch = true;
  const { view } = await mountApp({ paired: true, pc });
  await openMenu(view);
  const release = view.find('kill-switch:release');
  // Without a press event (as code, or an agent, would call it): nothing.
  (release!.props.onPress as (e: unknown) => void)({});
  await flush();
  assert.equal(pc.actions.length, 0);
  await press(release);
  assert.deepEqual(actions(pc), ['POST /v1/kill-switch/release']);
  assert.equal(pc.framesFromApp.length, 0, 'never through the Assistant');
  assert.ok(view.find('kill-switch'), 'released: the kill switch is back');
  assert.ok(view.find('header:stop'));
  // The Assistant has no way to it: no card or function names a release.
  assert.doesNotMatch(JSON.stringify(REFAB_CATALOG_DOCUMENT), /release/i);
  await view.unmount();
});

test('hint_line_in_an_empty_chat_sends_nothing (was quick_prompts_fill_the_composer_and_send_nothing)', async () => {
  const pc = new FramePc();
  const { view } = await mountApp({ paired: true, pc });
  pc.push({ type: 'assistant.status', available: true });
  await flush();
  // One line of muted text, no quick-prompt buttons.
  assert.equal(textOf(view.find('chat:hint')), EMPTY_CHAT_HINT);
  assert.equal(view.byTestId(/^chat:hint/).length, 1);
  const messages = view.find('chat:messages')!;
  assert.equal(messages.findAll(i => typeof i.type === 'string' && typeof i.props.onPress === 'function').length, 0);
  assert.equal(view.find('chat:input')?.props.value, '');
  assert.equal(pc.framesFromApp.length, 0);
  await view.unmount();
});

test('ask_about_printer_fills_the_composer', async () => {
  const pc = new FramePc();
  const { view } = await mountApp({ paired: true, pc });
  pc.push({ type: 'assistant.status', available: true });
  await flush();
  await openPrinter(view, 'prn_mk4');
  await press(view.find('printer:prn_mk4:ask'));
  assert.ok(view.find('chat'), 'the sheet closed');
  assert.equal(view.find('chat:input')?.props.value, 'Workshop Mk4: ');
  assert.equal(pc.framesFromApp.length, 0, 'only filled, not sent');
  assert.equal(pc.actions.length, 0);
  // The person finishes and sends it.
  await fire(view.find('chat:input'), 'onChangeText', 'Workshop Mk4: what is loaded?');
  await press(view.find('chat:send'));
  assert.deepEqual(
    pc.framesFromApp.map(f => (f.type === 'user.text' ? f.text : f.type)),
    ['Workshop Mk4: what is loaded?'],
  );
  await view.unmount();
});

test('jobs_screen_has_no_create_action', async () => {
  const pc = new FramePc();
  const { view } = await mountApp({ paired: true, pc });
  await openJobs(view);
  assert.ok(gets(pc).includes('/v1/jobs?limit=100'));
  const jobs = view.find('jobs')!;
  // Grouped, newest first.
  assert.deepEqual(
    view.byTestId(/^jobs:group:/).map(g => g.props.testID),
    ['jobs:group:waiting', 'jobs:group:active', 'jobs:group:queued', 'jobs:group:finished'],
  );
  assert.deepEqual(
    view.byTestId(/^jobs:group:queued$/)[0].findAll(i => typeof i.type === 'string' && /^jobs:job_[a-z]+$/.test(String(i.props.testID))).map(i => i.props.testID),
    ['jobs:job_bracket', 'jobs:job_hook'],
  );
  assert.equal(textOf(view.find('jobs:job_cube:line')), 'Ender 3 · Printing · 30 min ago');
  // Every control on the screen sits inside a human-only card; none of them creates a job.
  for (const control of jobs.findAll(i => typeof i.type === 'string' && typeof i.props.onPress === 'function')) {
    let node: ReactTestInstance | null = control;
    while (node && !String(node.props.testID ?? '').startsWith('card:')) node = node.parent;
    assert.ok(node, `${String(control.props.testID)} is inside a human-only card`);
  }
  assert.equal(pc.actions.length, 0);
  await view.unmount();
});

test('jobs_screen_cancel_and_approve_are_human_only_components', async () => {
  const pc = new FramePc();
  const { view } = await mountApp({ paired: true, pc });
  await openJobs(view);
  // A waiting job: its approval card. Active or queued: Cancel. Finished: nothing.
  cardButton(view.find('jobs:job_clip'), 'ApprovalCard', /:approve$/);
  for (const id of ['job_cube', 'job_hook', 'job_bracket']) cardButton(view.find(`jobs:${id}`), 'CancelJobButton', /:cancel$/);
  assert.equal(view.find('jobs:job_old')!.findAll(i => typeof i.props.onPress === 'function').length, 0);
  assert.equal(view.find('jobs:job_clip')!.findAll(i => String(i.props.testID ?? '').startsWith('card:CancelJobButton')).length, 0);

  await press(cardButton(view.find('jobs:job_hook'), 'CancelJobButton', /:cancel$/));
  await press(cardButton(view.find('jobs:job_clip'), 'ApprovalCard', /:deny$/));
  assert.deepEqual(actions(pc), ['POST /v1/jobs/job_hook/cancel', 'POST /v1/jobs/job_clip/deny']);
  assert.equal(pc.framesFromApp.length, 0, 'the same human-only path: never to the Assistant');
  await view.unmount();
});

test('printer_sheet_lists_its_running_and_queued_jobs', async () => {
  const pc = new FramePc();
  const { view } = await mountApp({ paired: true, pc });
  await openPrinter(view, 'prn_ender3');
  assert.ok(gets(pc).includes('/v1/jobs?printer_id=prn_ender3&active_only=true&limit=100'));
  const list = view.find('printer:prn_ender3:jobs')!;
  // The running job with its progress, then the queue in order; nothing final, nothing of the Mk4's.
  const rows = list.findAll(i => typeof i.type === 'string' && /^printer:prn_ender3:jobs:job_[a-z]+$/.test(String(i.props.testID))).map(i => i.props.testID);
  assert.deepEqual(rows, ['printer:prn_ender3:jobs:job_cube', 'printer:prn_ender3:jobs:job_hook', 'printer:prn_ender3:jobs:job_bracket']);
  assert.equal(textOf(view.find('printer:prn_ender3:jobs:job_cube:line')), 'Printing 42% · 30 min ago');
  assert.equal(textOf(view.find('printer:prn_ender3:jobs:job_hook:line')), 'Queued · 5 min ago');
  for (const id of ['job_cube', 'job_hook', 'job_bracket']) cardButton(view.find(`printer:prn_ender3:jobs:${id}`), 'CancelJobButton', /:cancel$/);
  await press(cardButton(view.find('printer:prn_ender3:jobs:job_bracket'), 'CancelJobButton', /:cancel$/));
  assert.deepEqual(actions(pc), ['POST /v1/jobs/job_bracket/cancel']);
  assert.equal(pc.framesFromApp.length, 0);

  // A printer with nothing running or queued says so.
  await openPrinter(view, 'prn_mk4');
  assert.equal(textOf(view.find('printer:prn_mk4:jobs:none')), 'No jobs.');
  await view.unmount();
});

test('printer_sheet_controls_follow_state', async () => {
  const pc = new FramePc();
  const { view } = await mountApp({ paired: true, pc });
  // Printing: Pause and Stop; no Resume, heat or home.
  await openPrinter(view, 'prn_ender3');
  assert.match(textOf(view.find('pause:prn_ender3')), /Pause 20 mm cube/);
  assert.equal(view.find('resume:prn_ender3'), undefined);
  assert.equal(view.find('controls:prn_ender3:manual'), undefined);
  assert.ok(view.find('stop:prn_ender3'));
  assert.ok(view.find('printer:prn_ender3:settings'));
  assert.ok(view.find('printer:prn_ender3:ask'));
  await press(view.find('pause:prn_ender3'));
  assert.deepEqual(actions(pc), ['POST /v1/jobs/job_cube/pause']);
  // Idle: heat and home; no Pause or Resume.
  await openPrinter(view, 'prn_mk4');
  assert.equal(view.find('pause:prn_mk4'), undefined);
  assert.equal(view.find('resume:prn_mk4'), undefined);
  assert.ok(view.find('home:prn_mk4'));
  assert.ok(view.find('controls:prn_mk4:bed:set'));
  await view.unmount();

  // Paused: Resume, heat and home.
  const paused = new FramePc();
  paused.printers[0].state = { kind: 'paused', reason: 'command' };
  paused.jobList.find(j => j.job_id === 'job_cube')!.state = 'paused';
  const b = await mountApp({ paired: true, pc: paused });
  await openPrinter(b.view, 'prn_ender3');
  assert.match(textOf(b.view.find('resume:prn_ender3')), /Resume 20 mm cube/);
  assert.equal(b.view.find('pause:prn_ender3'), undefined);
  assert.ok(b.view.find('home:prn_ender3'));
  await b.view.unmount();

  // Offline: Stop only.
  const offline = new FramePc();
  offline.printers[1].state = { kind: 'offline' };
  const c = await mountApp({ paired: true, pc: offline });
  assert.equal(textOf(c.view.find('chip:prn_mk4:status')), 'Offline');
  await openPrinter(c.view, 'prn_mk4');
  assert.equal(c.view.find('controls:prn_mk4:manual'), undefined);
  assert.equal(c.view.find('pause:prn_mk4'), undefined);
  assert.ok(c.view.find('stop:prn_mk4'));
  await c.view.unmount();
});

test('no_key_notice_opens_settings', async () => {
  const pc = new FramePc();
  const { view } = await mountApp({ paired: true, pc });
  pc.push({ type: 'assistant.status', available: false, reason: 'no_api_key' });
  await flush();
  assert.match(textOf(view.find('degraded')), /API key/);
  await press(view.find('degraded:enter-key'));
  assert.ok(view.find('settings'));
  assert.ok(view.find('api-key:control'));
  assert.ok(view.find('header'), 'the frame stays');
  await view.unmount();

  // The model down (a key is set): the notice, but no key button.
  const b = await mountApp({ paired: true, pc: new FramePc() });
  b.pc.push({ type: 'assistant.status', available: false, reason: 'model_unreachable' });
  await flush();
  assert.ok(b.view.find('degraded'));
  assert.equal(b.view.find('degraded:enter-key'), undefined);
  await b.view.unmount();
});

// --- Parity ------------------------------------------------------------------------

const read = (rel: string): string => readFileSync(fileURLToPath(new URL(rel, import.meta.url)), 'utf8').replace(/\r\n/g, '\n');

/** The spec's parity table: "In the frame" → "From the chat", and the "Not from the chat" line. */
function parityTable(): { rows: Map<string, string>; notFromChat: string } {
  const spec = read('../../../docs/specs/app-ui.md');
  const section = spec.split('## Parity with the chat')[1].split('\n## ')[0];
  const rows = new Map<string, string>();
  for (const line of section.split('\n')) {
    const cells = /^\|(.+)\|(.+)\|$/.exec(line.trim());
    if (!cells || /^[\s-]+$/.test(cells[1]) || cells[1].trim() === 'In the frame') continue;
    rows.set(cells[1].trim(), cells[2].trim());
  }
  const notFromChat = /^Not from the chat: (.+)$/m.exec(section)?.[1] ?? '';
  return { rows, notFromChat };
}

/** Every host control the frame shows (outside the conversation), with the human-only card it sits in, if any. */
function controlsOf(view: Mounted): { testID: string; card?: string }[] {
  const out: { testID: string; card?: string }[] = [];
  for (const i of view.findAll(n => typeof n.props.onPress === 'function' || typeof n.props.onChangeText === 'function')) {
    let card: string | undefined;
    let inConversation = false;
    for (let p: ReactTestInstance | null = i.parent; p; p = p.parent) {
      const id = String(p.props.testID ?? '');
      if (id.startsWith('card:')) card ??= id.split(':')[1];
      if (id === 'chat:messages' || id.startsWith('event:')) inConversation = true;
    }
    if (!inConversation) out.push({ testID: String(i.props.testID ?? `(no test ID: ${String(i.props.accessibilityLabel)})`), card });
  }
  return out;
}

test('frame_actions_all_have_a_chat_path (the parity table)', async () => {
  const { rows, notFromChat } = parityTable();
  const mcp = read('../../../docs/specs/mcp-tools.md');
  const components = Object.keys(REFAB_CATALOG_DOCUMENT.components as Record<string, unknown>);

  // Every frame action has its row, and the row names a real way from the chat:
  // a tool of mcp-tools.md or a Refab card the Assistant can place.
  for (const action of FRAME_ACTIONS) {
    const chat = rows.get(action.row);
    assert.ok(chat, `app-ui.md has a parity row for "${action.row}"`);
    const named = [...chat.matchAll(/`([A-Za-z_]+)`/g)].map(m => m[1]);
    assert.ok(named.length > 0, `"${action.row}" names its way from the chat`);
    for (const name of named) {
      if (/^[A-Z]/.test(name)) assert.ok(components.includes(name), `${name} is a Refab card`);
      else if (/^[a-z]+(_[a-z]+)+$/.test(name) && !['printer_id', 'access_code', 'machine_profile'].includes(name)) {
        assert.ok(mcp.includes(`\`${name}\``), `${name} is a tool in mcp-tools.md`);
      }
    }
    for (const card of action.cards) {
      assert.ok(HUMAN_ONLY_COMPONENTS.has(card), `${card} is a human-only card`);
      assert.ok(named.includes(card), `"${action.row}" names ${card}, the card the frame places`);
    }
  }
  // And every row of the table is an action of the frame (the list is complete both ways).
  // Rows marked (P1) are the Projects and Photos → CAD actions, built by P1 packages; the
  // frame gains them with those screens (P1-14), so they are not the frame's yet.
  const built = [...rows.keys()].filter(row => !/\(P1\)$/.test(row));
  assert.deepEqual(built.sort(), FRAME_ACTIONS.map(a => a.row).sort());
  for (const e of NOT_FROM_CHAT) assert.ok(notFromChat.includes(e.named), `"${e.named}" is in the spec's "Not from the chat" line`);

  // Walk every frame screen and classify every control it draws.
  const pc = new FramePc();
  // A third printer, paused: the Ender prints (Pause), the K1 is paused (Resume, heat, home).
  pc.printers.push({ ...pc.printers[0], printer_id: 'prn_k1', name: 'K1', state: { kind: 'paused', reason: 'command' }, telemetry: null });
  pc.settingsDocs.prn_k1 = pc.settingsDocs.prn_ender3;
  pc.jobList.push({ job_id: 'job_vase', name: 'Vase', printer_id: 'prn_k1', printer_name: 'K1', state: 'paused' });
  pc.printers[1].telemetry = { temps: [{ heater: 'bed', actual_c: 30, target_c: 60 }] };
  const { view } = await mountApp({ paired: true, pc });
  pc.push({ type: 'assistant.status', available: false, reason: 'no_api_key' });
  await flush();
  const seen = new Map<string, { testID: string; card?: string }>();
  const visit = (): void => {
    for (const c of controlsOf(view)) seen.set(`${c.card ?? ''}|${c.testID}`, c);
  };
  visit(); // the chat with the banner, the no-key notice and the header
  await press(view.find('header:stop'));
  visit(); // the Stop sheet
  await backToChat(view);
  await press(view.find('approvals-banner'));
  visit();
  await openMenu(view);
  visit();
  await openPrinters(view);
  visit();
  for (const id of ['prn_ender3', 'prn_mk4', 'prn_k1']) {
    await openPrinter(view, id);
    visit();
    await press(view.find(`printer:${id}:settings`));
    visit();
  }
  await openJobs(view);
  visit();
  await openSettings(view);
  visit();
  await press(view.find('settings:licences'));
  visit();
  await openPrinters(view);
  await press(view.find('printers:add'));
  await press(view.find('add-printer:scan'));
  await press(view.find('add-printer:port:usb:COM3'));
  visit();
  await press(view.find('add-printer:back'));
  await backToChat(view);
  pc.killSwitch = true;
  await openMenu(view);
  await press(view.find('kill-switch'));
  visit(); // the menu and the header with the kill switch on
  await view.unmount();

  const usedCards = new Set<string>();
  const unlisted: string[] = [];
  for (const { testID, card } of seen.values()) {
    if (card) {
      usedCards.add(card);
      continue;
    }
    if (classifyControl(testID).kind === 'unlisted') unlisted.push(testID);
  }
  assert.deepEqual(unlisted, [], 'every frame control is an action with a parity row, an exception, or navigation');
  const cardsWithRow = new Set(FRAME_ACTIONS.flatMap(a => a.cards));
  for (const card of usedCards) assert.ok(cardsWithRow.has(card), `the frame's ${card} has a parity row`);
  // Each listed control was seen somewhere, so the list does not drift from the screens.
  for (const pattern of [...FRAME_ACTIONS.flatMap(a => a.controls), ...NOT_FROM_CHAT.flatMap(e => e.controls)]) {
    assert.ok([...seen.values()].some(c => !c.card && pattern.test(c.testID)), `a control matching ${pattern} is on some frame screen`);
  }
});
