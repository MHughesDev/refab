// npm licence check for the mobile app's dependencies (docs/licensing.md):
// every installed package @refab/mobile depends on, directly or not, in
// production and in development, carries a licence from the allow-list for
// distributed code. Nothing GPL/AGPL; no unknown licences.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, readFileSync, realpathSync } from 'node:fs';
import { dirname, join, sep } from 'node:path';
import { fileURLToPath } from 'node:url';

/** docs/licensing.md › Policy 1: allowed anywhere, including distributed apps. */
const ALLOWED = new Set(['MIT', 'BSD-2-Clause', 'BSD-3-Clause', 'Apache-2.0', 'ISC', 'Zlib', 'MPL-2.0']);

const APP_DIR = fileURLToPath(new URL('../../../', import.meta.url));

interface PackageJson {
  name: string;
  version: string;
  license?: unknown;
  licenses?: unknown;
  dependencies?: Record<string, string>;
  optionalDependencies?: Record<string, string>;
  peerDependencies?: Record<string, string>;
  devDependencies?: Record<string, string>;
}

function readPackage(dir: string): PackageJson {
  return JSON.parse(readFileSync(join(dir, 'package.json'), 'utf8')) as PackageJson;
}

/** The node_modules folder a package's own dependencies resolve from (pnpm layout). */
function nodeModulesOf(packageDir: string, name: string): string {
  let dir = packageDir;
  for (let i = 0; i < name.split('/').length; i++) dir = dirname(dir);
  return dir;
}

function licenceOf(pkg: PackageJson): string[] {
  const raw = pkg.license ?? pkg.licenses;
  if (typeof raw === 'string') {
    return raw
      .replace(/[()]/g, '')
      .split(/\s+OR\s+/)
      .map(s => s.trim());
  }
  if (Array.isArray(raw)) return raw.map(l => String((l as { type?: unknown }).type ?? l));
  if (raw && typeof raw === 'object') return [String((raw as { type?: unknown }).type)];
  return [];
}

function installedClosure(): Map<string, PackageJson> {
  const app = readPackage(APP_DIR);
  const seen = new Map<string, PackageJson>();
  const queue: { from: string; name: string; optional: boolean }[] = [];
  const enqueue = (from: string, deps: Record<string, string> | undefined, optional: boolean) => {
    for (const name of Object.keys(deps ?? {})) queue.push({ from, name, optional });
  };
  const appModules = join(APP_DIR, 'node_modules');
  enqueue(appModules, app.dependencies, false);
  enqueue(appModules, app.devDependencies, false);
  enqueue(appModules, app.peerDependencies, true);
  while (queue.length > 0) {
    const { from, name, optional } = queue.shift() as { from: string; name: string; optional: boolean };
    const link = join(from, ...name.split('/'));
    if (!existsSync(join(link, 'package.json'))) {
      assert.ok(optional, `${name} is a dependency but is not installed under ${from}`);
      continue;
    }
    const dir = realpathSync(link);
    if (seen.has(dir)) continue;
    const pkg = readPackage(dir);
    seen.set(dir, pkg);
    const modules = nodeModulesOf(dir, name);
    enqueue(modules, pkg.dependencies, false);
    enqueue(modules, pkg.optionalDependencies, true);
    enqueue(modules, pkg.peerDependencies, true);
  }
  return seen;
}

test('npm licence check: every installed dependency of @refab/mobile is on the allow-list', () => {
  const closure = installedClosure();
  assert.ok(closure.size >= 5, `only ${closure.size} packages found`);
  const problems: string[] = [];
  for (const [dir, pkg] of closure) {
    const licences = licenceOf(pkg);
    if (!licences.some(l => ALLOWED.has(l))) {
      problems.push(`${pkg.name}@${pkg.version} (${licences.join(' OR ') || 'no licence'}) at ${dir.split(sep).slice(-4).join('/')}`);
    }
  }
  assert.deepEqual(problems, []);
});

test('npm licence check: the reused A2UI TypeScript core is @a2ui/web_core, Apache-2.0, pinned', () => {
  const app = readPackage(APP_DIR);
  assert.equal(app.dependencies?.['@a2ui/web_core'], '0.17.0');
  const core = readPackage(realpathSync(join(APP_DIR, 'node_modules', '@a2ui', 'web_core')));
  assert.equal(core.version, '0.17.0');
  assert.deepEqual(licenceOf(core), ['Apache-2.0']);
});

test('npm licence check: direct dependencies are pinned to exact versions', () => {
  const app = readPackage(APP_DIR);
  for (const [name, range] of Object.entries({ ...app.dependencies, ...app.devDependencies })) {
    assert.match(range, /^\d+\.\d+\.\d+$/, `${name} is not pinned: ${range}`);
  }
});
