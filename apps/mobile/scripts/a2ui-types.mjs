// Emits declarations for the A2UI renderer (src/a2ui, built by M1-15) into
// .types/a2ui, without type-checking it, so `tsc --noEmit` checks the app
// against the renderer's public API. The renderer's own sources are M1-15's
// and are tested by its own suite under Node.

import { rmSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { dirname, join } from 'node:path';

const app = dirname(dirname(fileURLToPath(import.meta.url)));
rmSync(join(app, '.types', 'a2ui'), { recursive: true, force: true });
const tsc = join(app, 'node_modules', 'typescript', 'bin', 'tsc');
const res = spawnSync(process.execPath, [tsc, '-p', join(app, 'tsconfig.a2ui-types.json')], { stdio: 'inherit' });
process.exit(res.status ?? 1);
