// The A2UI framework-adapter conformance harness for this React Native
// renderer (conformance_harness_implementation_guide.md, "Framework adapter
// harness"): mounts surfaces with A2uiSurfaceView under react-test-renderer,
// drives them like a person would (through the rendered controls) and checks
// the view tree, accessibility, identity, data model, actions, errors and the
// outbound wire messages.

import assert from 'node:assert/strict';
import { act } from 'react';
import type { ReactTestInstance } from 'react-test-renderer';
import { Catalog, createFunctionImplementation, MessageProcessor, peekValue, ResolvedBinding } from '@a2ui/web_core';
import type { ComponentApi, ComponentNode, FunctionApi, FunctionImplementation, NodeResolver, SurfaceModel } from '@a2ui/web_core';
import { invokeNodeAction } from '../../core/actions.ts';
import { BASIC_CATALOG_ID, createBasicCatalog } from '../../core/catalogs.ts';
import type { RendererCatalog } from '../../core/catalogs.ts';
import { A2uiOutbound } from '../../core/outbound.ts';
import { controlTestIdOf, h, testIdOf, validationOf } from '../../native/kit.ts';
import type { ViewComponent, ViewProps } from '../../native/kit.ts';
import { A2uiSurfaceView } from '../../native/surface-view.ts';
import type { ViewOverrides } from '../../native/surface-view.ts';
import { assertKnownKeys, assertMatches, substituteRefs } from './conformance.ts';
import { fire, flush, mount, press, TEST_PRIMITIVES, textOf } from './render.ts';
import type { HostHandle, Mounted } from './render.ts';
import { validateAgainst } from './schemas.ts';

export const CASE_KEYS = new Set([
  'name',
  'features',
  'description',
  'protocolVersion',
  'catalogPaths',
  'catalogs',
  'strictMode',
  'action',
  'steps',
]);

export const STEP_KEYS = new Set([
  'op',
  'messages',
  'targetNode',
  'inputValue',
  'userActivation',
  'expectViewTree',
  'expectSameViewIdentity',
  'expectNewViewIdentity',
  'expectDisposedNodes',
  'expectSurfaceRemoved',
  'expectDataModel',
  'expectActions',
  'expectErrors',
  'expectAccessibilityTree',
  'expectThemeAbsent',
  'expectActiveSubscriptions',
  'expectOutbound',
]);

const VIEW_TREE_KEYS = new Set([
  'id',
  'type',
  'state',
  'occupiesLayout',
  'text',
  'value',
  'url',
  'name',
  'axis',
  'isValid',
  'validationErrors',
  'validationResults',
  'hints',
  'children',
]);

export const A11Y_KEYS = new Set(['label', 'description', 'live', 'hidden', 'role', 'checked']);

interface ExtraCatalogEntry {
  catalogId: string;
  protocolVersion?: string;
  components?: Record<string, { properties?: Record<string, unknown> }>;
  functions?: Record<string, unknown>;
}

export interface HarnessState {
  processor: MessageProcessor<ComponentApi>;
  outbound: Record<string, unknown>[];
  actions: Record<string, unknown>[];
  errors: Record<string, unknown>[];
  openedUrls: string[];
  surface?: SurfaceModel<ComponentApi>;
  view?: Mounted;
  resolver?: NodeResolver;
  unmounted: boolean;
  views: ViewOverrides;
  /** Properties declared by the case's inline catalogs: view-tree keys too. */
  customProps: Set<string>;
  lastCallId?: string;
  previousHosts: Map<string, HostHandle>;
  previousNodes: Map<string, ComponentNode>;
}

