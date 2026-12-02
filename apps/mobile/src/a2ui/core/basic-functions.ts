// Implementations of the A2UI v1.0 basic catalog functions, written against
// the v1.0 specification (a2ui_protocol.md, "Basic Component Catalog") and
// the function descriptions in catalogs/basic/v1/catalog.json.
//
// @a2ui/web_core ships its own implementations, but only behind the
// `catalogs/basic/v1` entry point, which also loads its Lit web components
// and fails without a DOM (React Native has none). So the renderer
// implements the functions here and reuses only the DOM-free helpers that
// the package root exports (the expression parser, the regex-dialect safety
// check, signals and errors).
//
// Behaviour and default messages deliberately match @a2ui/web_core's own
// basic functions (Copyright Google LLC, Apache-2.0; see
// ../vendor/a2ui/LICENSE), so an agent sees the same results from this
// renderer as from the reference renderers.

import {
  A2uiExpressionError,
  ExpressionParser,
  analyzeRegex,
  computed,
  createFunctionImplementation,
  getValue,
  isSignal,
} from '@a2ui/web_core';
import type { Catalog, DataContext, FunctionApi, FunctionImplementation } from '@a2ui/web_core';

export interface ValidationResult {
  valid: boolean;
  code?: string;
  message?: string;
  severity?: 'error' | 'warning' | 'info';
}

/** What the basic functions need from the app. */
export interface BasicFunctionHost {
  /** Opens an http(s) URL (React Native: `Linking.openURL`). */
  openUrl(url: string): void;
  /** BCP 47 locale for the format functions. Defaults to en-US. */
  locale?: string;
}

/**
 * The catalog the functions belong to. `formatString` resolves calls inside
 * `${...}` against it, as the specification requires, so it is set once the
 * catalog is built.
 */
export interface CatalogRef {
  current: Catalog<never, FunctionImplementation> | undefined;
}

const MAX_REGEX_VALUE_CODE_POINTS = 4096;
const ALLOWED_URL_SCHEMES = new Set(['http:', 'https:']);

/** DynamicBoolean coercion (a2ui_protocol.md, "DynamicBoolean and CheckRule Coercion"). */
export function coerceBoolean(value: unknown): boolean {
  if (typeof value === 'boolean') return value;
  if (value !== null && typeof value === 'object' && !Array.isArray(value)) {
    const valid = (value as { valid?: unknown }).valid;
    if (typeof valid === 'boolean') return valid;
    return false;
  }
  if (typeof value === 'string') return value.toLowerCase() === 'true';
  if (typeof value === 'number') return value !== 0 && !Number.isNaN(value);
  return false;
}

/** formatString's conversion of interpolated values to text. */
export function interpolationText(value: unknown): string {
  if (value === null || value === undefined) return '';
  if (typeof value === 'object') {
    try {
      return JSON.stringify(value) ?? '';
    } catch {
      return String(value);
    }
  }
  return String(value);
}

function codePointLength(text: string): number {
  let n = 0;
  for (const _ of text) n++;
  return n;
}

function result(valid: boolean, message: string, code?: string): ValidationResult {
  if (valid) return { valid: true };
  return code ? { valid: false, code, message } : { valid: false, message };
}

// ---------------------------------------------------------------------------
// Validation functions

export function required(value: unknown): ValidationResult {
  const empty =
    value === null ||
    value === undefined ||
    (typeof value === 'string' && value.length === 0) ||
    (Array.isArray(value) && value.length === 0);
  return result(!empty, 'This field is required.');
}

const regexCache = new Map<string, RegExp>();

function compileRegex(pattern: string): RegExp {
  const cached = regexCache.get(pattern);
  if (cached) return cached;
  const analysis = analyzeRegex(pattern);
  if (!analysis.ok) {
    throw new A2uiExpressionError(`Invalid or unsafe regex pattern (${analysis.reason}): ${pattern}`, 'regex');
  }
  let compiled: RegExp;
  try {
    compiled = new RegExp(pattern, 'u');
  } catch (err) {
    throw new A2uiExpressionError(`Invalid regex pattern (UNSUPPORTED_SYNTAX): ${pattern}`, 'regex', err);
  }
  if (regexCache.size >= 256) {
    const oldest = regexCache.keys().next().value;
    if (oldest !== undefined) regexCache.delete(oldest);
  }
  regexCache.set(pattern, compiled);
  return compiled;
}

