// Shared pieces of the React Native view layer: the render context every
// view reads, signal hooks, binding helpers and accessibility props.

import { createContext, createElement, useCallback, useContext, useSyncExternalStore } from 'react';
import type { Component, Key, ReactElement, ReactNode } from 'react';
import { effect, getValue, isWritable, peekValue, ResolvedBinding } from '@a2ui/web_core';
import type { ComponentNode, Signal, WritableBinding } from '@a2ui/web_core';
import type { HumanOnlyGate } from '../core/human-only.ts';
import type { NativePrimitives } from './primitives.ts';

/**
 * `createElement` for the views. A view returns `unknown` (a node, an array of
 * them, or null), so children are taken as any rendered value. A function
 * component's props are checked against it; a host primitive (React Native's
 * or the test host's, injected and cast) takes open props.
 */
export function h<P>(type: (props: P) => unknown, props?: (P & { key?: Key }) | null, ...children: unknown[]): ReactElement;
export function h<P>(type: new (props: P) => Component<P, unknown>, props?: (Omit<P, 'children'> & { key?: Key }) | null, ...children: unknown[]): ReactElement;
export function h(type: string, props?: Record<string, unknown> | null, ...children: unknown[]): ReactElement;
export function h(type: unknown, props?: unknown, ...children: unknown[]): ReactElement {
  return createElement(type as never, props as never, ...(children as ReactNode[]));
}

/** Props every component view receives. */
export interface ViewProps {
  node: ComponentNode;
  /** The node's current resolved props (bindings are ResolvedBinding). */
  props: Record<string, unknown>;
}

export type ViewComponent = (props: ViewProps) => unknown;

/** Views by catalog ID, then component type. */
export type ViewRegistry = ReadonlyMap<string, ReadonlyMap<string, ViewComponent>>;

export interface RenderKit {
  primitives: NativePrimitives;
  registry: ViewRegistry;
  /** Runs human-only actions; absent where human-only cards cannot act. */
  humanOnly?: HumanOnlyGate;
  /** Opens a media URL a person tapped (React Native: Linking.openURL). */
  openUrl?: (url: string) => void;
}

export const RenderKitContext = createContext<RenderKit | null>(null);

/**
 * True while the app reaches the PC over the remote link (remote-link.md,
 * "Security requirements", "Away from the printer"): every bed-clear
 * confirmation then says [AWAY_BED_CLEAR_TEXT] above its tick.
 */
export const AwayFromHomeContext = createContext(false);

export const AWAY_BED_CLEAR_TEXT = "You're not at home. Confirm only if you know the bed is clear, for example from the camera.";

export function useKit(): RenderKit {
  const kit = useContext(RenderKitContext);
  if (!kit) throw new Error('A2UI views must render inside A2uiSurfaceView.');
  return kit;
}

/** Subscribes a component to a web_core signal. */
export function useSignal<T>(signal: Signal<T>): T {
  const subscribe = useCallback(
    (onChange: () => void) => {
      let first = true;
      return effect(() => {
        getValue(signal);
        if (first) {
          first = false;
          return;
        }
        onChange();
      });
    },
    [signal],
  );
  const read = useCallback(() => peekValue(signal), [signal]);
  return useSyncExternalStore(subscribe, read, read);
}

/** The plain value of a prop that may be a binding. */
export function unwrap<T = unknown>(value: unknown): T {
  return (value instanceof ResolvedBinding ? value.value : value) as T;
}

export function asString(value: unknown): string | undefined {
  const v = unwrap(value);
  if (v === undefined || v === null) return undefined;
  return typeof v === 'string' ? v : typeof v === 'object' ? JSON.stringify(v) : String(v);
}

export function asNumber(value: unknown): number | undefined {
  const v = unwrap(value);
  return typeof v === 'number' && Number.isFinite(v) ? v : undefined;
}

export function writable<T>(value: unknown): WritableBinding<T> | undefined {
  return value instanceof ResolvedBinding && isWritable(value) ? (value as WritableBinding<T>) : undefined;
}

/** A child node held in a prop, if any. */
export function asNode(value: unknown): ComponentNode | undefined {
  return value && typeof value === 'object' && 'componentId' in value && 'props' in value
    ? (value as ComponentNode)
    : undefined;
}

