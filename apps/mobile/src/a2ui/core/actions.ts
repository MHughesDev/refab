// Runs a component's action (a Button's `action`, ...) the two ways A2UI
// distinguishes:
//
// - From a user gesture (a tap): the bound action closure, which resolves
//   the action with user activation, so `requiresUserActivation` functions
//   may run.
// - Programmatically (anything that is not a tap): the raw action is
//   resolved with `userActivation: false`, so a function that needs a user
//   gesture fails with EXPRESSION_ERROR on the surface. web_core cannot tell
//   the two apart by itself outside a browser: it reads
//   `navigator.userActivation`, which React Native does not have.
//
// Either way, an action that names a human-only function never runs: those
// run only from their own cards, through HumanOnlyGate (human-only.ts).

import { peekValue } from '@a2ui/web_core';
import type { ComponentNode } from '@a2ui/web_core';
import { referencesHumanOnlyFunction } from './guard.ts';

export interface InvokeOptions {
  /** True only when a person's tap on this component triggered the call. */
  userActivation: boolean;
}

function isThenable(value: unknown): value is PromiseLike<unknown> {
  return !!value && typeof (value as { then?: unknown }).then === 'function';
}

function isFunctionCallAction(raw: Record<string, unknown>): boolean {
  return (!!raw.functionCall && typeof raw.functionCall === 'object') || 'call' in raw || '@call' in raw;
}

/** Runs the action held in property `prop` of a resolved node. */
export async function invokeNodeAction(node: ComponentNode, prop: string, options: InvokeOptions): Promise<void> {
  if (node.disposed || node.state !== 'resolved' || !node.context) return;
  const context = node.context;
  const raw = context.componentModel.properties[prop] as unknown;
  if (raw === undefined || raw === null || typeof raw !== 'object') return;
  if (referencesHumanOnlyFunction(raw)) {
    // The session's guard rejects such messages before they are applied and
    // the catalog's implementations refuse to run; this is the last line.
    const surface = context.dataContext.surface;
    surface?.dispatchError({
      code: 'EXPRESSION_ERROR',
      surfaceId: surface.id,
      message: `Component '${node.componentId}' names a human-only function in '${prop}'; it was not run.`,
    });
    return;
  }
  if (options.userActivation) {
    const bound = (peekValue(node.props) as Record<string, unknown>)[prop];
    if (typeof bound === 'function') {
      await (bound as () => unknown)();
    }
    return;
  }
  const action = raw as Record<string, unknown>;
  let resolved: unknown = context.dataContext.resolveAction(action as never, { userActivation: false });
  if (isFunctionCallAction(action)) {
    if (isThenable(resolved)) {
      try {
        await resolved;
      } catch {
        // Already reported on the surface as EXPRESSION_ERROR.
      }
    }
    return;
  }
  if (isThenable(resolved)) resolved = await resolved;
  if (resolved === undefined) return;
  await context.dispatchAction(resolved as Record<string, unknown>);
}