export function regex(value: unknown, pattern: string): ValidationResult {
  const compiled = compileRegex(pattern);
  const text = interpolationText(value);
  if (codePointLength(text) > MAX_REGEX_VALUE_CODE_POINTS) {
    return { valid: false, message: 'Value is too long to match.' };
  }
  return result(compiled.test(text), 'Value does not match the required pattern.');
}

export function length(value: unknown, min?: number, max?: number): ValidationResult {
  const len = typeof value === 'string' ? codePointLength(value) : Array.isArray(value) ? value.length : 0;
  if (typeof min === 'number' && len < min) return result(false, `Minimum length is ${min}.`);
  if (typeof max === 'number' && len > max) return result(false, `Maximum length is ${max}.`);
  return { valid: true };
}

export function numeric(value: unknown, min?: number, max?: number): ValidationResult {
  const num = typeof value === 'string' && value.trim() === '' ? Number.NaN : Number(value);
  if (value === null || value === undefined || Number.isNaN(num)) {
    return result(false, 'Value must be a number.');
  }
  if (typeof min === 'number' && num < min) return result(false, `Minimum value is ${min}.`);
  if (typeof max === 'number' && num > max) return result(false, `Maximum value is ${max}.`);
  return { valid: true };
}

const EMAIL = /^[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}$/;

export function email(value: unknown): ValidationResult {
  const valid = typeof value === 'string' && EMAIL.test(value);
  if (valid) return { valid: true };
  return { valid: false, code: 'INVALID_EMAIL', severity: 'error', message: 'Please enter a valid email address (e.g. user@example.com).' };
}

// ---------------------------------------------------------------------------
// Logic

function booleanList(values: unknown, name: string): boolean[] {
  if (!Array.isArray(values) || values.length < 2) {
    throw new A2uiExpressionError(`'${name}' needs a list of at least two values.`, name);
  }
  return values.map(coerceBoolean);
}

// ---------------------------------------------------------------------------
// Formatting

const numberFormats = new Map<string, Intl.NumberFormat>();

function numberFormat(locale: string, options: Intl.NumberFormatOptions): Intl.NumberFormat {
  const key = `${locale}|${JSON.stringify(options)}`;
  let format = numberFormats.get(key);
  if (!format) {
    format = new Intl.NumberFormat(locale, options);
    numberFormats.set(key, format);
  }
  return format;
}

function toNumber(value: unknown, name: string): number {
  const num = typeof value === 'string' && value.trim() !== '' ? Number(value) : value;
  if (typeof num !== 'number' || Number.isNaN(num)) {
    throw new A2uiExpressionError(`'${name}' needs a number, got ${interpolationText(value)}.`, name);
  }
  return num;
}

function fractionDigits(decimals: unknown): Intl.NumberFormatOptions {
  if (decimals === undefined || decimals === null) return {};
  const d = Math.max(0, Math.min(20, Math.trunc(Number(decimals))));
  if (Number.isNaN(d)) return {};
  return { minimumFractionDigits: d, maximumFractionDigits: d };
}

export function formatNumber(value: unknown, decimals: unknown, grouping: unknown, locale: string): string {
  const num = toNumber(value, 'formatNumber');
  const useGrouping = grouping === undefined || grouping === null ? true : coerceBoolean(grouping);
  return numberFormat(locale, { ...fractionDigits(decimals), useGrouping }).format(num);
}

