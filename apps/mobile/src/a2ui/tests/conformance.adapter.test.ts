// A2UI conformance: core/adapter_conformance.yaml (every case) and
// core/accessibility.yaml, rendered by this renderer's React Native view
// layer under react-test-renderer.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { assertKnownKeys, loadSuite, SUPPORTED_PROTOCOL_VERSIONS } from './support/conformance.ts';
import { assertAccessibilityTree, CASE_KEYS, createHarness, disposeHarness, runStep } from './support/adapter-harness.ts';

/**
 * Assertions this renderer cannot run, with the reason. Everything else in
 * the two suites runs; an unknown key fails the case.
 */
const UNSUPPORTED: Record<string, string> = {
  axeCore: 'axe-core audits a DOM; React Native has none. The same attributes are checked through accessibilityTree.',
  surface: 'The inline `surface` map is for headless runners that inspect accessibility attributes before rendering; this runner renders the `messages`.',
};

const adapterCases = loadSuite('core/adapter_conformance.yaml');

test('adapter suite: every case is a v1.0 render_surface case', () => {
  assert.ok(adapterCases.length >= 20, `only ${adapterCases.length} cases`);
  for (const c of adapterCases) {
    assert.equal(c.action, 'render_surface', c.name);
    assert.ok(SUPPORTED_PROTOCOL_VERSIONS.has(String(c.protocolVersion)), c.name);
  }
});

for (const c of adapterCases) {
  test(`adapter_conformance.yaml: ${c.name}`, async () => {
    assertKnownKeys(c, CASE_KEYS, c.name);
    const state = createHarness(c);
    try {
      for (const [i, step] of (c.steps as Record<string, unknown>[]).entries()) {
        await runStep(state, step, `${c.name}.steps[${i}]`);
      }
    } finally {
      await disposeHarness(state);
    }
  });
}

const A11Y_CASE_KEYS = new Set(['name', 'features', 'description', 'protocolVersion', 'catalogPath', 'action', 'messages', 'steps', 'assertions', 'surface']);
const A11Y_ASSERTION_KEYS = new Set(['accessibilityTree', 'axeCore']);

const a11yCases = loadSuite('core/accessibility.yaml');

test('accessibility suite: every case is a v1.0 accessibility_check case', () => {
  assert.ok(a11yCases.length >= 5);
  for (const c of a11yCases) {
    assert.equal(c.action, 'accessibility_check', c.name);
    assert.equal(c.protocolVersion, '1.0', c.name);
    assert.equal(c.catalogPath, 'catalogs/basic/v1/catalog.json', c.name);
  }
  assert.ok(Object.keys(UNSUPPORTED).every(k => k.length > 0));
});

for (const c of a11yCases) {
  test(`accessibility.yaml: ${c.name}`, async () => {
    assertKnownKeys(c, A11Y_CASE_KEYS, c.name);
    const state = createHarness({ protocolVersion: '1.0', catalogPaths: [c.catalogPath] });
    // Cases with steps mount from them; the top-level messages and
    // assertions then describe the same first state for headless runners.
    const steps = (c.steps as Record<string, unknown>[] | undefined) ?? [{ messages: c.messages, assertions: c.assertions }];
    try {
      for (const [i, step] of steps.entries()) {
        const where = `${c.name}.steps[${i}]`;
        const assertions = (step.assertions ?? {}) as Record<string, unknown>;
        assertKnownKeys(assertions, A11Y_ASSERTION_KEYS, `${where}.assertions`);
        await runStep(state, { messages: step.messages }, where);
        assert.ok(assertions.accessibilityTree, `${where}: nothing to check`);
        assertAccessibilityTree(state, assertions.accessibilityTree as Record<string, Record<string, unknown>>, where);
        // axeCore: UNSUPPORTED (see above).
      }
    } finally {
      await disposeHarness(state);
    }
  });
}
