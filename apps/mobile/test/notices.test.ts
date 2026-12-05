// The third-party notices screen lists A2UI's licence and NOTICE
// (docs/licensing.md item 7), and the data behind it is current.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync, realpathSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { A2UI_LICENCE, A2UI_NOTICE, A2UI_WEB_CORE_LICENCE, MAVEN_MODULES, PACKAGES } from '../src/notices/generated.ts';
import { mountApp } from '../testkit/app.ts';
import { press, textOf } from '../testkit/render.ts';
import { openSettings } from './nav.ts';

const app = fileURLToPath(new URL('../', import.meta.url));
const read = (path: string): string => readFileSync(path, 'utf8').replace(/\r\n/g, '\n');

test('notices: A2UI licence and NOTICE are the vendored ones, in full', () => {
  assert.equal(A2UI_LICENCE, read(`${app}src/a2ui/vendor/a2ui/LICENSE`));
  assert.equal(A2UI_NOTICE, read(`${app}src/a2ui/vendor/a2ui/NOTICE`));
  assert.match(A2UI_LICENCE, /Apache License\s+Version 2\.0/);
  assert.equal(A2UI_WEB_CORE_LICENCE, read(`${realpathSync(`${app}node_modules/@a2ui/web_core`)}/LICENSE`));
});

test('notices: every runtime dependency is listed with its installed version and licence', () => {
  const pkg = JSON.parse(read(`${app}package.json`)) as { dependencies: Record<string, string> };
  for (const [name, version] of Object.entries(pkg.dependencies)) {
    if (name.startsWith('@refab/')) continue;
    const listed = PACKAGES.find(p => p.name === name);
    assert.ok(listed, `${name} is missing: run \`pnpm --filter @refab/mobile run notices\``);
    assert.ok(listed.versions.split(', ').includes(version), `${name}@${version} is not the listed ${listed.versions}`);
    const installed = JSON.parse(read(`${realpathSync(`${app}node_modules/${name}`)}/package.json`)) as { license: string };
    assert.equal(listed.licence, installed.license, name);
  }
  // A dual-licensed package is used under its permissive choice, never GPL.
  for (const p of PACKAGES) assert.doesNotMatch(p.usedUnder, /GPL/, p.name);
  const forge = PACKAGES.find(p => p.name === 'node-forge');
  if (forge) assert.equal(forge.usedUnder, 'BSD-3-Clause');
});

test('notices: the Android libraries are the ones CI found in the APK (src/notices/maven.json)', () => {
  // `just licenses-android` fails when maven.json differs from the APK's
  // Maven modules; this checks the generated data carries that file as it is.
  assert.deepEqual(MAVEN_MODULES, JSON.parse(read(`${app}src/notices/maven.json`)));
  for (const m of MAVEN_MODULES) assert.doesNotMatch(m.licence, /GPL/, m.module);
});

test('privacy: Settings links to the privacy policy on GitHub', async () => {
  const opened: string[] = [];
  const { view } = await mountApp({ paired: true, openUrl: url => opened.push(url) });
  await openSettings(view);
  assert.equal(opened.length, 0);
  await press(view.find('settings:privacy'));
  assert.deepEqual(opened, ['https://github.com/MHughesDev/refab/blob/main/docs/privacy.md']);
  await view.unmount();
});

test('notices: the screen shows A2UI’s NOTICE and licence', async () => {
  const { view } = await mountApp({ paired: true });
  // One link at the bottom of Settings.
  await openSettings(view);
  await press(view.find('settings:licences'));
  assert.match(textOf(view.find('notices:a2ui-notice')), /Copyright 2024 Google LLC/);
  assert.match(textOf(view.find('notices:a2ui-licence')), /Apache License/);
  await press(view.find('notices:show-packages'));
  assert.match(textOf(view.find('notices')), /@a2ui\/web_core 0\.17\.0: Apache-2\.0/);
  await view.unmount();
});
