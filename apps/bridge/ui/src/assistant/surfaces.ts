// The window's A2UI v1.0 surfaces (ADR-0022; app-socket.md, "Cards"): the
// cards the Assistant places, kept in memory while the window is open.
//
// Every message is checked before anything changes, and a message that
// breaks a rule changes nothing and is not shown:
// - the phone's rules (apps/mobile/src/a2ui/core/guard.ts): no human-only
//   function anywhere; human-only and ID-only cards carry only their IDs,
//   as plain strings;
// - the window's own: only `createSurface`, `updateComponents`,
//   `updateDataModel` and `deleteSurface`; only the Refab catalog and its
//   components; the catalog's ID pattern, enums and required properties;
//   values that are literals or `{"@path"}` bindings to the surface's data
//   model, and actions that are agent `event`s. No function call of any
//   kind runs here.

import { REFAB_CATALOG_ID, checkAgentMessage, componentSchema } from "./catalog";

/** One component as placed: `id`, `component` and its properties. */
export type Component = Record<string, unknown> & { id: string; component: string };

export interface Surface {
  surfaceId: string;
  components: Record<string, Component>;
  data: Record<string, unknown>;
}

export type Applied = { ok: true; created: string[]; deleted: string[] } | { ok: false; reason: string };

const MESSAGE_KINDS = ["createSurface", "updateComponents", "updateDataModel", "deleteSurface"] as const;
const SURFACE_ID = /^[A-Za-z0-9][A-Za-z0-9_.:-]{0,127}$/;
const MAX_COMPONENTS = 64;

function isObject(v: unknown): v is Record<string, unknown> {
  return v !== null && typeof v === "object" && !Array.isArray(v);
}

/** Whether `v` holds a function call anywhere (`@call`, `call`, `functionCall`). */
function hasCall(v: unknown, depth = 0): boolean {
  if (depth > 32) return true;
  if (Array.isArray(v)) return v.some((x) => hasCall(x, depth + 1));
  if (!isObject(v)) return false;
  if ("@call" in v || "call" in v || "functionCall" in v) return true;
  return Object.values(v).some((x) => hasCall(x, depth + 1));
}

function isBinding(v: unknown): boolean {
  return isObject(v) && Object.keys(v).length === 1 && typeof v["@path"] === "string" && v["@path"].startsWith("/");
}

/** A property's value against its schema: literal types, bindings, IDs and enums. */
function fits(value: unknown, schema: Record<string, unknown>): boolean {
  if (schema.const !== undefined) return value === schema.const;
  if (Array.isArray(schema.enum)) return (schema.enum as unknown[]).includes(value);
  const ref = typeof schema.$ref === "string" ? schema.$ref : "";
  if (ref.endsWith("DynamicString")) return typeof value === "string" || isBinding(value);
  if (ref.endsWith("DynamicNumber")) return (typeof value === "number" && Number.isFinite(value)) || isBinding(value);
  if (ref.endsWith("/Action")) {
    if (!isObject(value) || Object.keys(value).length !== 1 || !isObject(value.event)) return false;
    const event = value.event;
    if (typeof event.name !== "string" || event.name.length === 0) return false;
    return Object.keys(event).every((k) => k === "name" || k === "context" || k === "userMessage");
  }
  if (schema.type === "string") {
    if (typeof value !== "string") return false;
    return typeof schema.pattern !== "string" || new RegExp(schema.pattern).test(value);
  }
  if (schema.type === "array") {
    if (!Array.isArray(value)) return false;
    if (typeof schema.minItems === "number" && value.length < schema.minItems) return false;
    if (typeof schema.maxItems === "number" && value.length > schema.maxItems) return false;
    const items = isObject(schema.items) ? schema.items : null;
    return !items || value.every((item) => fits(item, items));
  }
  if (schema.type === "object") {
    if (!isObject(value)) return false;
    const props = isObject(schema.properties) ? (schema.properties as Record<string, Record<string, unknown>>) : {};
    const required = Array.isArray(schema.required) ? (schema.required as string[]) : [];
    if (!required.every((k) => k in value)) return false;
    if (schema.additionalProperties === false && !Object.keys(value).every((k) => k in props)) return false;
    return Object.entries(value).every(([k, v]) => !(k in props) || fits(v, props[k]!));
  }
  return true;
}

/** Why a component cannot be shown, or null when it can. */
export function componentProblem(c: unknown): string | null {
  if (!isObject(c) || typeof c.id !== "string" || c.id.length === 0 || c.id.length > 128) return "a component without an ID";
  if (typeof c.component !== "string") return "a component without a type";
  if ("@catalogId" in c && c["@catalogId"] !== REFAB_CATALOG_ID) return "a component from another catalog";
  const schema = componentSchema(c.component);
  if (!schema) return `'${c.component}' is not in the Refab catalog`;
  if (hasCall(c)) return "a function call";
  if (!fits(c, schema)) return `'${c.component}' does not fit the catalog`;
  return null;
}

function checkComponents(list: unknown): Component[] | string {
  if (!Array.isArray(list) || list.length > MAX_COMPONENTS) return "a component list that is not a list";
  for (const c of list) {
    const problem = componentProblem(c);
    if (problem) return problem;
  }
  return list as Component[];
}

