// The Assistant chat, uploads and in-app events.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { BASIC_CATALOG_ID, REFAB_CATALOG_ID } from '#a2ui';
import { mountApp } from '../testkit/app.ts';
import { fire, flush, press, textOf } from '../testkit/render.ts';

test('chat: text goes to the Assistant over the pinned socket, replies and cards show', async () => {
  const { view, pc } = await mountApp({ paired: true });
  pc.push({ type: 'assistant.status', available: true });
  await flush();
  await fire(view.find('chat:input'), 'onChangeText', '  print the 20 mm cube  ');
  await press(view.find('chat:send'));
  assert.deepEqual(
    pc.framesFromApp.map(f => (f.type === 'user.text' ? f.text : f.type)),
    ['print the 20 mm cube'],
  );
  assert.equal(view.find('chat:input')?.props.value, '');
  pc.push({ type: 'assistant.text', message_id: 'a1', text: 'Which printer?' });
  pc.push({
    type: 'assistant.a2ui',
    payload: {
      version: '1.0',
      createSurface: {
        surfaceId: 'pick',
        catalogId: BASIC_CATALOG_ID,
        dataModel: {},
        components: [
          {
            id: 'root',
            component: 'PrinterPicker',
            '@catalogId': REFAB_CATALOG_ID,
            printers: [{ printerId: 'prn_ender3', name: 'Ender 3' }],
            value: { '@path': '/printer' },
            action: { event: { name: 'printer_selected', context: { printerId: { '@path': '/printer' } } } },
          },
        ],
      },
    },
  });
  await flush();
  assert.match(textOf(view.find('chat:messages')), /print the 20 mm cube.*Which printer\?.*Ender 3/s);
  await press(view.byTestId(/:printer:prn_ender3$/)[0]);
  const action = pc.framesFromApp.find(f => f.type === 'a2ui');
  assert.ok(action && action.type === 'a2ui');
  assert.equal((action.message as { action: { name: string } }).action.name, 'printer_selected');
  await view.unmount();
});

test('chat: upload sends the file to the PC, then its ID to the Assistant', async () => {
  const file = { uri: 'content://downloads/cube.gcode', name: 'cube.gcode', mimeType: 'text/x.gcode' };
  const { view, pc } = await mountApp({ paired: true, file });
  pc.push({ type: 'assistant.status', available: true });
  await flush();
  await press(view.find('chat:upload'));
  assert.equal(pc.uploads.length, 1);
  assert.equal(pc.uploads[0].fileUri, 'content://downloads/cube.gcode');
  assert.match(pc.uploads[0].url, /\/v1\/files\?kind=gcode&name=cube\.gcode$/);
  assert.deepEqual(pc.framesFromApp, [{ type: 'user.file', file_id: 'fil_01UPLOAD', name: 'cube.gcode' }]);
  assert.match(textOf(view.find('chat:messages')), /Uploaded cube\.gcode/);
  await view.unmount();
});

test('notifications: events show while the app is open and can be dismissed', async () => {
  const { view, pc } = await mountApp({ paired: true });
  pc.push({ type: 'event', event: { event_id: 'done1', at: '2030-03-17T17:46:40Z', kind: 'job.completed', title: '20 mm cube is done', detail: 'Ender 3, 44 min' } });
  await flush();
  assert.match(textOf(view.find('event:done1')), /20 mm cube is done.*Ender 3, 44 min/s);
  await press(view.find('event:done1:dismiss'));
  assert.equal(view.find('event:done1'), undefined);
  await view.unmount();
});
