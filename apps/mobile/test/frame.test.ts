// The frame around the chat (app-ui.md, ADR-0029): the header and its
// chips, the approval card pinned above the composer, Stop and the kill
// switch, the empty chat, the printer page, Printers, the Jobs screen, and
// the parity of every frame action with the chat (Projects included).

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import type { ReactTestInstance } from 'react-test-renderer';
import { HUMAN_ONLY_COMPONENTS, REFAB_CATALOG_DOCUMENT } from '#a2ui';
import { EMPTY_CHAT_HEADING, EMPTY_CHAT_LINE } from '../src/ui/Chat.ts';
import { classifyControl, FRAME_ACTIONS, NOT_FROM_CHAT } from '../src/ui/parity.ts';
import { mountApp } from '../testkit/app.ts';
import type { Mounted } from '../testkit/render.ts';
import { fire, flush, isDisabled, press, textOf } from '../testkit/render.ts';
import { FramePc, KNOB, OLD, withLogbook } from './frame-pc.ts';
import { backToChat, openAssistantAdvanced, openJobs, openMenu, openPrinter, openPrinters, openProject, openProjects, openSettings } from './nav.ts';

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

/** The approval card pinned above the composer. */
function pinnedCard(view: Mounted): ReactTestInstance | undefined {
  return view.find('approval-pin');
}

test('header_and_approval_card_render_without_the_socket', async () => {
  const pc = new FramePc();
  pc.socketMode = 'refuse';
  const { view } = await mountApp({ paired: true, pc });
  assert.equal(pc.socket, undefined, 'no app socket is open');

  // The header: menu, one chip per printer with its word, Stop.
  assert.ok(view.find('menu:open'));
  assert.equal(textOf(view.find('chip:prn_ender3:status')), '42%');
  assert.equal(textOf(view.find('chip:prn_mk4:status')), 'Needs you');
  assert.equal(textOf(view.find('header:stop')), 'Stop');
  assert.equal(view.find('header:stop')?.props.accessibilityLabel, 'Stop Ender 3');

  // The approval card, from the job list alone, placed by ID.
  assert.ok(gets(pc).includes('/v1/jobs?active_only=true'));
  assert.ok(gets(pc).includes('/v1/kill-switch'));
  assert.equal(view.byTestId(/^card:ApprovalCard:local:approval:apr_mk4$/).length, 1);
  assert.match(textOf(pinnedCard(view)), /Cable clip on Workshop Mk4/);
  assert.equal(pc.framesFromApp.length, 0);
  await view.unmount();

  // No job list: no card, and the header still works; a kill-switch read failing leaves Stop.
  const pc3 = new FramePc();
  pc3.socketMode = 'refuse';
  pc3.failing.add('jobs');
  pc3.failing.add('kill-switch');
  const c = await mountApp({ paired: true, pc: pc3 });
  assert.equal(pinnedCard(c.view), undefined);
  assert.ok(c.view.find('header:stop'));
  await c.view.unmount();
});

test('approval_card_pinned_above_composer_while_one_waits', async () => {
  const pc = new FramePc();
  const { view } = await mountApp({ paired: true, pc });
  pc.push({ type: 'assistant.status', available: true });
  await flush();
  const pin = pinnedCard(view);
  assert.ok(pin, 'pinned while a print waits');
  // Above the composer: the pin comes before it, outside the conversation.
  const order = view.byTestId(/^(approval-pin|composer|chat:messages)$/).map(i => i.props.testID);
  assert.deepEqual(order.slice(-2), ['approval-pin', 'composer']);
  let inMessages = false;
  for (let p: ReactTestInstance | null = pin.parent; p; p = p.parent) if (p.props.testID === 'chat:messages') inMessages = true;
  assert.equal(inMessages, false);
  // Who asked, the material and temperatures; Not now and Approve.
  const text = textOf(pin);
  assert.match(text, /Needs your OK/);
  assert.match(text, /Asked by/);
  assert.equal(textOf(cardButton(pin, 'ApprovalCard', /:deny$/)), 'Not now');
  assert.equal(textOf(cardButton(pin, 'ApprovalCard', /:approve$/)), 'Approve');
  assert.equal(view.find('approval-pin:more'), undefined, 'one waits: no +N');
  // Approve: the human-only request, never the Assistant.
  await press(cardButton(pin, 'ApprovalCard', /:approve$/));
  assert.deepEqual(actions(pc), ['POST /v1/jobs/job_clip/approve']);
  assert.equal(pc.framesFromApp.length, 0);
  await view.unmount();

  // Nothing waiting: nothing pinned.
  const none = new FramePc();
  none.jobList = none.jobList.filter(j => j.state !== 'awaiting_approval');
  const b = await mountApp({ paired: true, pc: none });
  assert.equal(pinnedCard(b.view), undefined);
  await b.view.unmount();
});

