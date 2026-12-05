// Human-only cards the app places itself (not the agent): by ID only, in a
// local surface of the renderer's session, so they are the same components,
// filled from the API by that ID and gated by the same user activation, as
// the cards the Assistant places (ADR-0022). Each card is wrapped in a view
// whose test ID names its component, so tests can tell which human-only
// component a button belongs to.
//
// `compact` draws a CancelJobButton as an × at the end of a job's row
// (app-ui.md, "Up next"): the renderer's own CancelJobControl, the same
// function, gate and request, in its icon look. `part` draws one part of a
// ProjectCard on the project page (P1-17): its controls, or its notes with
// Edit and Delete; the renderer's own parts, by the project's ID.

import { BASIC_CATALOG_ID, CancelJobControl, ProjectControlsPart, ProjectNotesPart, REFAB_CATALOG_ID, RefabSurfaceView } from '#a2ui';
import type { RefabA2uiSession, ViewOverrides, ViewProps } from '#a2ui';
import { h, usePlatform } from './kit.ts';

export type LocalCard =
  | { component: 'ApprovalCard'; approvalRequestId: string }
  | { component: 'CancelJobButton'; jobId: string }
  | { component: 'SettingsCard'; printerId: string; section: 'approval_mode' | 'safety_limits' | 'machine_profile' }
  | { component: 'SettingsCard'; section: 'proposal'; proposalId: string; printerId?: string }
  | { component: 'SecureInput'; printerId: string; secret: 'access_code' }
  | { component: 'ProjectCard'; projectId: string }
  | { component: 'ComputeTierCard' };

/** Which part of a ProjectCard the project page shows. */
export type ProjectPart = 'controls' | 'notes';

function surfaceIdOf(card: LocalCard, part?: ProjectPart): string {
  switch (card.component) {
    case 'ApprovalCard':
      return `local:approval:${card.approvalRequestId}`;
    case 'CancelJobButton':
      return `local:cancel:${card.jobId}`;
    case 'SettingsCard':
      return card.section === 'proposal' ? `local:proposal:${card.proposalId}` : `local:settings:${card.printerId}:${card.section}`;
    case 'SecureInput':
      return `local:secret:${card.printerId}`;
    case 'ProjectCard':
      return `local:project:${card.projectId}${part ? `:${part}` : ''}`;
    case 'ComputeTierCard':
      return 'local:compute';
  }
}

/** Places the card once (later calls reuse its surface) and returns its surface ID. */
export function placeLocalCard(session: RefabA2uiSession, card: LocalCard, part?: ProjectPart): string {
  const surfaceId = surfaceIdOf(card, part);
  if (!session.getSurface(surfaceId)) {
    session.receive({
      version: '1.0',
      createSurface: { surfaceId, catalogId: BASIC_CATALOG_ID, components: [{ id: 'root', '@catalogId': REFAB_CATALOG_ID, ...card }] },
    });
  }
  return surfaceId;
}

/** The approval card for a request the PC announced or the job list names. */
export function localApproval(session: RefabA2uiSession, approvalRequestId: string): string {
  return placeLocalCard(session, { component: 'ApprovalCard', approvalRequestId });
}

/** CancelJobButton as an ×: the renderer's CancelJobControl in its icon look. */
function IconCancelView({ node, props }: ViewProps): unknown {
  const jobId = props.jobId;
  if (typeof jobId !== 'string' || jobId.length === 0) return null;
  return h(CancelJobControl as never, { jobId, testID: `a2ui:${node.instanceId}:cancel`, variant: 'icon' });
}

const COMPACT_VIEWS: ViewOverrides = { [REFAB_CATALOG_ID]: { CancelJobButton: IconCancelView } };

/** A ProjectCard's part, with the page's test IDs (`project:<id>:…`). */
function partView(part: ProjectPart) {
  return function ProjectPartView({ props }: ViewProps): unknown {
    const projectId = props.projectId;
    if (typeof projectId !== 'string' || projectId.length === 0) return null;
    return h((part === 'controls' ? ProjectControlsPart : ProjectNotesPart) as never, { projectId, testID: `project:${projectId}` });
  };
}

const PART_VIEWS: Record<ProjectPart, ViewOverrides> = {
  controls: { [REFAB_CATALOG_ID]: { ProjectCard: partView('controls') } },
  notes: { [REFAB_CATALOG_ID]: { ProjectCard: partView('notes') } },
};

/** A local human-only card, drawn by the renderer. */
export function LocalCardView({ session, card, compact, part }: { session: RefabA2uiSession; card: LocalCard; compact?: boolean; part?: ProjectPart }): ReturnType<typeof h> {
  const platform = usePlatform();
  const P = platform.primitives;
  const projectPart = card.component === 'ProjectCard' ? part : undefined;
  const surfaceId = placeLocalCard(session, card, projectPart);
  const views = compact ? COMPACT_VIEWS : projectPart ? PART_VIEWS[projectPart] : undefined;
  return h(
    P.View as never,
    { testID: `card:${card.component}:${surfaceId}` },
    h(RefabSurfaceView as never, { session, surfaceId, primitives: P, openUrl: platform.openUrl, views }),
  );
}