export function formatCurrency(value: unknown, currency: unknown, decimals: unknown, grouping: unknown, locale: string): string {
  const num = toNumber(value, 'formatCurrency');
  const code = typeof currency === 'string' ? currency.trim().toUpperCase() : '';
  if (!/^[A-Z]{3}$/.test(code)) {
    throw new A2uiExpressionError(`'formatCurrency' needs an ISO 4217 currency code, got ${interpolationText(currency)}.`, 'formatCurrency');
  }
  const useGrouping = grouping === undefined || grouping === null ? true : coerceBoolean(grouping);
  return numberFormat(locale, { style: 'currency', currency: code, ...fractionDigits(decimals), useGrouping }).format(num);
}

interface WallClock {
  year: number;
  month: number; // 1-12
  day: number;
  hour: number;
  minute: number;
  second: number;
}

const ISO_TIMESTAMP =
  /^(\d{4})-(\d{2})-(\d{2})(?:[T ](\d{2}):(\d{2})(?::(\d{2})(?:\.(\d{1,9}))?)?)?(Z|[+-]\d{2}:?\d{2})?$/;

/**
 * Reads a timestamp as the wall-clock time it was written in: an ISO 8601
 * string keeps its written fields (with or without an offset), and a number
 * is milliseconds since the epoch, read in UTC. Returns undefined when the
 * value is not a real date.
 */
function parseWallClock(value: unknown): WallClock | undefined {
  if (typeof value === 'number' && Number.isFinite(value)) {
    const d = new Date(value);
    return {
      year: d.getUTCFullYear(),
      month: d.getUTCMonth() + 1,
      day: d.getUTCDate(),
      hour: d.getUTCHours(),
      minute: d.getUTCMinutes(),
      second: d.getUTCSeconds(),
    };
  }
  if (typeof value !== 'string') return undefined;
  const m = ISO_TIMESTAMP.exec(value.trim());
  if (!m) return undefined;
  const clock: WallClock = {
    year: Number(m[1]),
    month: Number(m[2]),
    day: Number(m[3]),
    hour: m[4] ? Number(m[4]) : 0,
    minute: m[5] ? Number(m[5]) : 0,
    second: m[6] ? Number(m[6]) : 0,
  };
  const check = new Date(Date.UTC(clock.year, clock.month - 1, clock.day, clock.hour, clock.minute, clock.second));
  if (
    check.getUTCFullYear() !== clock.year ||
    check.getUTCMonth() !== clock.month - 1 ||
    check.getUTCDate() !== clock.day ||
    check.getUTCHours() !== clock.hour ||
    check.getUTCMinutes() !== clock.minute ||
    check.getUTCSeconds() !== clock.second
  ) {
    return undefined;
  }
  return clock;
}

const nameFormats = new Map<string, Intl.DateTimeFormat>();

function dateName(locale: string, clock: WallClock, option: Intl.DateTimeFormatOptions): string {
  const key = `${locale}|${JSON.stringify(option)}`;
  let format = nameFormats.get(key);
  if (!format) {
    format = new Intl.DateTimeFormat(locale, { ...option, timeZone: 'UTC' });
    nameFormats.set(key, format);
  }
  return format.format(new Date(Date.UTC(clock.year, clock.month - 1, clock.day, 12)));
}

const pad = (n: number, width: number): string => String(n).padStart(width, '0');
const DATE_TOKENS = /yyyy|yy|MMMM|MMM|MM|M|EEEE|E|dd|d|HH|H|hh|h|mm|ss|a|'[^']*'/g;