test('approval_card_plus_n_opens_waiting_jobs', async () => {
  const pc = new FramePc();
  // A second print waits, newer: the oldest stays pinned.
  pc.jobList.unshift({ job_id: 'job_x', name: 'Spool clip', printer_id: 'prn_ender3', printer_name: 'Ender 3', state: 'awaiting_approval', approval_request_id: 'apr_ender' });
  const { view } = await mountApp({ paired: true, pc });
  assert.match(textOf(pinnedCard(view)), /Cable clip/);
  const more = view.find('approval-pin:more');
  assert.equal(textOf(more), '+1 more waiting');
  const before = pc.actions.length;
  await press(more);
  // The Jobs screen, its waiting group first, each with its own card.
  assert.ok(view.find('jobs'));
  assert.equal(view.byTestId(/^jobs:group:/)[0].props.testID, 'jobs:group:waiting');
  cardButton(view.find('jobs:job_clip'), 'ApprovalCard', /:approve$/);
  cardButton(view.find('jobs:job_x'), 'ApprovalCard', /:approve$/);
  assert.equal(pc.actions.length, before, 'opening sends nothing');
  await view.unmount();
});

test('chip_shows_mark_and_one_word', async () => {
  const pc = new FramePc();
  pc.printers[1].telemetry = { temps: [{ heater: 'bed', actual_c: 30, target_c: 60 }] };
  pc.jobList = pc.jobList.filter(j => j.state !== 'awaiting_approval');
  const { view } = await mountApp({ paired: true, pc });
  for (const [id, mark, word] of [
    ['prn_ender3', 'printing', '42%'],
    ['prn_mk4', 'busy', 'Heating'],
  ] as const) {
    const chip = view.find(`chip:${id}`)!;
    assert.equal(textOf(view.find(`chip:${id}:status`)), word);
    assert.ok(view.find(`chip:${id}:mark`), `${mark}: a mark`);
    // One word: no spaces beyond the name.
    assert.doesNotMatch(word, /\s/);
    assert.ok(chip.props.accessibilityLabel?.includes(word), 'the chip says its word to a screen reader');
  }
  // Printing draws a ring; the others a dot.
  assert.ok(view.find('chip:prn_ender3:mark')!.findAll(i => i.props.testID === 'ring').length === 1);
  assert.equal(view.find('chip:prn_mk4:mark')!.findAll(i => i.props.testID === 'ring').length, 0);
  await view.unmount();

  // Offline, paused by a fault, and a print waiting: Offline, Needs you.
  const other = new FramePc();
  other.printers[0].state = { kind: 'paused', reason: 'runout' };
  other.printers[1].state = { kind: 'offline' };
  const b = await mountApp({ paired: true, pc: other });
  assert.equal(textOf(b.view.find('chip:prn_ender3:status')), 'Needs you');
  assert.equal(textOf(b.view.find('chip:prn_mk4:status')), 'Offline', 'offline wins over a waiting print');
  await b.view.unmount();
});

test('stop_one_active_printer_is_one_tap', async () => {
  const pc = new FramePc();
  const { view } = await mountApp({ paired: true, pc });
  // The Ender prints; the Mk4 is idle and cold: one active printer.
  const stop = view.find('header:stop');
  assert.equal(textOf(stop), 'Stop');
  assert.equal(stop?.props.accessibilityLabel, 'Stop Ender 3');
  assert.equal(isDisabled(stop), false);
  await press(stop);
  assert.deepEqual(actions(pc), ['POST /v1/printers/prn_ender3/stop']);
  assert.equal(view.find('stop-sheet'), undefined, 'no sheet: one tap');
  assert.equal(pc.framesFromApp.length, 0, 'nothing to the Assistant');
  // A programmatic call without a press event does nothing.
  const onPress = view.find('header:stop')!.props.onPress as (e: unknown) => void;
  onPress({});
  await flush();
  assert.equal(pc.actions.length, 1);
  await view.unmount();
});

