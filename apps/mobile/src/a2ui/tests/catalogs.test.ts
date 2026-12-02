import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { BASIC_CATALOG_DOCUMENT } from '../vendor/a2ui/catalogs/basic/v1/catalog.ts';
import {
  AGENT_CARD_COMPONENTS,
  HUMAN_ONLY_COMPONENTS,
  HUMAN_ONLY_FUNCTIONS,
  REFAB_CATALOG_DOCUMENT,
  REFAB_CATALOG_ID,
} from '../catalogs/refab-catalog.ts';
import { BASIC_CATALOG_ID, createBasicCatalog, createRefabCatalog } from '../core/catalogs.ts';
import { validateAgainst } from './support/schemas.ts';

test('vendored basic catalog module equals catalog.json', () => {
  const json = JSON.parse(
    readFileSync(new URL('../vendor/a2ui/catalogs/basic/v1/catalog.json', import.meta.url), 'utf8'),
  );
  assert.deepEqual(BASIC_CATALOG_DOCUMENT, json);
});

test('basic catalog document is a valid A2UI v1.0 catalog', () => {
  assert.equal(validateAgainst('catalog_definition.json', BASIC_CATALOG_DOCUMENT), undefined);
});

test('Refab catalog document is a valid A2UI v1.0 catalog', () => {
  assert.equal(validateAgainst('catalog_definition.json', REFAB_CATALOG_DOCUMENT), undefined);
  assert.equal((REFAB_CATALOG_DOCUMENT as { $id: string }).$id, REFAB_CATALOG_ID);
});

test('every Refab function is human-only, rendererOnly and needs user activation', () => {
  const functions = (REFAB_CATALOG_DOCUMENT as { functions: Record<string, Record<string, unknown>> }).functions;
  assert.deepEqual(new Set(Object.keys(functions)), HUMAN_ONLY_FUNCTIONS);
  for (const [name, fn] of Object.entries(functions)) {
    assert.equal(fn.allowedCallers, 'rendererOnly', name);
    assert.equal(fn.requiresUserActivation, true, name);
  }
  const catalog = createRefabCatalog();
  for (const name of HUMAN_ONLY_FUNCTIONS) {
    const impl = catalog.functions.get(name);
    assert.ok(impl, name);
    assert.equal(impl.allowedCallers, 'rendererOnly');
    assert.equal(impl.requiresUserActivation, true);
  }
});

test('Refab catalog holds the agent cards and the human-only cards, nothing else', () => {
  const catalog = createRefabCatalog();
  const expected = new Set([...AGENT_CARD_COMPONENTS, ...HUMAN_ONLY_COMPONENTS.keys()]);
  assert.deepEqual(new Set(catalog.components.keys()), expected);
  for (const card of ['PrinterPicker', 'SliceSummary', 'PrintProgress']) assert.ok(expected.has(card), card);
});

test('human-only components declare only their ID properties', () => {
  const components = (REFAB_CATALOG_DOCUMENT as { components: Record<string, { properties?: Record<string, unknown> }> })
    .components;
  for (const [type, idProps] of HUMAN_ONLY_COMPONENTS) {
    const props = Object.keys(components[type].properties ?? {}).filter(k => k !== 'component');
    assert.deepEqual(new Set(props), new Set(idProps), type);
  }
});

test('basic catalog implements every function it declares', () => {
  const catalog = createBasicCatalog({ openUrl: () => {} });
  assert.equal(catalog.id, BASIC_CATALOG_ID);
  const declared = Object.keys((BASIC_CATALOG_DOCUMENT as { functions: Record<string, unknown> }).functions);
  for (const name of declared) {
    assert.equal(typeof catalog.functions.get(name)?.execute, 'function', name);
  }
});
