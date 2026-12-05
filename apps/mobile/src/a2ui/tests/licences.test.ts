// npm licence check for the mobile app's dependencies (docs/licensing.md):
// every installed package @refab/mobile depends on, directly or not, in
// production and in development, carries a licence from the allow-list for
// distributed code, or is a build tool named in npm-build-only.txt with the
// licence listed for it. Nothing GPL/LGPL/AGPL; no unknown licences.
//
// The official checker decides (.github/license-allowlists/check_licenses.py,
// `just licenses-npm`); this test runs it for @refab/mobile, and also walks
// the installed packages itself against the same two lists. (M1-11, an
// orchestrator exception to the a2ui path: the test used to hold its own,
// narrower list, which no Expo app can pass.)

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { existsSync, readFileSync, realpathSync } from 'node:fs';
import { dirname, join, sep } from 'node:path';
import { fileURLToPath } from 'node:url';

const APP_DIR = fileURLToPath(new URL('../../../', import.meta.url));
const REPO_DIR = fileURLToPath(new URL('../../../../../', import.meta.url));
const LISTS_DIR = join(REPO_DIR, '.github', 'license-allowlists');

/** The first word of every non-comment line of an allow-list file. */
function listLines(file: string): string[][] {
  return readFileSync(join(LISTS_DIR, file), 'utf8')
    .split(/\r?\n/)
    .map(line => line.split('#', 1)[0].trim())
    .filter(line => line.length > 0)
    .map(line => line.split(/\s+/));
}

/** docs/licensing.md › Policy 1: allowed anywhere, including distributed apps. */
const ALLOWED = new Set(listLines('permissive.txt').map(words => words[0].toLowerCase()));
/** Build tools allowed by name, each with the one licence listed for it. */
const BUILD_ONLY = new Map(listLines('npm-build-only.txt').map(words => [words[0], (words[1] ?? '').toLowerCase()]));
const BUILD_ONLY_LICENCES = new Set(['blueoak-1.0.0', 'cc-by-4.0', '0bsd', 'unlicense', 'python-2.0']);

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
    // `A AND B` is kept whole: it is not one of the allowed ids, so it fails here
    // and the official checker (which reads AND) decides it.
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

test('npm licence check: the build-only list names only build-only licences', () => {
  assert.ok(BUILD_ONLY.size > 0);
  for (const [name, licence] of BUILD_ONLY) {
    assert.ok(BUILD_ONLY_LICENCES.has(licence), `${name}: ${licence} may not be in npm-build-only.txt`);
  }
  for (const lid of [...ALLOWED, ...BUILD_ONLY.values()]) {
    assert.doesNotMatch(lid, /^(a|l)?gpl-/, `${lid} is copyleft`);
  }
});

test('npm licence check: the official checker passes for @refab/mobile', () => {
  const res = spawnSync(
    'python3',
    [
      join(LISTS_DIR, 'check_licenses.py'),
      'npm',
      '--',
      'pnpm',
      '--filter',
      '@refab/mobile',
      'licenses',
      'list',
      '--json',
    ],
    { cwd: REPO_DIR, encoding: 'utf8' },
  );
  assert.equal(res.error, undefined, String(res.error));
  assert.equal(res.status, 0, `${res.stdout}${res.stderr}`);
  assert.match(res.stdout, /licences npm .* ok: \d+ package\(s\) checked/);
});

test('npm licence check: every installed dependency of @refab/mobile is on the allow-list', () => {
  const closure = installedClosure();
  assert.ok(closure.size >= 5, `only ${closure.size} packages found`);
  const problems: string[] = [];
  for (const [dir, pkg] of closure) {
    if (pkg.name.startsWith('@refab/')) continue; // our own workspace packages, as in the checker
    const licences = licenceOf(pkg);
    const listed = BUILD_ONLY.get(pkg.name);
    const ok = (l: string): boolean => ALLOWED.has(l.toLowerCase()) || (listed !== undefined && l.toLowerCase() === listed);
    if (!licences.some(ok)) {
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
    if (name.startsWith('@refab/') && range === 'workspace:*') continue; // our own workspace packages
    assert.match(range, /^\d+\.\d+\.\d+$/, `${name} is not pinned: ${range}`);
  }
});