/** The test-only `incrementCounter` local function the suite's cases call. */
function incrementCounter(): FunctionImplementation {
  const declaration = Catalog.fromJson({
    catalogId: 'harness/increment',
    protocolVersion: '1.0',
    components: {},
    functions: {
      incrementCounter: {
        type: 'object',
        returnType: 'void',
        properties: {
          '@call': { const: 'incrementCounter' },
          args: {
            type: 'object',
            properties: { path: { type: 'string' }, targetPath: { type: 'string' }, step: {}, amount: {} },
          },
        },
        required: ['@call'],
      },
    },
  }).functions.get('incrementCounter') as FunctionApi;
  return createFunctionImplementation(declaration, ((
    args: { path?: string; targetPath?: string; step?: unknown; amount?: unknown },
    context: { dataModel: { get(p: string): unknown; set(p: string, v: unknown): void } },
  ) => {
    const path = args.path ?? args.targetPath ?? '/counter';
    const delta = typeof args.step === 'number' ? args.step : typeof args.amount === 'number' ? args.amount : 1;
    context.dataModel.set(path, Number(context.dataModel.get(path) ?? 0) + delta);
  }) as never);
}

/** A view for an inline test catalog's component: its string and number props as text. */
const extraComponentView: ViewComponent = ({ node, props }: ViewProps) => {
  const text = Object.entries(props)
    .map(([, v]) => (v instanceof ResolvedBinding ? v.value : v))
    .filter(v => typeof v === 'string' || typeof v === 'number')
    .join(' ');
  return h('Text', { testID: testIdOf(node) }, text);
};

function buildExtraCatalog(entry: ExtraCatalogEntry): RendererCatalog {
  return Catalog.fromJson({
    catalogId: entry.catalogId,
    protocolVersion: entry.protocolVersion ?? '1.0',
    components: entry.components ?? {},
    functions: entry.functions ?? {},
  }) as unknown as RendererCatalog;
}

export function createHarness(c: Record<string, unknown>): HarnessState {
  assert.equal(c.protocolVersion ?? '1.0', '1.0');
  for (const path of (c.catalogPaths as string[] | undefined) ?? []) {
    assert.equal(path, 'catalogs/basic/v1/catalog.json', `catalog path ${path}`);
  }
  const openedUrls: string[] = [];
  const extras = ((c.catalogs as ExtraCatalogEntry[] | undefined) ?? []).map(entry => ({ entry, catalog: buildExtraCatalog(entry) }));
  const catalogs: RendererCatalog[] = [
    createBasicCatalog({ openUrl: url => openedUrls.push(url), locale: 'en-US' }, [incrementCounter()]),
    ...extras.map(e => e.catalog),
  ];
  const views: Record<string, Record<string, ViewComponent>> = {};
  for (const { entry } of extras) {
    views[entry.catalogId] = Object.fromEntries(Object.keys(entry.components ?? {}).map(name => [name, extraComponentView]));
  }
  const strict = c.strictMode;
  const validationConfig =
    strict === true
      ? { allowOrphanComponents: false, allowDanglingReferences: false, allowMissingRoot: false, allowUnknownElements: false }
      : strict === false
        ? { allowOrphanComponents: true, allowDanglingReferences: true, allowMissingRoot: true, allowUnknownElements: true }
        : undefined;
  const outboundMessages: Record<string, unknown>[] = [];
  const state = {} as HarnessState;
  const outbound = new A2uiOutbound(message => {
    const copy = structuredClone(message) as Record<string, unknown>;
    outboundMessages.push(copy);
    const call = copy.callAgentFunction as { functionCallId?: unknown } | undefined;
    if (call && typeof call.functionCallId === 'string') state.lastCallId = call.functionCallId;
  });
  const processor = new MessageProcessor<ComponentApi>(catalogs, undefined, {
    version: '1.0',
    validationConfig,
    outboundListener: outbound.listener,
    unifiedOutbound: true,
    reportErrorsOnly: true,
  });
  outbound.attach(processor);
  Object.assign(state, {
    processor,
    outbound: outboundMessages,
    actions: [],
    errors: [],
    openedUrls,
    unmounted: false,
    views,
    customProps: new Set(
      extras.flatMap(({ entry }) =>
        Object.values(entry.components ?? {}).flatMap(def => Object.keys(def.properties ?? {}).filter(k => k !== 'component')),
      ),
    ),
    previousHosts: new Map(),
    previousNodes: new Map(),
  });
  (state as HarnessState & { outboundBridge: A2uiOutbound }).outboundBridge = outbound;
  processor.model.onSurfaceCreated.subscribe(surface => {
    state.surface = surface;
    surface.onAction.subscribe(action => {
      state.actions.push(structuredClone(action) as unknown as Record<string, unknown>);
    });
    surface.onError.subscribe(error => {
      state.errors.push({ code: error.code, message: error.message, surfaceId: error.surfaceId ?? surface.id });
    });
  });
  return state;
}

