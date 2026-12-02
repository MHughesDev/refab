// A2UI conformance: core/functions.yaml, the v1.0 cases, run against this
// renderer's own basic catalog function implementations (core/basic-functions.ts).
//
// Cases without a protocolVersion describe the v0.9 basic catalog (the
// reference runners evaluate them against their v0.9 catalog) and v0.9
// cases are out of scope: this renderer implements A2UI v1.0 only.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  A2uiCatalogError,
  A2uiExpressionError,
  A2uiValidationError,
  Catalog,
  DataContext,
  DataModel,
  getValue,
  isSignal,
  MessageProcessor,
  NodeResolver,
  peekValue,
  ResolvedBinding,
  SurfaceModel,
} from '@a2ui/web_core';
import type { ComponentNode } from '@a2ui/web_core';
import { BASIC_CATALOG_ID, createBasicCatalog } from '../core/catalogs.ts';
import type { RendererCatalog } from '../core/catalogs.ts';
import { assertKnownKeys, loadSuite, loadVendorJson, SUPPORTED_PROTOCOL_VERSIONS } from './support/conformance.ts';
import type { Case } from './support/conformance.ts';

const CASE_KEYS = new Set([
  'name',
  'features',
  'description',
  'action',
  'protocolVersion',
  'catalog',
  'catalogPaths',
  'catalogId',
  'surface',
  'dataModel',
  'function',
  'args',
  'steps',
  'expect',
  'expectError',
]);
const SURFACE_KEYS = new Set(['catalogId']);
const EXPECT_ERROR_KEYS = new Set(['category', 'message', 'code']);
const STEP_KEYS = new Set(['payload', 'expectError']);

const ERROR_CLASSES: Record<string, new (...args: never[]) => Error> = {
  ExpressionError: A2uiExpressionError,
  CatalogError: A2uiCatalogError,
  ValidationError: A2uiValidationError,
};
const ERROR_CODES: Record<string, string[]> = {
  ExpressionError: ['EXPRESSION_ERROR'],
  CatalogError: ['CATALOG_ERROR', 'CATALOG_NOT_FOUND'],
  ValidationError: ['VALIDATION_FAILED', 'VALIDATION_ERROR', 'INVALID_ARGUMENT'],
};

/** catalogPaths this runner can load, by path in the A2UI repository. */
function loadCatalogPath(path: string): RendererCatalog | undefined {
  switch (path) {
    case 'catalogs/basic/v1/catalog.json':
      return createBasicCatalog({ openUrl: () => {}, locale: 'en-US' });
    case 'conformance/test_data/catalogs/custom_catalog_v1_0.json':
    case 'conformance/test_data/catalogs/allowed_callers_catalog_v1_0.json':
      return Catalog.fromJson(loadVendorJson(path)) as unknown as RendererCatalog;
    case 'catalogs/basic/v0_9/catalog.json':
      // A v0.9 catalog: never available to a v1.0 surface, so the cases that
      // list it (to prove exactly that) run without it.
      return undefined;
    default:
      throw new Error(`Conformance runner cannot load catalog path ${path}`);
  }
}

function versionOf(c: Case): string | undefined {
  return (c.protocolVersion as string | undefined) ?? ((c.catalog as { protocolVersion?: string } | undefined)?.protocolVersion);
}

interface Raised {
  error?: unknown;
  dispatched?: { code?: string; message?: string };
}