export function formatDate(value: unknown, pattern: unknown, locale: string): string {
  const format = typeof pattern === 'string' && pattern.length > 0 ? pattern : 'yyyy-MM-dd';
  if (format === 'ISO') {
    const d = typeof value === 'number' || typeof value === 'string' ? new Date(value) : undefined;
    if (!d || Number.isNaN(d.getTime()) || (typeof value === 'string' && !parseWallClock(value))) return '';
    return d.toISOString();
  }
  const clock = parseWallClock(value);
  if (!clock) return '';
  return format.replace(DATE_TOKENS, token => {
    switch (token) {
      case 'yyyy': return pad(clock.year, 4);
      case 'yy': return pad(clock.year % 100, 2);
      case 'MMMM': return dateName(locale, clock, { month: 'long' });
      case 'MMM': return dateName(locale, clock, { month: 'short' });
      case 'MM': return pad(clock.month, 2);
      case 'M': return String(clock.month);
      case 'EEEE': return dateName(locale, clock, { weekday: 'long' });
      case 'E': return dateName(locale, clock, { weekday: 'short' });
      case 'dd': return pad(clock.day, 2);
      case 'd': return String(clock.day);
      case 'HH': return pad(clock.hour, 2);
      case 'H': return String(clock.hour);
      case 'hh': return pad(clock.hour % 12 === 0 ? 12 : clock.hour % 12, 2);
      case 'h': return String(clock.hour % 12 === 0 ? 12 : clock.hour % 12);
      case 'mm': return pad(clock.minute, 2);
      case 'ss': return pad(clock.second, 2);
      case 'a': return clock.hour < 12 ? 'AM' : 'PM';
      default: return token.slice(1, -1); // 'quoted literal'
    }
  });
}

const pluralRules = new Map<string, Intl.PluralRules>();

export function pluralize(value: unknown, forms: Record<string, unknown>, locale: string): string {
  const num = toNumber(value, 'pluralize');
  const pick = (key: string): string | undefined =>
    typeof forms[key] === 'string' ? (forms[key] as string) : undefined;
  const exact = num === 0 ? pick('zero') : num === 1 ? pick('one') : num === 2 ? pick('two') : undefined;
  if (exact !== undefined) return exact;
  let rules = pluralRules.get(locale);
  if (!rules) {
    rules = new Intl.PluralRules(locale);
    pluralRules.set(locale, rules);
  }
  const category = rules.select(num);
  const chosen = pick(category) ?? pick('other');
  if (chosen === undefined) {
    throw new A2uiExpressionError("'pluralize' needs an 'other' form.", 'pluralize');
  }
  return chosen;
}

export function checkedUrl(url: unknown): string {
  if (typeof url !== 'string') {
    throw new A2uiExpressionError("'openUrl' needs a URL string.", 'openUrl');
  }
  let parsed: URL;
  try {
    parsed = new URL(url);
  } catch {
    throw new A2uiExpressionError(`'openUrl' got an invalid URL: ${url}`, 'openUrl');
  }
  if (!ALLOWED_URL_SCHEMES.has(parsed.protocol)) {
    throw new A2uiExpressionError(`'openUrl' refuses the ${parsed.protocol} scheme.`, 'openUrl');
  }
  return parsed.toString();
}

// ---------------------------------------------------------------------------
// formatString

type Part = string | Record<string, unknown> | unknown[];

/**
 * Turns a parsed `${...}` part into a v1.0 dynamic value. Calls name the
 * catalog formatString runs in; `@` system functions stay catalogless.
 */
function toDynamicValue(part: unknown, catalogId: string): unknown {
  if (Array.isArray(part)) return part.map(item => toDynamicValue(item, catalogId));
  if (part === null || typeof part !== 'object') return part;
  const obj = part as Record<string, unknown>;
  if (typeof obj.path === 'string' && obj['@path'] === undefined) return { '@path': obj.path };
  const name = typeof obj['@call'] === 'string' ? obj['@call'] : typeof obj.call === 'string' ? obj.call : undefined;
  if (name !== undefined) {
    const args: Record<string, unknown> = {};
    if (obj.args && typeof obj.args === 'object' && !Array.isArray(obj.args)) {
      for (const [k, v] of Object.entries(obj.args)) {
        Object.defineProperty(args, k, { value: toDynamicValue(v, catalogId), enumerable: true, writable: true, configurable: true });
      }
    }
    return name.startsWith('@') ? { '@call': name, args } : { '@call': name, args, catalogId };
  }
  const out: Record<string, unknown> = {};
  for (const [k, v] of Object.entries(obj)) {
    Object.defineProperty(out, k, { value: toDynamicValue(v, catalogId), enumerable: true, writable: true, configurable: true });
  }
  return out;
}

