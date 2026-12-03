// Mounts one A2UI surface as React Native views.
//
// A2uiSurfaceView follows the surface in the processor: it renders while the
// surface exists and unmounts when the agent deletes it. A NodeResolver
// (web_core) turns the surface's components into a tree of ComponentNodes;
// each NodeView subscribes to its node's props and renders the view the
// registry holds for the node's catalog and type. Nodes that are pending,
// of an unknown type or cyclic render nothing (web_core reports the latter
// two to the agent), so only components from the registered catalogs ever
// draw.

import { useCallback, useEffect, useMemo, useState, useSyncExternalStore } from 'react';
import { NodeResolver } from '@a2ui/web_core';
import type { ComponentApi, MessageProcessor, SurfaceModel } from '@a2ui/web_core';
import type { HumanOnlyGate } from '../core/human-only.ts';
import { h, RenderKitContext, useSignal } from './kit.ts';
import { NodeView } from './node-view.ts';
import type { RenderKit, ViewComponent, ViewRegistry } from './kit.ts';
import type { NativePrimitives } from './primitives.ts';
import { basicViews } from './basic-views.ts';
import { refabViews } from './refab-views.ts';
import { designViews } from './design-views.ts';
import { projectViews } from './project-views.ts';
import { BASIC_CATALOG_ID, REFAB_CATALOG_ID } from '../core/catalogs.ts';

/** View overrides: catalog ID, then component type, then the view. */
export type ViewOverrides = Readonly<Record<string, Readonly<Record<string, ViewComponent>>>>;

export interface A2uiSurfaceViewProps {
  processor: MessageProcessor<ComponentApi>;
  surfaceId: string;
  primitives: NativePrimitives;
  /** Replaces or adds views, e.g. the app's own human-only card designs. */
  views?: ViewOverrides;
  /** Runs the human-only cards' actions (RefabA2uiSession.humanOnly). */
  humanOnly?: HumanOnlyGate;
  /** Opens a media URL a person tapped. */
  openUrl?: (url: string) => void;
  /** Called with the surface's NodeResolver when it is created and with undefined when disposed. */
  onResolver?: (resolver: NodeResolver | undefined) => void;
}

export function buildRegistry(overrides: ViewOverrides = {}): ViewRegistry {
  const registry = new Map<string, Map<string, ViewComponent>>([
    [BASIC_CATALOG_ID, new Map(Object.entries(basicViews))],
    [REFAB_CATALOG_ID, new Map(Object.entries({ ...refabViews, ...designViews, ...projectViews }))],
  ]);
  for (const [catalogId, views] of Object.entries(overrides)) {
    const forCatalog = registry.get(catalogId) ?? new Map<string, ViewComponent>();
    for (const [type, view] of Object.entries(views)) forCatalog.set(type, view);
    registry.set(catalogId, forCatalog);
  }
  return registry;
}

function useSurface(processor: MessageProcessor<ComponentApi>, surfaceId: string): SurfaceModel<ComponentApi> | undefined {
  const subscribe = useCallback(
    (onChange: () => void) => {
      const created = processor.onSurfaceCreated(onChange);
      const deleted = processor.onSurfaceDeleted(onChange);
      return () => {
        created.unsubscribe();
        deleted.unsubscribe();
      };
    },
    [processor],
  );
  const read = useCallback(() => processor.getSurface(surfaceId), [processor, surfaceId]);
  return useSyncExternalStore(subscribe, read, read);
}

export function A2uiSurfaceView(props: A2uiSurfaceViewProps): unknown {
  const { processor, surfaceId, primitives, views, humanOnly, openUrl, onResolver } = props;
  const surface = useSurface(processor, surfaceId);
  const registry = useMemo(() => buildRegistry(views), [views]);
  const kit = useMemo<RenderKit>(
    () => ({ primitives, registry, humanOnly, openUrl }),
    [primitives, registry, humanOnly, openUrl],
  );
  if (!surface) return null;
  return h(RenderKitContext.Provider, { value: kit }, h(SurfaceBody, { key: surface.id, surface, onResolver }));
}

function SurfaceBody({
  surface,
  onResolver,
}: {
  surface: SurfaceModel<ComponentApi>;
  onResolver?: (resolver: NodeResolver | undefined) => void;
}): unknown {
  const [resolver, setResolver] = useState<NodeResolver | undefined>(undefined);
  useEffect(() => {
    const created = new NodeResolver(surface, surface.defaultCatalog);
    setResolver(created);
    onResolver?.(created);
    return () => {
      created.dispose();
      onResolver?.(undefined);
    };
  }, [surface]);
  if (!resolver || resolver.disposed) return null;
  return h(RootView, { resolver });
}

function RootView({ resolver }: { resolver: NodeResolver }): unknown {
  const root = useSignal(resolver.rootNode);
  return root ? h(NodeView, { key: root.instanceId, node: root }) : null;
}