function assertRaised(raised: Raised, expected: unknown, where: string): void {
  assert.ok(raised.error !== undefined || raised.dispatched !== undefined, `${where}: expected an error`);
  const spec = (typeof expected === 'object' && expected !== null ? expected : { message: String(expected) }) as {
    category?: string;
    message?: string;
    code?: string;
  };
  assertKnownKeys(spec, EXPECT_ERROR_KEYS, `${where}.expectError`);
  const err = raised.error as (Error & { code?: string; details?: unknown }) | undefined;
  const text = err
    ? [err.message, err.code, JSON.stringify(err.details ?? null)].join(' ')
    : [raised.dispatched?.message, raised.dispatched?.code].join(' ');
  if (spec.category) {
    if (err) {
      const cls = ERROR_CLASSES[spec.category];
      assert.ok(cls, `${where}: unknown error category ${spec.category}`);
      assert.ok(err instanceof cls, `${where}: expected ${spec.category}, got ${err.constructor.name}: ${err.message}`);
    } else {
      assert.ok(ERROR_CODES[spec.category]?.includes(String(raised.dispatched?.code)), `${where}: expected ${spec.category}, got ${raised.dispatched?.code}`);
    }
  }
  if (spec.code) assert.ok(text.includes(spec.code), `${where}: expected code ${spec.code} in ${text}`);
  if (spec.message) assert.ok(text.includes(spec.message), `${where}: expected '${spec.message}' in ${text}`);
}

function evaluate(c: Case): { value?: unknown; raised: Raised } {
  const raised: Raised = {};
  const catalogs = ((c.catalogPaths as string[] | undefined) ?? ['catalogs/basic/v1/catalog.json'])
    .map(loadCatalogPath)
    .filter((cat): cat is RendererCatalog => !!cat);
  const available = new Map(catalogs.map(cat => [cat.id, cat]));
  let surface: SurfaceModel;
  let call: Record<string, unknown>;
  if (c.surface) {
    assertKnownKeys(c.surface, SURFACE_KEYS, `${c.name}.surface`);
    const defaultId = (c.surface as { catalogId?: string }).catalogId;
    const defaultCatalog = defaultId ? available.get(defaultId) : undefined;
    assert.ok(!defaultId || defaultCatalog, `${c.name}: surface catalog ${defaultId} not loaded`);
    surface = new SurfaceModel('main', defaultCatalog as never, available as never, undefined, false, new DataModel((c.dataModel as Record<string, unknown>) ?? {}), undefined, undefined, '1.0');
    call = { '@call': c.function, args: c.args };
    if (c.catalogId !== undefined) call.catalogId = c.catalogId;
  } else {
    // Standalone, as the reference runners do it: the first catalog's
    // implementation, executed directly with the case's literal arguments.
    surface = new SurfaceModel('main', catalogs[0] as never, available as never, undefined, false, new DataModel((c.dataModel as Record<string, unknown>) ?? {}), undefined, undefined, '1.0');
    call = {};
  }
  const sub = surface.onError.subscribe(e => {
    raised.dispatched ??= { code: e.code, message: e.message };
  });
  let value: unknown;
  try {
    const context = new DataContext(surface, '/');
    if (c.surface) {
      value = context.resolveDynamicValue(call);
    } else {
      const fn = catalogs[0].functions.get(String(c.function));
      assert.ok(fn, `${c.name}: no function ${String(c.function)}`);
      value = fn.execute(c.args as never, context);
    }
    if (isSignal(value)) value = getValue(value);
  } catch (e) {
    raised.error = e;
  }
  sub.unsubscribe();
  surface.dispose();
  return { value, raised };
}

function resolvedText(node: ComponentNode | undefined): unknown {
  if (!node) return undefined;
  const text = (peekValue(node.props) as { text?: unknown }).text;
  return text instanceof ResolvedBinding ? text.value : text;
}

function collect(node: ComponentNode | undefined, out: Map<string, ComponentNode>): void {
  if (!node) return;
  out.set(node.componentId, node);
  const props = peekValue(node.props) as Record<string, unknown>;
  for (const value of Object.values(props)) {
    for (const child of Array.isArray(value) ? value : [value]) {
      if (child && typeof child === 'object' && 'componentId' in child && 'props' in child) {
        collect(child as ComponentNode, out);
      }
    }
  }
}