/** Throws when a `${...}` part calls a function its catalog does not implement. */
function assertCallsImplemented(value: unknown, catalog: CatalogRef['current']): void {
  if (Array.isArray(value)) {
    value.forEach(v => assertCallsImplemented(v, catalog));
    return;
  }
  if (value === null || typeof value !== 'object') return;
  const obj = value as Record<string, unknown>;
  const name = obj['@call'];
  if (typeof name === 'string' && !name.startsWith('@')) {
    const fn = catalog?.functions.get(name) as Partial<FunctionImplementation> | undefined;
    if (!fn || typeof fn.execute !== 'function') {
      throw new A2uiExpressionError(`Function '${name}' is not available in formatString's catalog.`, name);
    }
  }
  for (const v of Object.values(obj)) assertCallsImplemented(v, catalog);
}

export function formatString(template: unknown, context: DataContext, catalogId: string, catalog: CatalogRef): unknown {
  const text = typeof template === 'string' ? template : interpolationText(template);
  const parts = new ExpressionParser().parse(text) as Part[];
  if (parts.length === 0) return '';
  const signals = parts.map(part => {
    if (typeof part === 'string') return part;
    const dynamic = toDynamicValue(part, catalogId);
    assertCallsImplemented(dynamic, catalog.current);
    return context.resolveSignal(dynamic);
  });
  return computed(() => signals.map(p => interpolationText(isSignal(p) ? getValue(p) : p)).join(''));
}

// ---------------------------------------------------------------------------
// Catalog wiring

function api(apis: ReadonlyMap<string, FunctionApi>, name: string): FunctionApi {
  const found = apis.get(name);
  if (!found) throw new Error(`The basic catalog document has no function '${name}'.`);
  return found;
}

/**
 * Builds the function implementations for the basic catalog from the
 * function declarations the catalog document makes (schemas, return types,
 * callers and activation all come from the document).
 */
export function createBasicFunctions(
  apis: ReadonlyMap<string, FunctionApi>,
  catalogId: string,
  catalog: CatalogRef,
  host: BasicFunctionHost,
): FunctionImplementation[] {
  const locale = host.locale ?? 'en-US';
  const impl = (
    name: string,
    run: (args: Record<string, unknown>, context: DataContext) => unknown,
  ): FunctionImplementation => {
    const decl = api(apis, name);
    return createFunctionImplementation(
      {
        name: decl.name,
        returnType: decl.returnType,
        schema: decl.schema,
        allowedCallers: decl.allowedCallers,
        requiresUserActivation: decl.requiresUserActivation,
        description: decl.description,
      },
      // The declared return types are checked by web_core; the casts only
      // bridge the generic signature.
      ((args: Record<string, unknown>, context: DataContext) => run(args, context)) as never,
    );
  };
  return [
    impl('required', args => required(args.value)),
    impl('regex', args => regex(args.value, String(args.pattern))),
    impl('length', args => length(args.value, args.min as number | undefined, args.max as number | undefined)),
    impl('numeric', args => numeric(args.value, args.min as number | undefined, args.max as number | undefined)),
    impl('email', args => email(args.value)),
    impl('formatString', (args, context) => formatString(args.value, context, catalogId, catalog)),
    impl('formatNumber', args => formatNumber(args.value, args.decimals, args.grouping, locale)),
    impl('formatCurrency', args => formatCurrency(args.value, args.currency, args.decimals, args.grouping, locale)),
    impl('formatDate', args => formatDate(args.value, args.format, locale)),
    impl('pluralize', args => pluralize(args.value, args, locale)),
    impl('openUrl', args => {
      host.openUrl(checkedUrl(args.url));
      return undefined;
    }),
    impl('and', args => booleanList(args.values, 'and').every(Boolean)),
    impl('or', args => booleanList(args.values, 'or').some(Boolean)),
    impl('not', args => !coerceBoolean(args.value)),
  ];
}