export function asNodes(value: unknown): ComponentNode[] {
  return Array.isArray(value) ? value.map(asNode).filter((n): n is ComponentNode => !!n) : [];
}

/** The test ID of a node's root host element: unique per node instance. */
export function testIdOf(node: ComponentNode): string {
  return `a2ui:${node.instanceId}`;
}

export type LiveSetting = 'polite' | 'assertive' | 'off';

export interface Accessibility {
  label?: string;
  description?: string;
  live?: LiveSetting;
  hidden?: boolean;
}

/** The node's resolved `accessibility` attributes. */
export function accessibilityOf(props: Record<string, unknown>): Accessibility {
  const raw = (props.accessibility ?? props['@accessibility']) as Record<string, unknown> | undefined;
  if (!raw || typeof raw !== 'object') return {};
  const live = asString(raw.live);
  const hidden = unwrap(raw.hidden);
  return {
    label: asString(raw.label),
    description: asString(raw.description),
    live: live === 'polite' || live === 'assertive' || live === 'off' ? live : undefined,
    hidden: hidden === true,
  };
}

export interface HostOptions {
  role?: string;
  /** Label used when no explicit accessibility label is set. */
  label?: string;
  state?: Record<string, boolean | undefined>;
  style?: Record<string, unknown>;
  /** True when this host element is focusable on its own. */
  accessible?: boolean;
}

const LIVE_REGION: Record<LiveSetting, string> = { polite: 'polite', assertive: 'assertive', off: 'none' };

function semantics(props: Record<string, unknown>, options: HostOptions, out: Record<string, unknown>): void {
  const a11y = accessibilityOf(props);
  if (options.accessible !== undefined) out.accessible = options.accessible;
  if (options.role) out.role = options.role;
  const label = a11y.label ?? options.label;
  if (label !== undefined) out.accessibilityLabel = label;
  if (a11y.description !== undefined) out.accessibilityHint = a11y.description;
  if (a11y.live) out.accessibilityLiveRegion = LIVE_REGION[a11y.live];
  if (options.state) out.accessibilityState = options.state;
}

/** Test ID, layout weight and the `hidden` setting of a node's root host element. */
export function layoutProps(node: ComponentNode, props: Record<string, unknown>, style?: Record<string, unknown>): Record<string, unknown> {
  const out: Record<string, unknown> = { testID: testIdOf(node) };
  const weight = asNumber(props.weight);
  const merged = { ...(style ?? {}), ...(weight !== undefined ? { flex: weight } : {}) };
  if (Object.keys(merged).length > 0) out.style = merged;
  if (accessibilityOf(props).hidden) {
    out.accessibilityElementsHidden = true;
    out.importantForAccessibility = 'no-hide-descendants';
  }
  return out;
}

/** Props for a node's root host element when it is also the accessible element. */
export function hostProps(node: ComponentNode, props: Record<string, unknown>, options: HostOptions = {}): Record<string, unknown> {
  const out = layoutProps(node, props, options.style);
  semantics(props, options, out);
  return out;
}

/** The test ID of an input view's control (the accessible element inside it). */
export function controlTestIdOf(node: ComponentNode): string {
  return `${testIdOf(node)}:control`;
}

/** Props for the control inside an input view: the node's accessible element. */
export function controlProps(node: ComponentNode, props: Record<string, unknown>, options: HostOptions = {}): Record<string, unknown> {
  const out: Record<string, unknown> = { testID: controlTestIdOf(node) };
  if (options.style) out.style = options.style;
  semantics(props, options, out);
  return out;
}

/** Validation state of a node with `checks`. */
export function validationOf(props: Record<string, unknown>): { isValid: boolean; errors: string[]; hints: string[] } {
  const results = Array.isArray(props.validationResults)
    ? (props.validationResults as { valid?: boolean; message?: string; severity?: string }[])
    : [];
  const errors = Array.isArray(props.validationErrors) ? (props.validationErrors as string[]) : [];
  const hints = results
    .filter(r => r.valid === false && r.severity !== undefined && r.severity !== 'error' && typeof r.message === 'string')
    .map(r => r.message as string);
  return { isValid: props.isValid !== false, errors, hints };
}
