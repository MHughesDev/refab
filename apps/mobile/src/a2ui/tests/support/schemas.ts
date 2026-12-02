// The vendored A2UI v1.0 JSON Schemas, compiled with Ajv (draft 2020-12).

import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import type { ValidateFunction } from 'ajv';

const require = createRequire(import.meta.url);
// ajv's 2020 entry point is CommonJS.
const Ajv2020 = require('ajv/dist/2020').default as new (options: Record<string, unknown>) => {
  addSchema(schema: unknown): void;
  getSchema(id: string): ValidateFunction | undefined;
  errorsText(errors?: unknown): string;
};

const SPEC_DIR = new URL('../../vendor/a2ui/specification/v1_0/json/', import.meta.url);
const FILES = [
  'common_types.json',
  'agent_to_renderer.json',
  'renderer_to_agent.json',
  'catalog_definition.json',
  'renderer_capabilities.json',
];

export const A2UI_SCHEMA_BASE = 'https://a2ui.org/specification/v1_0/';

let ajv: InstanceType<typeof Ajv2020> | undefined;

function instance(): InstanceType<typeof Ajv2020> {
  if (!ajv) {
    ajv = new Ajv2020({ strict: false, allErrors: true, validateFormats: false });
    for (const file of FILES) {
      ajv.addSchema(JSON.parse(readFileSync(new URL(file, SPEC_DIR), 'utf8')));
    }
    // common_types.json refers to "catalog.json", the catalog a deployment
    // plugs in. Messages are checked for protocol shape here, so any
    // component or function is accepted at those two points.
    ajv.addSchema({
      $id: `${A2UI_SCHEMA_BASE}catalog.json`,
      $defs: {
        anyComponent: { type: 'object', additionalProperties: true },
        anyFunction: {
          type: 'object',
          properties: { '@call': { type: 'string', not: { const: '@index' } } },
          additionalProperties: true,
        },
      },
    });
  }
  return ajv;
}

export function readSpecJson(relative: string): unknown {
  return JSON.parse(readFileSync(new URL(relative, SPEC_DIR), 'utf8'));
}

/** Returns validation errors as text, or undefined when `value` is valid. */
export function validateAgainst(schemaFile: string, value: unknown): string | undefined {
  const a = instance();
  const validate = a.getSchema(A2UI_SCHEMA_BASE + schemaFile);
  if (!validate) throw new Error(`Schema ${schemaFile} not loaded`);
  return validate(value) ? undefined : a.errorsText(validate.errors);
}