test('stop_confirms_what_stopped', async () => {
  // One tap in the header: `Ender 3 stopped`.
  const pc = new FramePc();
  const { view } = await mountApp({ paired: true, pc });
  await press(view.find('header:stop'));
  assert.equal(textOf(view.find('header:status')), 'Ender 3 stopped');
  await view.unmount();

  // From the sheet: the printer's own line.
  const two = new FramePc();
  two.printers[1].telemetry = { temps: [{ heater: 'bed', actual_c: 30, target_c: 60 }] };
  const b = await mountApp({ paired: true, pc: two });
  await press(b.view.find('header:stop'));
  await press(b.view.find('stop:prn_mk4'));
  assert.equal(textOf(b.view.find('stop:prn_mk4:status')), 'Workshop Mk4 stopped');
  // On a printer's page.
  await backToChat(b.view);
  await openPrinter(b.view, 'prn_ender3');
  await press(b.view.find('stop:prn_ender3'));
  assert.equal(textOf(b.view.find('stop:prn_ender3:status')), 'Ender 3 stopped');
  // Stop everything: everything.
  await openMenu(b.view);
  await press(b.view.find('kill-switch'));
  assert.match(textOf(b.view.find('menu')), /Everything stopped|Kill switch on/);
  assert.deepEqual(actions(two), ['POST /v1/printers/prn_mk4/stop', 'POST /v1/printers/prn_ender3/stop', 'POST /v1/kill-switch']);

  // A stop that does not go through says so, never `stopped`.
  const refused = new FramePc();
  const c = await mountApp({ paired: true, pc: refused });
  refused.unreachable = true;
  await press(c.view.find('header:stop'));
  assert.doesNotMatch(textOf(c.view.find('header:status')), /stopped/);
  await c.view.unmount();
  await b.view.unmount();
});