function bridge(state: HarnessState): A2uiOutbound {
  return (state as HarnessState & { outboundBridge: A2uiOutbound }).outboundBridge;
}

async function mountIfNeeded(state: HarnessState): Promise<void> {
  if (state.view || !state.surface) return;
  state.view = await mount(
    h(A2uiSurfaceView as never, {
      processor: state.processor,
      surfaceId: state.surface.id,
      primitives: TEST_PRIMITIVES,
      views: state.views,
      openUrl: (url: string) => state.openedUrls.push(url),
      onResolver: (r: NodeResolver | undefined) => {
        state.resolver = r;
      },
    }) as never,
  );
}

// ---------------------------------------------------------------------------
// Reading the rendered tree

function unwrap(value: unknown): unknown {
  return value instanceof ResolvedBinding ? value.value : value;
}

function asNode(value: unknown): ComponentNode | undefined {
  return value && typeof value === 'object' && 'componentId' in value && 'props' in value ? (value as ComponentNode) : undefined;
}

function hostOf(state: HarnessState, node: ComponentNode): ReactTestInstance | undefined {
  return state.unmounted ? undefined : state.view?.find(testIdOf(node));
}

/** The node's children as the view shows them: the active tab only, the modal content only when open. */
function viewChildren(state: HarnessState, node: ComponentNode): ComponentNode[] {
  const props = peekValue(node.props) as Record<string, unknown>;
  if (node.type === 'Tabs' && Array.isArray(props.tabs)) {
    return (props.tabs as { child?: unknown }[])
      .map(t => asNode(t.child))
      .filter((n): n is ComponentNode => !!n && !!hostOf(state, n));
  }
  if (node.type === 'Modal') {
    const trigger = asNode(props.trigger);
    const content = asNode(props.content);
    return [trigger, content && hostOf(state, content) ? content : undefined].filter((n): n is ComponentNode => !!n);
  }
  if (Array.isArray(props.children)) return props.children.map(asNode).filter((n): n is ComponentNode => !!n);
  const child = asNode(props.child);
  return child ? [child] : [];
}

export function rootNode(state: HarnessState): ComponentNode | undefined {
  return state.resolver && !state.resolver.disposed ? peekValue(state.resolver.rootNode) : undefined;
}

/** Nodes by view-tree path ("root", "root/children/0", ...). */
function nodesByPath(state: HarnessState): Map<string, ComponentNode> {
  const out = new Map<string, ComponentNode>();
  const walk = (node: ComponentNode, path: string, depth: number): void => {
    if (depth > 64) return;
    out.set(path, node);
    viewChildren(state, node).forEach((child, i) => walk(child, `${path}/children/${i}`, depth + 1));
  };
  const root = rootNode(state);
  if (root) walk(root, 'root', 0);
  return out;
}

export function findNode(state: HarnessState, componentId: string): ComponentNode | undefined {
  for (const node of nodesByPath(state).values()) if (node.componentId === componentId) return node;
  return undefined;
}

