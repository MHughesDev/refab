// The two catalogs the renderer knows: the A2UI v1.0 basic catalog and the
// Refab catalog. Nothing else is ever registered, so a component or function
// from any other catalog cannot render or run (ADR-0022).

import { A2uiExpressionError, Catalog, createFunctionImplementation } from '@a2ui/web_core';
import type { ComponentApi, FunctionApi, FunctionImplementation } from '@a2ui/web_core';
import { BASIC_CATALOG_DOCUMENT } from '../vendor/a2ui/catalogs/basic/v1/catalog.ts';
import { HUMAN_ONLY_FUNCTIONS, REFAB_CATALOG_DOCUMENT, REFAB_CATALOG_ID } from '../catalogs/refab-catalog.ts';
import { createBasicFunctions } from './basic-functions.ts';
import type { BasicFunctionHost, CatalogRef } from './basic-functions.ts';

export const BASIC_CATALOG_ID = 'https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json';
export { REFAB_CATALOG_ID };

export type RendererCatalog = Catalog<ComponentApi, FunctionImplementation>;

/** The basic catalog, with the renderer's own function implementations. */
export function createBasicCatalog(host: BasicFunctionHost, extraFunctions: FunctionImplementation[] = []): RendererCatalog {
  const schemaOnly = Catalog.fromJson(BASIC_CATALOG_DOCUMENT);
  if (schemaOnly.id !== BASIC_CATALOG_ID) {
    throw new Error(`Unexpected basic catalog id ${schemaOnly.id}`);
  }
  const ref: CatalogRef = { current: undefined };
  const functions = createBasicFunctions(
    schemaOnly.functions as ReadonlyMap<string, FunctionApi>,
    BASIC_CATALOG_ID,
    ref,
    host,
  );
  const catalog = schemaOnly.copyWith({
    functions: [...functions, ...extraFunctions],
  }) as unknown as RendererCatalog;
  ref.current = catalog as unknown as CatalogRef['current'];
  return catalog;
}

/**
 * The Refab catalog. Its human-only functions are declared `rendererOnly`
 * with `requiresUserActivation`, so web_core refuses them from an agent's
 * `callRendererFunction` and from passive bindings. Their catalog
 * implementations refuse to run at all: the only way to run one is a tap on
 * its own human-only card, which goes through `HumanOnlyGate` (human-only.ts)
 * to the Refab API. An agent-authored Button whose action names one of them
 * therefore does nothing, and the session rejects such a message before it
 * is applied (guard.ts).
 */
export function createRefabCatalog(): RendererCatalog {
  const schemaOnly = Catalog.fromJson(REFAB_CATALOG_DOCUMENT);
  const functions: FunctionImplementation[] = [];
  for (const [name, decl] of schemaOnly.functions as ReadonlyMap<string, FunctionApi>) {
    if (!HUMAN_ONLY_FUNCTIONS.has(name)) {
      throw new Error(`Refab catalog function '${name}' has no implementation.`);
    }
    if (decl.allowedCallers !== 'rendererOnly' || decl.requiresUserActivation !== true) {
      throw new Error(`Human-only function '${name}' must be rendererOnly and require user activation.`);
    }
    functions.push(
      createFunctionImplementation(
        {
          name: decl.name,
          returnType: decl.returnType,
          schema: decl.schema,
          allowedCallers: 'rendererOnly',
          requiresUserActivation: true,
          description: decl.description,
        },
        (() => {
          throw new A2uiExpressionError(
            `Function '${name}' is human-only: it runs only from a tap on its own card, never from a component action or binding.`,
            name,
          );
        }) as never,
      ),
    );
  }
  return schemaOnly.copyWith({ functions }) as unknown as RendererCatalog;
}
