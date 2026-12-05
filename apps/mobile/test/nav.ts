// Getting around the frame in tests (app-ui.md): the header's menu, chips
// and Stop, and the menu's entries.

import assert from 'node:assert/strict';
import type { Mounted } from '../testkit/render.ts';
import { flush, press } from '../testkit/render.ts';

/** Opens the menu (from any screen). */
export async function openMenu(view: Mounted): Promise<void> {
  if (!view.find('menu')) await press(view.find('menu:open'));
  assert.ok(view.find('menu'), 'the menu is open');
}

export async function openSettings(view: Mounted): Promise<void> {
  await openMenu(view);
  await press(view.find('menu:settings'));
  assert.ok(view.find('settings'), 'Settings is open');
}

export async function openPrinters(view: Mounted): Promise<void> {
  await openMenu(view);
  await press(view.find('menu:printers'));
  assert.ok(view.find('printers'), 'Printers is open');
}

export async function openJobs(view: Mounted): Promise<void> {
  await openMenu(view);
  await press(view.find('menu:jobs'));
  assert.ok(view.find('jobs'), 'Jobs is open');
}

export async function openProjects(view: Mounted): Promise<void> {
  await openMenu(view);
  await press(view.find('menu:projects'));
  assert.ok(view.find('projects'), 'Projects is open');
}

/** Opens a project's page from Projects. */
export async function openProject(view: Mounted, projectId: string): Promise<void> {
  await openProjects(view);
  await press(view.find(`projects:${projectId}`));
  assert.ok(view.find(`project:${projectId}`), `the page of ${projectId} is open`);
}

/** Opens a printer's page from its chip. */
export async function openPrinter(view: Mounted, printerId: string): Promise<void> {
  await press(view.find(`chip:${printerId}`));
  assert.ok(view.find(`printer:${printerId}`), `the page of ${printerId} is open`);
}

/** Back to the chat. */
export async function backToChat(view: Mounted): Promise<void> {
  for (let i = 0; i < 6 && view.find('back'); i++) await press(view.find('back'));
  assert.ok(view.find('chat'), 'the chat is open');
}

/** Opens Settings → Assistant from the menu's Settings. */
export async function openAssistantSettings(view: Mounted): Promise<void> {
  await openSettings(view);
  await press(view.find('settings:assistant'));
  assert.ok(view.find('assistant-settings'), 'Settings → Assistant is open');
}

/** Opens Settings → Assistant with `Advanced` open (W-11: closed by default for Anthropic). */
export async function openAssistantAdvanced(view: Mounted): Promise<void> {
  await openAssistantSettings(view);
  await flush();
  if (!view.find('assistant:advanced:body')) await press(view.find('assistant:advanced'));
  assert.ok(view.find('assistant:advanced:body'), 'Advanced is open');
}