function assertViewTree(
  state: HarnessState,
  node: ComponentNode | undefined,
  expected: Record<string, unknown>,
  where: string,
  parentHost?: ReactTestInstance,
): void {
  assertKnownKeys(expected, new Set([...VIEW_TREE_KEYS, ...state.customProps]), where);
  assert.ok(node, `${where}: no node`);
  const props = peekValue(node.props) as Record<string, unknown>;
  // Rendered here: a host for this node inside its parent's host.
  const host = parentHost
    ? parentHost.findAll(i => i !== parentHost && i.props.testID === testIdOf(node))[0]
    : hostOf(state, node);
  for (const [key, want] of Object.entries(expected)) {
    const at = `${where}.${key}`;
    switch (key) {
      case 'id':
        assert.equal(node.componentId, want, at);
        break;
      case 'type':
        assert.equal(node.type, want, at);
        break;
      case 'state':
        assert.equal(node.state, want, at);
        break;
      case 'occupiesLayout':
        assert.equal(!!host, want, at);
        break;
      case 'text':
        assert.ok(host, `${at}: not rendered`);
        assert.equal(textOf(host), want, at);
        break;
      case 'isValid':
        assert.equal(validationOf(props).isValid, want, at);
        break;
      case 'validationErrors':
        assert.deepEqual(validationOf(props).errors, want, at);
        break;
      case 'hints': {
        const hints = validationOf(props).hints;
        assert.deepEqual(hints, want, at);
        for (const hint of hints) assert.ok(textOf(host).includes(hint), `${at}: hint '${hint}' not shown`);
        break;
      }
      case 'children': {
        const kids = viewChildren(state, node);
        const wantKids = want as Record<string, unknown>[];
        assert.equal(kids.length, wantKids.length, `${at}: ${kids.map(k => k.componentId).join(', ')}`);
        assert.ok(host, `${at}: parent not rendered`);
        // The rendered children appear in the declared order.
        const order = host.findAll(i => typeof i.props.testID === 'string').map(i => i.props.testID as string);
        const positions = kids.map(k => order.indexOf(testIdOf(k))).filter(p => p >= 0);
        assert.deepEqual(positions, [...positions].sort((a, b) => a - b), `${at}: rendered out of order`);
        wantKids.forEach((w, i) => assertViewTree(state, kids[i], w, `${at}[${i}]`, host));
        break;
      }
      default:
        assert.deepEqual(unwrap(props[key]), want, at);
    }
  }
}

// ---------------------------------------------------------------------------
// Accessibility

const LIVE: Record<string, string> = { polite: 'polite', assertive: 'assertive', none: 'off' };

/** The accessibility semantics a screen reader gets for a node. */
export function accessibilityFor(state: HarnessState, componentId: string): Record<string, unknown> {
  const node = findNode(state, componentId);
  assert.ok(node, `no node ${componentId}`);
  const root = hostOf(state, node);
  assert.ok(root, `${componentId} not rendered`);
  const control = state.view?.find(controlTestIdOf(node)) ?? root;
  const p = control.props as Record<string, unknown>;
  const role = (p.role as string | undefined) ?? (String(control.type) === 'TextInput' ? 'textbox' : undefined);
  const accessible = p.accessible === true || role !== undefined;
  const label = (p.accessibilityLabel as string | undefined) ?? (accessible && String(control.type) !== 'TextInput' ? textOf(control) || undefined : undefined);
  const live = (p.accessibilityLiveRegion ?? root.props.accessibilityLiveRegion) as string | undefined;
  return {
    label,
    description: p.accessibilityHint,
    live: live ? LIVE[live] : undefined,
    hidden: root.props.accessibilityElementsHidden === true && root.props.importantForAccessibility === 'no-hide-descendants',
    role,
    checked: (p.accessibilityState as { checked?: boolean } | undefined)?.checked,
  };
}

export function assertAccessibilityTree(state: HarnessState, expected: Record<string, Record<string, unknown>>, where: string): void {
  for (const [id, want] of Object.entries(expected)) {
    assertKnownKeys(want, A11Y_KEYS, `${where}.${id}`);
    const actual = accessibilityFor(state, id);
    for (const [key, value] of Object.entries(want)) {
      assert.deepEqual(actual[key], value, `${where}.${id}.${key}`);
    }
  }
}

// ---------------------------------------------------------------------------
// Subscriptions

interface Listened {
  listeners?: Set<unknown>;
}

/** Reactive listeners still held on the surface and its data model. */
export function countActiveSubscriptions(surface: SurfaceModel<ComponentApi>): number {
  const components = surface.componentsModel as unknown as { onCreated: Listened; onDeleted: Listened; values?: Iterable<{ onUpdated: Listened }> };
  let count = (components.onCreated.listeners?.size ?? 0) + (components.onDeleted.listeners?.size ?? 0);
  for (const component of components.values ?? []) count += component.onUpdated.listeners?.size ?? 0;
  const data = surface.dataModel as unknown as { subscriptions?: Set<unknown>; signals?: Map<string, { _targets?: unknown }> };
  for (const signal of data.signals?.values() ?? []) {
    if (signal._targets !== null && signal._targets !== undefined) count++;
  }
  count += data.subscriptions?.size ?? 0;
  return count;
}

