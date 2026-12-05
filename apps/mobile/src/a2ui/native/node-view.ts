// One node of a surface as React Native views.

import { Component, useEffect } from 'react';
import type { ReactNode } from 'react';
import type { ComponentNode } from '@a2ui/web_core';
import { h, useKit, useSignal } from './kit.ts';

/** The catalog a node's component comes from. */
export function catalogIdOf(node: ComponentNode): string | undefined {
  return node.context?.componentModel.catalog?.id;
}

/** Renders one node, and nothing for placeholders and unknown types. */
export function NodeView({ node }: { node: ComponentNode }): unknown {
  const kit = useKit();
  const props = useSignal(node.props) as Record<string, unknown>;
  if (node.state !== 'resolved' || node.disposed) return null;
  const catalogId = catalogIdOf(node);
  const view = catalogId ? kit.registry.get(catalogId)?.get(node.type) : undefined;
  if (!view) return h(MissingView, { node, catalogId });
  return h(ViewErrorBoundary, { node }, h(view as never, { node, props }));
}

/** Renders the node for a child prop (one node). */
export function renderChild(node: ComponentNode | undefined): unknown {
  return node ? h(NodeView, { key: node.instanceId, node }) : null;
}

/** A type in a registered catalog with no view: draw nothing and tell the agent once. */
function MissingView({ node, catalogId }: { node: ComponentNode; catalogId: string | undefined }): unknown {
  useEffect(() => {
    const surface = node.context?.dataContext.surface;
    surface?.dispatchError({
      code: 'UNKNOWN_COMPONENT_TYPE',
      surfaceId: surface.id,
      message: `This app cannot show component '${node.type}' of catalog '${catalogId ?? '?'}'.`,
    });
  }, [node]);
  return null;
}

interface BoundaryProps {
  node: ComponentNode;
  children?: unknown;
}

/** Keeps one broken view from taking the chat down; reports it to the agent. */
class ViewErrorBoundary extends Component<BoundaryProps, { failed: boolean }> {
  constructor(props: BoundaryProps) {
    super(props);
    this.state = { failed: false };
  }

  static getDerivedStateFromError(): { failed: boolean } {
    return { failed: true };
  }

  componentDidCatch(error: unknown): void {
    const surface = this.props.node.context?.dataContext.surface;
    surface?.dispatchError({
      code: 'RENDER_ERROR',
      surfaceId: surface.id,
      message: `Component '${this.props.node.componentId}' could not be shown: ${error instanceof Error ? error.message : String(error)}`,
    });
  }

  render(): ReactNode {
    return this.state.failed ? null : (this.props.children as ReactNode);
  }
}
