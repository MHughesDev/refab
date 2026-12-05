// Shared pieces of the A2UI conformance runners: loading the vendored YAML
// suites and catalogs, strict key checks, and the $match / $ref matchers.

import { readFileSync } from 'node:fs';
import assert from 'node:assert/strict';
import { parse } from 'yaml';

const VENDOR = new URL('../../vendor/a2ui/', import.meta.url);

/** The protocol versions this renderer implements. Cases for others are skipped. */
export const SUPPORTED_PROTOCOL_VERSIONS = new Set(['1.0']);

export type Case = Record<string, unknown> & { name: string };

export function loadSuite(relative: string): Case[] {
  const cases = parse(readFileSync(new URL(`conformance/${relative}`, VENDOR), 'utf8')) as Case[];
  assert.ok(Array.isArray(cases) && cases.length > 0, `${relative} has no cases`);
  return cases;
}

/** A vendored A2UI file by its path in the A2UI repository. */
export function loadVendorJson(relative: string): Record<string, unknown> {
  return JSON.parse(readFileSync(new URL(relative, VENDOR), 'utf8')) as Record<string, unknown>;
}

export function assertKnownKeys(value: unknown, known: ReadonlySet<string>, where: string): void {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return;
  for (const key of Object.keys(value)) {
    assert.ok(known.has(key), `${where}: unknown key '${key}' (the harness must learn it before the case can count as passed)`);
  }
}

function isMatchAny(value: unknown): boolean {
  return (
    !!value &&
    typeof value === 'object' &&
    !Array.isArray(value) &&
    Object.keys(value).length === 1 &&
    (value as Record<string, unknown>).$match === 'any'
  );
}

/** Deep equality where an expected `{"$match": "any"}` accepts any defined, non-null value. */
export function assertMatches(actual: unknown, expected: unknown, where: string): void {
  if (isMatchAny(expected)) {
    assert.ok(actual !== undefined && actual !== null, `${where}: expected a value`);
    return;
  }
  if (Array.isArray(expected)) {
    assert.ok(Array.isArray(actual), `${where}: expected an array, got ${JSON.stringify(actual)}`);
    assert.equal(actual.length, expected.length, `${where}: length of ${JSON.stringify(actual)}`);
    expected.forEach((e, i) => assertMatches(actual[i], e, `${where}[${i}]`));
    return;
  }
  if (expected && typeof expected === 'object') {
    assert.ok(actual && typeof actual === 'object' && !Array.isArray(actual), `${where}: expected an object, got ${JSON.stringify(actual)}`);
    const a = actual as Record<string, unknown>;
    const e = expected as Record<string, unknown>;
    assert.deepEqual(Object.keys(a).sort(), Object.keys(e).sort(), `${where}: keys of ${JSON.stringify(actual)}`);
    for (const key of Object.keys(e)) assertMatches(a[key], e[key], `${where}.${key}`);
    return;
  }
  assert.deepEqual(actual, expected, where);
}

/** Replaces `{"$ref": "lastCallId"}` with the last function call ID seen. */
export function substituteRefs(value: unknown, lastCallId: string | undefined): unknown {
  if (Array.isArray(value)) return value.map(v => substituteRefs(v, lastCallId));
  if (value && typeof value === 'object') {
    const rec = value as Record<string, unknown>;
    if (Object.keys(rec).length === 1 && rec.$ref === 'lastCallId') return lastCallId ?? '';
    return Object.fromEntries(Object.entries(rec).map(([k, v]) => [k, substituteRefs(v, lastCallId)]));
  }
  return value;
}
