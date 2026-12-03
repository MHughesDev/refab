// Renders A2UI surfaces under Node with react-test-renderer, using string
// host types in place of React Native's components.

import { act, createElement } from 'react';
import type { ReactElement } from 'react';
import TestRenderer from 'react-test-renderer';
import type { ReactTestInstance, ReactTestRenderer } from 'react-test-renderer';
import type { NativePrimitives } from '../../native/primitives.ts';

const env = globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean; IS_REACT_NATIVE_TEST_ENVIRONMENT?: boolean };
env.IS_REACT_ACT_ENVIRONMENT = true;
// What React Native's Jest preset sets; react-test-renderer stays the
// supported way to test React Native components there.
env.IS_REACT_NATIVE_TEST_ENVIRONMENT = true;

export const TEST_PRIMITIVES: NativePrimitives = {
  View: 'View',
  Text: 'Text',
  Pressable: 'Pressable',
  TextInput: 'TextInput',
  Image: 'Image',
  ScrollView: 'ScrollView',
  Modal: 'Modal',
  Slider: 'Slider',
};

/**
 * The renderer's own object for a mounted host element. React keeps it for
 * as long as the native view lives, so the same object across renders means
 * the view was updated in place, not remounted.
 */
export type HostHandle = object;

export interface Mounted {
  renderer: ReactTestRenderer;
  /** Host mocks by test ID, as mounted now (identity = same mounted host). */
  hosts(): Map<string, HostHandle>;
  find(testId: string): ReactTestInstance | undefined;
  findAll(predicate: (i: ReactTestInstance) => boolean): ReactTestInstance[];
  unmount(): Promise<void>;
}

/**
 * A failed assertion that prints a test instance would walk the whole React
 * tree through its parent links (gigabytes, until the test is killed): each
 * instance prints as its type and testID instead.
 */
function shortPrint(r: ReactTestRenderer): void {
  const proto = Object.getPrototypeOf(r.root) as Record<symbol, unknown>;
  const key = Symbol.for('nodejs.util.inspect.custom');
  if (proto[key]) return;
  proto[key] = function (this: ReactTestInstance): string {
    const type = typeof this.type === 'string' ? this.type : 'Component';
    const id = (this.props as { testID?: unknown } | undefined)?.testID;
    return id === undefined ? `<${type}>` : `<${type} testID=${JSON.stringify(id)}>`;
  };
}

export async function mount(element: ReactElement): Promise<Mounted> {
  let renderer: ReactTestRenderer | undefined;
  await act(async () => {
    renderer = TestRenderer.create(element, {
      createNodeMock: () => ({}),
    });
  });
  const r = renderer as ReactTestRenderer;
  shortPrint(r);
  const findAll = (predicate: (i: ReactTestInstance) => boolean): ReactTestInstance[] => {
    try {
      return r.root.findAll(i => typeof i.type === 'string' && predicate(i));
    } catch {
      return [];
    }
  };
  return {
    renderer: r,
    hosts: () => {
      const out = new Map<string, HostHandle>();
      for (const host of findAll(i => typeof i.props.testID === 'string')) {
        // react-test-renderer has no public handle for a host element's
        // identity: its fiber's stateNode is the mounted instance.
        const fiber = (host as unknown as { _fiber?: { stateNode?: object } })._fiber;
        if (fiber?.stateNode) out.set(host.props.testID as string, fiber.stateNode);
      }
      return out;
    },
    find: testId => findAll(i => i.props.testID === testId)[0],
    findAll,
    unmount: async () => {
      await act(async () => r.unmount());
    },
  };
}

/** Lets effects, promises and timers queued by a step run. */
export async function flush(): Promise<void> {
  for (let i = 0; i < 4; i++) {
    await act(async () => {
      await new Promise(resolve => setImmediate(resolve));
    });
  }
}

/** A tap on a host Pressable, with a press event like React Native's. */
export async function press(instance: ReactTestInstance | undefined): Promise<void> {
  if (!instance) throw new Error('Nothing to press');
  const onPress = instance.props.onPress as ((e: unknown) => void) | undefined;
  if (typeof onPress !== 'function') throw new Error(`Host ${String(instance.type)} has no onPress`);
  await act(async () => {
    onPress({ nativeEvent: { pageX: 1, pageY: 1, timestamp: Date.now() } });
  });
  await flush();
}

/** Calls a host prop handler (onChangeText, onValueChange, ...) inside act. */
export async function fire(instance: ReactTestInstance | undefined, handler: string, value: unknown): Promise<void> {
  if (!instance) throw new Error(`Nothing to fire ${handler} on`);
  const fn = instance.props[handler] as ((v: unknown) => void) | undefined;
  if (typeof fn !== 'function') throw new Error(`Host ${String(instance.type)} has no ${handler}`);
  await act(async () => {
    fn(value);
  });
  await flush();
}

/** All text rendered under a host instance. */
export function textOf(instance: ReactTestInstance | undefined): string {
  if (!instance) return '';
  const parts: string[] = [];
  const walk = (node: ReactTestInstance | string): void => {
    if (typeof node === 'string') {
      parts.push(node);
      return;
    }
    for (const child of node.children) walk(child as ReactTestInstance | string);
  };
  walk(instance);
  return parts.join('');
}

export { createElement };