/** The value at a JSON Pointer in `data`. */
export function atPointer(data: unknown, pointer: string): unknown {
  if (pointer === "" || pointer === "/") return data;
  let here: unknown = data;
  for (const raw of pointer.replace(/^\//, "").split("/")) {
    const key = raw.replace(/~1/g, "/").replace(/~0/g, "~");
    if (Array.isArray(here)) here = here[Number(key)];
    else if (isObject(here) && Object.prototype.hasOwnProperty.call(here, key)) here = here[key];
    else return undefined;
  }
  return here;
}

/** `data` with `value` at `pointer` (a copy; objects are made on the way). */
export function withValue(data: Record<string, unknown>, pointer: string, value: unknown): Record<string, unknown> {
  if (pointer === "" || pointer === "/") return isObject(value) ? { ...value } : {};
  const keys = pointer
    .replace(/^\//, "")
    .split("/")
    .map((k) => k.replace(/~1/g, "/").replace(/~0/g, "~"));
  const root: Record<string, unknown> = { ...data };
  let here = root;
  keys.forEach((key, i) => {
    if (key === "__proto__" || key === "constructor" || key === "prototype") return;
    if (i === keys.length - 1) {
      if (value === undefined) delete here[key];
      else here[key] = value;
    } else {
      const next = isObject(here[key]) ? { ...(here[key] as Record<string, unknown>) } : {};
      here[key] = next;
      here = next;
    }
  });
  return root;
}

/** A dynamic value: a literal, or the data model's value at its `@path`. */
export function resolve(value: unknown, data: Record<string, unknown>): unknown {
  if (isBinding(value)) return atPointer(data, (value as { "@path": string })["@path"]);
  return value;
}

/** The surfaces placed in this window. */
export class SurfaceStore {
  private readonly surfaces = new Map<string, Surface>();

  get(surfaceId: string): Surface | undefined {
    return this.surfaces.get(surfaceId);
  }

  /** Writes `value` at `pointer` in a surface's data model (the window's own input, e.g. a picked printer). */
  write(surfaceId: string, pointer: string, value: unknown): Surface | undefined {
    const s = this.surfaces.get(surfaceId);
    if (!s) return undefined;
    const next = { ...s, data: withValue(s.data, pointer, value) };
    this.surfaces.set(surfaceId, next);
    return next;
  }

  /** Applies one `assistant.a2ui` payload (a message, or a list of them); a refused one changes nothing. */
  apply(payload: unknown): Applied {
    const messages = Array.isArray(payload) ? payload : [payload];
    const created: string[] = [];
    const deleted: string[] = [];
    for (const message of messages) {
      const r = this.applyOne(message);
      if (!r.ok) return r;
      created.push(...r.created);
      deleted.push(...r.deleted);
    }
    return { ok: true, created, deleted };
  }

  private applyOne(message: unknown): Applied {
    const no = (reason: string): Applied => ({ ok: false, reason });
    if (!isObject(message) || message.version !== "1.0") return no("not an A2UI v1.0 message");
    const kinds = Object.keys(message).filter((k) => k !== "version");
    if (kinds.length !== 1 || !(MESSAGE_KINDS as readonly string[]).includes(kinds[0]!)) return no("a message the window does not take");
    if (checkAgentMessage(message).length > 0) return no("it breaks the human-only rules");
    const kind = kinds[0]!;
    const body = message[kind];
    if (!isObject(body) || typeof body.surfaceId !== "string" || !SURFACE_ID.test(body.surfaceId)) return no("no surface");
    const surfaceId = body.surfaceId;
    const existing = this.surfaces.get(surfaceId);
    switch (kind) {
      case "createSurface": {
        if (existing) return no("that surface exists");
        if (body.catalogId !== REFAB_CATALOG_ID) return no("not the Refab catalog");
        const allowed = ["surfaceId", "catalogId", "components", "dataModel", "sendDataModel"];
        if (!Object.keys(body).every((k) => allowed.includes(k)) || body.sendDataModel === true) return no("a field the window does not take");
        const components = body.components === undefined ? [] : checkComponents(body.components);
        if (typeof components === "string") return no(components);
        if (body.dataModel !== undefined && !isObject(body.dataModel)) return no("a data model that is not an object");
        this.surfaces.set(surfaceId, {
          surfaceId,
          components: Object.fromEntries(components.map((c) => [c.id, c])),
          data: isObject(body.dataModel) ? { ...body.dataModel } : {},
        });
        return { ok: true, created: [surfaceId], deleted: [] };
      }
      case "updateComponents": {
        if (!existing) return no("no such surface");
        const components = checkComponents(body.components);
        if (typeof components === "string") return no(components);
        const merged = { ...existing.components, ...Object.fromEntries(components.map((c) => [c.id, c])) };
        if (Object.keys(merged).length > MAX_COMPONENTS) return no("too many components");
        this.surfaces.set(surfaceId, { ...existing, components: merged });
        return { ok: true, created: [], deleted: [] };
      }
      case "updateDataModel": {
        if (!existing) return no("no such surface");
        const path = body.path === undefined ? "/" : body.path;
        if (typeof path !== "string" || !path.startsWith("/")) return no("a path that is not a pointer");
        if (hasCall(body.value)) return no("a function call");
        this.surfaces.set(surfaceId, { ...existing, data: withValue(existing.data, path, body.value) });
        return { ok: true, created: [], deleted: [] };
      }
      default: {
        if (!existing) return no("no such surface");
        this.surfaces.delete(surfaceId);
        return { ok: true, created: [], deleted: [surfaceId] };
      }
    }
  }
}