/** `validate`: the payload through a MessageProcessor, then the resolved components. */
function runValidate(c: Case): void {
  const basic = createBasicCatalog({ openUrl: () => {}, locale: 'en-US' });
  for (const [i, step] of ((c.steps as Record<string, unknown>[]) ?? []).entries()) {
    assertKnownKeys(step, STEP_KEYS, `${c.name}.steps[${i}]`);
    // The suites name the basic catalog "basic" in these cases.
    const payload = JSON.parse(JSON.stringify(step.payload).replaceAll('"catalogId":"basic"', `"catalogId":"${BASIC_CATALOG_ID}"`));
    const processor = new MessageProcessor([basic]);
    const raised: Raised = {};
    const errors = processor.processMessagesWithErrors(payload);
    if (errors.length > 0) raised.dispatched = { code: errors[0].error.code, message: errors[0].error.message };
    const nodes = new Map<string, ComponentNode>();
    const resolvers: NodeResolver[] = [];
    for (const surface of processor.getSurfaces().values()) {
      surface.onError.subscribe(e => {
        raised.dispatched ??= { code: e.code, message: e.message };
      });
      const resolver = new NodeResolver(surface, surface.defaultCatalog);
      resolvers.push(resolver);
      collect(peekValue(resolver.rootNode), nodes);
    }
    const isLast = i === (c.steps as unknown[]).length - 1;
    const expectError = step.expectError ?? (isLast ? c.expectError : undefined);
    if (expectError) {
      assertRaised(raised, expectError, `${c.name}.steps[${i}]`);
    } else {
      assert.equal(raised.dispatched, undefined, `${c.name}: unexpected error ${JSON.stringify(raised.dispatched)}`);
    }
    if (isLast && c.expect) {
      type Expected = { surfaces: Record<string, { components: Record<string, { component: string; text: unknown }> }> };
      const expected = (c.expect as Expected).surfaces;
      for (const surfaceExpect of Object.values(expected)) {
        for (const [id, comp] of Object.entries(surfaceExpect.components)) {
          const node = nodes.get(id);
          assert.ok(node, `${c.name}: component ${id} not resolved`);
          assert.equal(node.type, comp.component, `${c.name}: ${id} type`);
          assert.deepEqual(resolvedText(node), comp.text, `${c.name}: ${id} text`);
        }
      }
    }
    resolvers.forEach(r => r.dispose());
    processor.dispose();
  }
}

const cases = loadSuite('core/functions.yaml');
const inScope = cases.filter(c => SUPPORTED_PROTOCOL_VERSIONS.has(String(versionOf(c))));

test('functions suite: every v1.0 case is run', () => {
  assert.ok(inScope.length >= 50, `only ${inScope.length} v1.0 cases found`);
  const skipped = cases.filter(c => !inScope.includes(c));
  for (const c of skipped) {
    const v = versionOf(c);
    assert.ok(v === undefined || v === 'v0.9', `${c.name}: unexpected protocol version ${v}`);
  }
});

for (const c of inScope) {
  test(`functions.yaml: ${c.name}`, () => {
    assertKnownKeys(c, CASE_KEYS, c.name);
    if (c.action === 'validate') {
      runValidate(c);
      return;
    }
    assert.equal(c.action, 'evaluate_function', `${c.name}: unknown action ${String(c.action)}`);
    const { value, raised } = evaluate(c);
    if (c.expectError !== undefined) {
      assertRaised(raised, c.expectError, c.name);
    } else {
      assert.equal(raised.error, undefined, `${c.name}: threw ${String(raised.error)}`);
      assert.equal(raised.dispatched, undefined, `${c.name}: reported ${JSON.stringify(raised.dispatched)}`);
      const actual = value === undefined ? null : JSON.parse(JSON.stringify(value));
      const expected = c.expect as Record<string, unknown> | null;
      if (expected && typeof expected === 'object' && !Array.isArray(expected) && Object.keys(expected).length === 1 && 'valid' in expected) {
        // A ValidationResult expectation names only `valid`; the message is
        // the implementation's own (the reference runner compares the same way).
        assert.equal(actual?.valid, expected.valid, c.name);
      } else {
        assert.deepEqual(actual, expected, c.name);
      }
    }
  });
}
