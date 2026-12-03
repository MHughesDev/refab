// The Refab A2UI catalog and the phone's guard rules, read as they are:
// the catalog is the contract (app-socket.md, "Cards"; ADR-0022), and the
// window renders it with its own web views (cards/). Nothing here is copied.

export {
  AGENT_CARD_COMPONENTS,
  HUMAN_ONLY_COMPONENTS,
  HUMAN_ONLY_FUNCTIONS,
  ID_ONLY_AGENT_COMPONENTS,
  REFAB_CATALOG_DOCUMENT,
  REFAB_CATALOG_ID,
} from "../../../../mobile/src/a2ui/catalogs/refab-catalog.ts";
export { checkAgentMessage } from "../../../../mobile/src/a2ui/core/guard.ts";

import { REFAB_CATALOG_DOCUMENT } from "../../../../mobile/src/a2ui/catalogs/refab-catalog.ts";

/** Every component of the Refab catalog, by name. */
export function catalogComponents(): string[] {
  return Object.keys((REFAB_CATALOG_DOCUMENT.components ?? {}) as Record<string, unknown>);
}

/** The catalog's schema for one component, if it has it. */
export function componentSchema(name: string): Record<string, unknown> | undefined {
  const all = (REFAB_CATALOG_DOCUMENT.components ?? {}) as Record<string, Record<string, unknown>>;
  return Object.prototype.hasOwnProperty.call(all, name) ? all[name] : undefined;
}

/** The catalog's ID pattern (`ENTITY_ID`). */
export const ENTITY_ID = /^[A-Za-z0-9][A-Za-z0-9_.:-]{0,127}$/;