// ---------------------------------------------------------------------------
// Steps

async function userInput(state: HarnessState, node: ComponentNode, input: unknown): Promise<void> {
  const view = state.view;
  assert.ok(view);
  const control = view.find(controlTestIdOf(node));
  switch (node.type) {
    case 'TextField':
    case 'DateTimeInput':
      await fire(control, 'onChangeText', String(input));
      return;
    case 'Slider':
      await fire(control, 'onValueChange', input);
      return;
    case 'CheckBox':
      if (control?.props.accessibilityState?.checked !== input) await press(control);
      return;
    case 'ChoicePicker': {
      const want = (Array.isArray(input) ? input : [input]).map(String);
      const prefix = `${testIdOf(node)}:option:`;
      const values = view
        .findAll(i => typeof i.props.testID === 'string' && i.props.testID.startsWith(prefix))
        .map(i => String(i.props.testID).slice(prefix.length));
      for (const value of values) {
        // Re-read each option: every press re-renders the picker.
        const option = view.find(prefix + value);
        const on = option?.props.accessibilityState?.checked === true;
        const exclusive = option?.props.role === 'radio';
        if (exclusive ? want.includes(value) && !on : on !== want.includes(value)) await press(option);
      }
      return;
    }
    case 'Tabs':
      await press(view.find(`${testIdOf(node)}:tab:${Number(input)}`));
      return;
    default:
      throw new Error(`user_input on ${node.type} is not supported by the harness`);
  }
}

export async function runStep(state: HarnessState, step: Record<string, unknown>, where: string): Promise<void> {
  assertKnownKeys(step, STEP_KEYS, where);
  state.actions.length = 0;
  state.errors.length = 0;
  state.outbound.length = 0;
  const op = (step.op as string | undefined) ?? 'process_messages';
  if (step.messages) {
    const messages = substituteRefs(step.messages, state.lastCallId);
    await act(async () => {
      bridge(state).process(state.processor, messages);
    });
    await mountIfNeeded(state);
    await flush();
  }
  const target = typeof step.targetNode === 'string' ? findNode(state, step.targetNode) : undefined;
  if (typeof step.targetNode === 'string') assert.ok(target, `${where}: no node ${step.targetNode}`);
  switch (op) {
    case 'process_messages':
      break;
    case 'user_input':
      await userInput(state, target as ComponentNode, step.inputValue);
      break;
    case 'user_gesture': {
      assert.notEqual(step.userActivation, false, `${where}: a gesture is a user activation`);
      await press(hostOf(state, target as ComponentNode));
      break;
    }
    case 'programmatic_invoke':
      await act(async () => {
        await invokeNodeAction(target as ComponentNode, 'action', { userActivation: step.userActivation === true });
      });
      await flush();
      break;
    case 'unmount_surface':
      await state.view?.unmount();
      state.unmounted = true;
      break;
    default:
      throw new Error(`${where}: unknown op ${op}`);
  }
  await checkStep(state, step, where);
}

