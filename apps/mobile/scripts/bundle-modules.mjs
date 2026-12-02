// Lists every module in the app's JS bundle and fails if a package named in
// .github/license-allowlists/npm-build-only.txt is among them. Those packages
// are allowed only because they never ship (docs/licensing.md, npm section).
//
//   pnpm --filter @refab/mobile bundle-modules            # release and dev bundles
//   pnpm --filter @refab/mobile bundle-modules -- --from <export dir> ...
//
// Method: `expo export --platform android --source-maps` runs Metro exactly as
// the APK build does; the source map's `sources` are every module Metro put in
// the bundle. A module under node_modules/<pkg>/ belongs to <pkg>. The dev
// bundle (`--dev`, what a debug APK loads) is checked as well.

import { execFileSync } from 'node:child_process';
import { mkdtempSync, readdirSync, readFileSync, rmSync, statSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const app = dirname(dirname(fileURLToPath(import.meta.url)));
const repo = dirname(dirname(app));

/** The package a bundled module path belongs to, or null for the app's own code and Metro's shims. */
export function packageOf(source) {
  const at = source.lastIndexOf('node_modules/');
  if (at < 0) return null;
  const parts = source.slice(at + 'node_modules/'.length).split('/');
  return parts[0].startsWith('@') ? `${parts[0]}/${parts[1]}` : parts[0];
}

/** Every module path in a source map, plain or indexed (`sections`). */
export function sourcesOf(map) {
  if (Array.isArray(map.sources)) return map.sources;
  if (Array.isArray(map.sections)) return map.sections.flatMap(s => sourcesOf(s.map));
  throw new Error('not a source map');
}

/** The build-only names that are in the bundle: must be empty. */
export function bundledBuildOnly(sources, buildOnly) {
  const pkgs = new Set(sources.map(packageOf).filter(Boolean));
  return [...buildOnly].filter(name => pkgs.has(name)).sort();
}

export function buildOnlyNames(text) {
  return new Set(
    text
      .split('\n')
      .map(line => line.split('#', 1)[0].trim())
      .filter(Boolean)
      .map(line => line.split(/\s+/)[0]),
  );
}

function mapsIn(dir) {
  const out = [];
  for (const name of readdirSync(dir)) {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) out.push(...mapsIn(path));
    else if (name.endsWith('.map')) out.push(path);
  }
  return out;
}

function exportBundle(dev) {
  const dir = mkdtempSync(join(tmpdir(), `refab-bundle-${dev ? 'dev' : 'release'}-`));
  const args = ['expo', 'export', '--platform', 'android', '--source-maps', '--output-dir', dir];
  if (dev) args.push('--dev', '--no-bytecode');
  execFileSync('npx', args, { cwd: app, stdio: ['ignore', 'ignore', 'inherit'] });
  return dir;
}

function check(label, dir, buildOnly) {
  const maps = mapsIn(dir);
  if (maps.length === 0) throw new Error(`${label}: no source map in ${dir}`);
  const sources = maps.flatMap(m => sourcesOf(JSON.parse(readFileSync(m, 'utf8'))));
  const pkgs = [...new Set(sources.map(packageOf).filter(Boolean))].sort();
  const found = bundledBuildOnly(sources, buildOnly);
  console.log(`${label}: ${sources.length} modules from ${pkgs.length} packages: ${pkgs.join(' ')}`);
  if (found.length > 0) {
    console.error(`${label}: FAIL: build-only packages in the bundle: ${found.join(', ')}`);
    return false;
  }
  console.log(`${label}: ok: none of the ${buildOnly.size} build-only packages (${[...buildOnly].sort().join(', ')}) is bundled`);
  return true;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const buildOnly = buildOnlyNames(readFileSync(join(repo, '.github', 'license-allowlists', 'npm-build-only.txt'), 'utf8'));
  const from = process.argv.indexOf('--from');
  const runs = from >= 0
    ? process.argv.slice(from + 1).map(dir => [`bundle ${dir}`, dir, false])
    : [['release bundle', exportBundle(false), true], ['dev bundle', exportBundle(true), true]];
  let ok = true;
  for (const [label, dir, temporary] of runs) {
    try {
      ok = check(label, dir, buildOnly) && ok;
    } finally {
      if (temporary) rmSync(dir, { recursive: true, force: true });
    }
  }
  process.exit(ok ? 0 : 1);
}
