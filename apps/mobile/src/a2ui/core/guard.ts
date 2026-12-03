// Checks every agent message before the A2UI processor applies it. These
// rules are Refab's, on top of A2UI's own validation:
//
// 1. No message may reference a human-only function (approveJob, cancelJob,
//    ...), anywhere: not as a component action, a binding, a check or a
//    callRendererFunction. The catalog already refuses agent calls and
//    passive use of them, and their catalog implementations never run; this
//    rejects the message outright so no agent-authored button can even
//    pretend to be one.
// 2. Human-only components, and the agent cards that take IDs only
//    (DesignPreview), carry only their ID properties: no accessibility
//    label, metadata, checks or display values, so an agent cannot dress one
//    up or relabel it for a screen reader. Their IDs are plain strings, not
//    data bindings.
// 3. A SettingsCard names its printer, except a proposal (ADR-0037), which
//    names its proposal and, for a printer's layer, the printer, and the
//    Assistant's section (ADR-0038), which names nothing; only a proposal
//    takes a proposal ID.
//
// A message that breaks a rule is not applied at all.

import { HUMAN_ONLY_COMPONENTS, HUMAN_ONLY_FUNCTIONS, ID_ONLY_AGENT_COMPONENTS } from '../catalogs/refab-catalog.ts';

export interface GuardViolation {
  code: 'HUMAN_ONLY_FUNCTION_REFERENCE' | 'HUMAN_ONLY_COMPONENT_PROPERTIES';
  /** JSON Pointer into the message body (the object under the message key). */
  path: string;
  message: string;
}

const COMPONENT_IDENTITY_KEYS = new Set(['id', 'component', '@catalogId', 'catalogId']);
const MAX_DEPTH = 64;

function pointer(parts: readonly (string | number)[]): string {
  return parts.length === 0 ? '' : `/${parts.map(p => String(p).replace(/~/g, '~0').replace(/\//g, '~1')).join('/')}`;
}

function scanCalls(value: unknown, path: (string | number)[], out: GuardViolation[], depth: number): void {
  if (depth > MAX_DEPTH || value === null || typeof value !== 'object') return;
  if (Array.isArray(value)) {
    value.forEach((item, i) => scanCalls(item, [...path, i], out, depth + 1));
    return;
  }
  const obj = value as Record<string, unknown>;
  for (const key of ['@call', 'call']) {
    const name = obj[key];
    if (typeof name === 'string' && HUMAN_ONLY_FUNCTIONS.has(name)) {
      out.push({
        code: 'HUMAN_ONLY_FUNCTION_REFERENCE',
        path: pointer([...path, key]),
        message: `'${name}' is a human-only function; agents cannot reference it.`,
      });
    }
  }
  for (const [key, child] of Object.entries(obj)) {
    // A formatString template could name a function inside `${...}`.
    if (typeof child === 'string') {
      for (const fn of HUMAN_ONLY_FUNCTIONS) {
        if (child.includes('${') && new RegExp(`\\b${fn}\\s*\\(`).test(child)) {
          out.push({
            code: 'HUMAN_ONLY_FUNCTION_REFERENCE',
            path: pointer([...path, key]),
            message: `'${fn}' is a human-only function; agents cannot reference it.`,
          });
        }
      }
    } else {
      scanCalls(child, [...path, key], out, depth + 1);
    }
  }
}

/** Rule 3: the IDs each SettingsCard section needs. */
function checkSettingsCard(c: Record<string, unknown>, at: (string | number)[], out: GuardViolation[]): void {
  const proposal = c.section === 'proposal';
  const need = (key: string, wanted: boolean, why: string): void => {
    if ((key in c) !== wanted) {
      out.push({ code: 'HUMAN_ONLY_COMPONENT_PROPERTIES', path: pointer([...at, key]), message: `SettingsCard: ${why}` });
    }
  };
  if (proposal) need('proposalId', true, 'a proposal needs its proposalId.');
  else if (c.section === 'assistant') {
    need('printerId', false, "the Assistant's section takes no printerId.");
    need('proposalId', false, "only a proposal takes a proposalId.");
  } else {
    need('printerId', true, 'this section needs its printerId.');
    need('proposalId', false, "only a proposal takes a proposalId.");
  }
}

function checkComponents(components: unknown, path: (string | number)[], out: GuardViolation[]): void {
  if (!Array.isArray(components)) return;
  components.forEach((component, i) => {
    if (component === null || typeof component !== 'object') return;
    const c = component as Record<string, unknown>;
    const type = c.component;
    if (typeof type !== 'string') return;
    const idProps = HUMAN_ONLY_COMPONENTS.get(type) ?? ID_ONLY_AGENT_COMPONENTS.get(type);
    if (!idProps) return;
    const kind = HUMAN_ONLY_COMPONENTS.has(type) ? 'Human-only component' : 'Component';
    if (type === 'SettingsCard') checkSettingsCard(c, [...path, i], out);
    for (const [key, value] of Object.entries(c)) {
      const here = pointer([...path, i, key]);
      if (COMPONENT_IDENTITY_KEYS.has(key)) continue;
      if (!idProps.includes(key)) {
        out.push({
          code: 'HUMAN_ONLY_COMPONENT_PROPERTIES',
          path: here,
          message: `${kind} '${type}' takes only ${idProps.length ? idProps.join(', ') : 'no properties'}; '${key}' is not allowed.`,
        });
      } else if (typeof value !== 'string') {
        out.push({
          code: 'HUMAN_ONLY_COMPONENT_PROPERTIES',
          path: here,
          message: `${kind} '${type}' needs '${key}' as a plain string ID.`,
        });
      }
    }
  });
}

/** Returns the reasons to reject an agent message; empty means it may be applied. */
export function checkAgentMessage(message: unknown): GuardViolation[] {
  const out: GuardViolation[] = [];
  if (message === null || typeof message !== 'object' || Array.isArray(message)) return out;
  const envelope = message as Record<string, unknown>;
  for (const [kind, body] of Object.entries(envelope)) {
    if (kind === 'version') continue;
    scanCalls(body, [], out, 0);
    if ((kind === 'createSurface' || kind === 'updateComponents') && body && typeof body === 'object') {
      checkComponents((body as Record<string, unknown>).components, ['components'], out);
    }
  }
  return out;
}

/** True when a value (an action, a binding) names a human-only function anywhere. */
export function referencesHumanOnlyFunction(value: unknown): boolean {
  const out: GuardViolation[] = [];
  scanCalls({ value }, [], out, 0);
  return out.length > 0;
}