test('stop_several_printers_opens_the_sheet_without_a_request', async () => {
  const pc = new FramePc();
  // The Mk4 heats its bed: two active printers.
  pc.printers[1].telemetry = { temps: [{ heater: 'bed', actual_c: 30, target_c: 60 }] };
  const { view } = await mountApp({ paired: true, pc });
  assert.equal(textOf(view.find('header:stop')), 'Stop');
  const before = pc.requests.length;
  await press(view.find('header:stop'));
  assert.equal(pc.requests.length, before, 'the sheet opens from what the app holds');
  assert.ok(view.find('stop-sheet'));
  assert.match(textOf(view.find('stop:prn_ender3')), /Stop Ender 3/);
  assert.match(textOf(view.find('stop:prn_mk4')), /Stop Workshop Mk4/);
  assert.match(textOf(view.find('kill-switch')), /Stop everything/);
  await press(view.find('stop:prn_mk4'));
  assert.deepEqual(actions(pc), ['POST /v1/printers/prn_mk4/stop']);
  // A tap on the scrim closes it.
  await press(view.find('stop:scrim'));
  assert.equal(view.find('stop-sheet'), undefined);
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
  // At the bottom of the menu, after Printers, Jobs and Settings.
  const order = view.byTestId(/^(menu:printers|menu:jobs|menu:settings|kill-switch)$/).map(i => i.props.testID);
  assert.deepEqual(order, ['menu:printers', 'menu:jobs', 'menu:settings', 'kill-switch']);
  assert.match(textOf(view.find('menu')), /Stops all printers and pauses agents/);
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
  // Each printer's page keeps its Stop.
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

test('empty_chat_suggestions_fill_the_composer_and_send_nothing', async () => {
  const pc = new FramePc();
  const { view } = await mountApp({ paired: true, pc });
  pc.push({ type: 'assistant.status', available: true });
  await flush();
  // The heading, one line, three suggestions: nothing in the conversation itself.
  assert.equal(textOf(view.find('chat:heading')), EMPTY_CHAT_HEADING);
  assert.equal(textOf(view.find('chat:hint')), EMPTY_CHAT_LINE);
  assert.equal(view.byTestId(/^suggestion:/).length, 3);
  const messages = view.find('chat:messages')!;
  assert.equal(messages.findAll(i => typeof i.type === 'string' && typeof i.props.onPress === 'function').length, 0);
  // A suggestion fills the composer and sends nothing.
  await press(view.byTestId(/^suggestion:/)[0]);
  assert.equal(view.find('chat:input')?.props.value, textOf(view.byTestId(/^suggestion:/)[0]));
  assert.equal(pc.framesFromApp.length, 0);
  assert.equal(pc.actions.length, 0);
  await view.unmount();
});

test('ask_about_printer_fills_the_composer', async () => {
  const pc = new FramePc();
  const { view } = await mountApp({ paired: true, pc });
  pc.push({ type: 'assistant.status', available: true });
  await flush();
  await openPrinter(view, 'prn_mk4');
  await press(view.find('printer:prn_mk4:ask'));
  assert.ok(view.find('chat'), 'the page closed');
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
  assert.match(textOf(view.find('jobs:group:queued')), /^Up next/);
  assert.deepEqual(
    view.byTestId(/^jobs:group:queued$/)[0].findAll(i => typeof i.type === 'string' && /^jobs:job_[a-z]+$/.test(String(i.props.testID))).map(i => i.props.testID),
    ['jobs:job_bracket', 'jobs:job_hook'],
  );
  assert.equal(textOf(view.find('jobs:job_cube:line')), 'Ender 3 · Printing · 30 min ago');
  assert.equal(textOf(view.find('jobs:job_clip:line')), 'Workshop Mk4 · Needs your OK · 1 min ago');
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
  // A waiting job: its approval card. Active or queued: Cancel (an ×). Finished: nothing.
  cardButton(view.find('jobs:job_clip'), 'ApprovalCard', /:approve$/);
  for (const id of ['job_cube', 'job_hook', 'job_bracket']) cardButton(view.find(`jobs:${id}`), 'CancelJobButton', /:cancel$/);
  assert.equal(cardButton(view.find('jobs:job_hook'), 'CancelJobButton', /:cancel$/).props.accessibilityLabel, 'Cancel “Wall hook”');
  assert.equal(view.find('jobs:job_old')!.findAll(i => typeof i.props.onPress === 'function').length, 0);
  assert.equal(view.find('jobs:job_clip')!.findAll(i => String(i.props.testID ?? '').startsWith('card:CancelJobButton')).length, 0);

  await press(cardButton(view.find('jobs:job_hook'), 'CancelJobButton', /:cancel$/));
  await press(cardButton(view.find('jobs:job_clip'), 'ApprovalCard', /:deny$/));
  assert.deepEqual(actions(pc), ['POST /v1/jobs/job_hook/cancel', 'POST /v1/jobs/job_clip/deny']);
  assert.equal(pc.framesFromApp.length, 0, 'the same human-only path: never to the Assistant');
  await view.unmount();
});

test('printer_page_lists_its_running_and_queued_jobs', async () => {
  const pc = new FramePc();
  const { view } = await mountApp({ paired: true, pc });
  await openPrinter(view, 'prn_ender3');
  assert.ok(gets(pc).includes('/v1/jobs?printer_id=prn_ender3&active_only=true&limit=100'));
  // The running job is the page's status; Up next is the queue in order; nothing final, nothing of the Mk4's.
  assert.match(textOf(view.find('printer:prn_ender3:state')), /Printing · 20 mm cube/);
  const list = view.find('printer:prn_ender3:jobs')!;
  assert.match(textOf(list), /^Up next/);
  const rows = list.findAll(i => typeof i.type === 'string' && /^printer:prn_ender3:jobs:job_[a-z]+$/.test(String(i.props.testID))).map(i => i.props.testID);
  assert.deepEqual(rows, ['printer:prn_ender3:jobs:job_hook', 'printer:prn_ender3:jobs:job_bracket']);
  assert.equal(textOf(view.find('printer:prn_ender3:jobs:job_hook:line')), '5 min ago');
  for (const id of ['job_hook', 'job_bracket']) cardButton(view.find(`printer:prn_ender3:jobs:${id}`), 'CancelJobButton', /:cancel$/);
  await press(cardButton(view.find('printer:prn_ender3:jobs:job_bracket'), 'CancelJobButton', /:cancel$/));
  assert.deepEqual(actions(pc), ['POST /v1/jobs/job_bracket/cancel']);
  assert.equal(pc.framesFromApp.length, 0);
  // Recent prints: its finished jobs.
  assert.match(textOf(view.find('printer:prn_ender3:recent')), /Old benchy.*Done/);

  // A printer with nothing running or queued says so.
  await openPrinter(view, 'prn_mk4');
  assert.equal(textOf(view.find('printer:prn_mk4:jobs:none')), 'Nothing queued');
  assert.equal(view.find('printer:prn_mk4:recent'), undefined);
  await view.unmount();
});

test('printer_page_controls_follow_state', async () => {
  const pc = new FramePc();
  const { view } = await mountApp({ paired: true, pc });
  // Printing: progress, Pause and Stop; no Resume, heat or home.
  await openPrinter(view, 'prn_ender3');
  assert.equal(textOf(view.find('printer:prn_ender3:pct')), '42%');
  assert.ok(view.find('printer:prn_ender3:progress'));
  assert.equal(view.find('pause:prn_ender3')?.props.accessibilityLabel, 'Pause 20 mm cube');
  assert.equal(view.find('resume:prn_ender3'), undefined);
  assert.equal(view.find('controls:prn_ender3:manual'), undefined);
  assert.equal(textOf(view.find('stop:prn_ender3')), 'Stop');
  assert.ok(view.find('printer:prn_ender3:settings'));
  assert.ok(view.find('printer:prn_ender3:ask'));
  await press(view.find('pause:prn_ender3'));
  assert.deepEqual(actions(pc), ['POST /v1/jobs/job_cube/pause']);
  // Idle: heat and home; no Pause, Resume or progress.
  await openPrinter(view, 'prn_mk4');
  assert.equal(view.find('pause:prn_mk4'), undefined);
  assert.equal(view.find('resume:prn_mk4'), undefined);
  assert.equal(view.find('printer:prn_mk4:progress'), undefined);
  assert.ok(view.find('home:prn_mk4'));
  assert.ok(view.find('controls:prn_mk4:bed:set'));
  // Its approvals row opens its settings.
  await press(view.find('printer:prn_mk4:settings'));
  assert.ok(view.find('settings:prn_mk4'));
  await view.unmount();

  // Paused: Resume, heat and home.
  const paused = new FramePc();
  paused.printers[0].state = { kind: 'paused', reason: 'command' };
  paused.jobList.find(j => j.job_id === 'job_cube')!.state = 'paused';
  const b = await mountApp({ paired: true, pc: paused });
  await openPrinter(b.view, 'prn_ender3');
  assert.equal(b.view.find('resume:prn_ender3')?.props.accessibilityLabel, 'Resume 20 mm cube');
  assert.equal(b.view.find('pause:prn_ender3'), undefined);
  assert.ok(b.view.find('home:prn_ender3'));
  await b.view.unmount();

  // Offline: Stop only, and what to check.
  const offline = new FramePc();
  offline.printers[1].state = { kind: 'offline' };
  const c = await mountApp({ paired: true, pc: offline });
  assert.equal(textOf(c.view.find('chip:prn_mk4:status')), 'Offline');
  await openPrinter(c.view, 'prn_mk4');
  assert.equal(c.view.find('controls:prn_mk4:manual'), undefined);
  assert.equal(c.view.find('pause:prn_mk4'), undefined);
  assert.ok(c.view.find('printer:prn_mk4:hint'));
  assert.ok(c.view.find('stop:prn_mk4'));
  await c.view.unmount();
});

test('printer_page_this_printer_shows_what_exists', async () => {
  const pc = new FramePc();
  const { view } = await mountApp({ paired: true, pc });
  await openPrinter(view, 'prn_ender3');
  // The connection always; the profile's values where one was picked.
  assert.match(textOf(view.find('printer:prn_ender3:profile:connection')), /Connection.*USB · /);
  assert.equal(pc.actions.length, 0);
  await view.unmount();
});

test('printers_lists_every_printer_with_one_status_word', async () => {
  const pc = new FramePc();
  const { view } = await mountApp({ paired: true, pc });
  await openPrinters(view);
  assert.match(textOf(view.find('printers:prn_ender3')), /Ender 3.*Printing · 42%/);
  assert.match(textOf(view.find('printers:prn_mk4')), /Workshop Mk4.*Needs your OK/);
  // A tap opens its page.
  await press(view.find('printers:prn_mk4'));
  assert.ok(view.find('printer:prn_mk4'));
  // The menu says what each entry holds.
  await openMenu(view);
  assert.match(textOf(view.find('menu:printers')), /2 connected/);
  assert.match(textOf(view.find('menu:jobs')), /1 printing · 1 waiting · 2 up next/);
  assert.equal(textOf(view.find('menu:jobs:badge')), '1');
  await view.unmount();

  // None: `No printers yet` and Add printer.
  const empty = new FramePc();
  empty.printers = [];
  const b = await mountApp({ paired: true, pc: empty });
  await openPrinters(b.view);
  assert.equal(textOf(b.view.find('printers:none')), 'No printers yet');
  assert.ok(b.view.find('printers:add'));
  await b.view.unmount();
});

test('no_key_notice_opens_settings', async () => {
  const pc = new FramePc();
  const { view } = await mountApp({ paired: true, pc });
  pc.push({ type: 'assistant.status', available: false, reason: 'no_api_key' });
  await flush();
  assert.match(textOf(view.find('degraded')), /API key/);
  await press(view.find('degraded:enter-key'));
  assert.ok(view.find('assistant-settings'), 'Settings → Assistant opens');
  assert.ok(view.find('assistant:key:enter'));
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
  // And every row of the table is an action of the frame (the list is complete both ways),
  // except rows tagged with the package that will build them, e.g. "(P1)" or "(M1-23)".
  const planned = /\((P\d+|[MW]\d*-\d+)\)$/;
  assert.deepEqual([...rows.keys()].filter(r => !planned.test(r)).sort(), FRAME_ACTIONS.map(a => a.row).sort());
  for (const e of NOT_FROM_CHAT) assert.ok(notFromChat.includes(e.named), `"${e.named}" is in the spec's "Not from the chat" line`);

  // Walk every frame screen and classify every control it draws.
  const pc = withLogbook(new FramePc());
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
  await openMenu(view);
  visit();
  await openPrinters(view);
  visit();
  for (const id of ['prn_ender3', 'prn_mk4', 'prn_k1']) {
    await openPrinter(view, id);
    visit();
    await press(view.find(`printer:${id}:settings`));
    visit();
    await openPrinter(view, id);
    await press(view.find(`printer:${id}:profile:change`));
    visit(); // the profile form
    await openPrinter(view, id);
    await press(view.find(`printer:${id}:rename`));
    visit(); // Rename
    await press(view.find(`printer:${id}:rename:cancel`));
    await press(view.find(`printer:${id}:log:add`));
    visit(); // Log a change
    await press(view.find('log-change:earlier'));
    visit(); // its times
    await press(view.find('log-change:scrim'));
  }
  // The Ender's logbook: an entry's Edit and Delete, and See all with its filters.
  await openPrinter(view, 'prn_ender3');
  await fire(view.find('printer:prn_ender3:log:pev_01ENDERCLEAN'), 'onLongPress', undefined);
  visit(); // Edit entry
  await press(view.find('log-entry:scrim'));
  await press(view.find('printer:prn_ender3:log:see-all'));
  visit();
  // The Mk4's suggested change, in its SettingsCard.
  await openPrinter(view, 'prn_mk4');
  await press(view.find('printer:prn_mk4:proposal:spr_01MK4NOZZLE'));
  visit();
  await openJobs(view);
  visit();
  await openProjects(view);
  visit();
  for (const id of [KNOB, OLD]) {
    await openProject(view, id);
    visit(); // an active project (with Add note) and an archived one
  }
  await openSettings(view);
  visit();
  await press(view.find('settings:licences'));
  visit();
  // Settings → Assistant, with an OpenAI-compatible address saved and its key set.
  Object.assign(pc.assistant.settings, { provider: 'openai_compatible', base_url: 'http://127.0.0.1:11434/v1', model: 'llama3.1:8b' });
  pc.assistant.openaiKeyOrigin = 'http://127.0.0.1:11434';
  await openAssistantAdvanced(view);
  visit();
  await press(view.find('assistant:model:choose'));
  visit(); // the models the address lists
  await press(view.find('assistant:key:enter'));
  visit(); // the secure field
  await openPrinters(view);
  await press(view.find('printers:add'));
  await flush();
  visit(); // Find your printer, scanning on open
  await press(view.find('add-printer:port:usb:COM3'));
  visit(); // Is this right?
  await press(view.find('add-printer:change'));
  visit(); // the profile form in place, and Done
  await press(view.find('back'));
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