async function checkStep(state: HarnessState, step: Record<string, unknown>, where: string): Promise<void> {
  const nodes = state.unmounted ? new Map<string, ComponentNode>() : nodesByPath(state);
  const hosts = new Map<string, HostHandle>();
  const allHosts = state.unmounted ? new Map<string, HostHandle>() : (state.view?.hosts() ?? new Map<string, HostHandle>());
  for (const [path, node] of nodes) {
    const handle = allHosts.get(testIdOf(node));
    if (handle) hosts.set(path, handle);
  }
  if (step.expectViewTree) {
    assertViewTree(state, rootNode(state), step.expectViewTree as Record<string, unknown>, `${where}.expectViewTree`);
  }
  if (step.expectAccessibilityTree) {
    assertAccessibilityTree(state, step.expectAccessibilityTree as Record<string, Record<string, unknown>>, `${where}.expectAccessibilityTree`);
  }
  for (const path of (step.expectSameViewIdentity as string[] | undefined) ?? []) {
    assert.ok(hosts.get(path), `${where}: ${path} not rendered`);
    assert.equal(hosts.get(path), state.previousHosts.get(path), `${where}: ${path} was remounted`);
  }
  for (const path of (step.expectNewViewIdentity as string[] | undefined) ?? []) {
    assert.ok(hosts.get(path), `${where}: ${path} not rendered`);
    assert.ok(state.previousHosts.get(path), `${where}: ${path} was not rendered before`);
    assert.notEqual(hosts.get(path), state.previousHosts.get(path), `${where}: ${path} kept its old view`);
  }
  for (const id of (step.expectDisposedNodes as string[] | undefined) ?? []) {
    const before = [...state.previousNodes.values()].filter(n => n.componentId === id);
    assert.ok(before.length > 0, `${where}: ${id} was not mounted before`);
    for (const node of before) {
      assert.equal(node.disposed, true, `${where}: ${id} not disposed`);
      assert.equal(state.view?.find(testIdOf(node)), undefined, `${where}: ${id} still mounted`);
    }
  }
  if (step.expectSurfaceRemoved !== undefined) {
    const id = state.surface?.id ?? '';
    assert.equal(state.processor.getSurface(id) === undefined, step.expectSurfaceRemoved, `${where}.expectSurfaceRemoved`);
    if (step.expectSurfaceRemoved) assert.equal(state.view?.renderer.toJSON() ?? null, null, `${where}: view still mounted`);
  }
  if (step.expectDataModel !== undefined) {
    assert.deepEqual(state.surface?.dataModel.get('/'), step.expectDataModel, `${where}.expectDataModel`);
  }
  if (step.expectActions !== undefined) {
    const want = step.expectActions as Record<string, unknown>[];
    assert.equal(state.actions.length, want.length, `${where}.expectActions: ${JSON.stringify(state.actions)}`);
    want.forEach((w, i) => {
      for (const [k, v] of Object.entries(w)) assert.deepEqual(state.actions[i][k], v, `${where}.expectActions[${i}].${k}`);
    });
  }
  if (step.expectErrors !== undefined) {
    const want = step.expectErrors as Record<string, unknown>[];
    assert.equal(state.errors.length, want.length, `${where}.expectErrors: ${JSON.stringify(state.errors)}`);
    want.forEach((w, i) => {
      assertKnownKeys(w, new Set(['code', 'surfaceId', 'message', 'path']), `${where}.expectErrors[${i}]`);
      for (const [k, v] of Object.entries(w)) {
        if (k === 'message') assert.ok(String(state.errors[i].message).includes(String(v)), `${where}.expectErrors[${i}].message`);
        else assert.deepEqual(state.errors[i][k], v, `${where}.expectErrors[${i}].${k}`);
      }
    });
  }
  if (step.expectThemeAbsent) {
    const theme = state.surface?.theme as Record<string, unknown> | undefined;
    assert.ok(!theme || Object.keys(theme).length === 0, `${where}: theme ${JSON.stringify(theme)}`);
  }
  if (step.expectActiveSubscriptions !== undefined) {
    assert.ok(state.surface);
    assert.equal(countActiveSubscriptions(state.surface), step.expectActiveSubscriptions, `${where}.expectActiveSubscriptions`);
  }
  for (const [i, message] of state.outbound.entries()) {
    assert.equal(validateAgainst('renderer_to_agent.json', message), undefined, `${where}: outbound[${i}] ${JSON.stringify(message)}`);
  }
  if (step.expectOutbound !== undefined) {
    assertMatches(state.outbound, step.expectOutbound, `${where}.expectOutbound`);
  }
  state.previousHosts = hosts;
  state.previousNodes = nodes;
}

export async function disposeHarness(state: HarnessState): Promise<void> {
  if (state.view && !state.unmounted) await state.view.unmount();
  bridge(state).dispose();
  state.processor.dispose();
}

export { BASIC_CATALOG_ID };
