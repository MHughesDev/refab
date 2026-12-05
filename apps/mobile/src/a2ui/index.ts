// Public API of the A2UI renderer (M1-15) for the Refab app (M1-11).
//
//   const session = new RefabA2uiSession({ agent, humanOnlyApi, openUrl });
//   socket.onA2ui = payload => session.receive(payload);
//   <RefabSurfaceView session={session} surfaceId={id} primitives={reactNativePrimitives} />
//
// React Native's own host components are in './native/react-native.ts'
// (kept out of this module so the renderer also loads under Node).

import { h } from './native/kit.ts';
import { A2uiSurfaceView, buildRegistry } from './native/surface-view.ts';
import type { A2uiSurfaceViewProps, ViewOverrides } from './native/surface-view.ts';
import type { NativePrimitives } from './native/primitives.ts';
import type { RefabA2uiSession } from './core/session.ts';

export { RefabA2uiSession, A2UI_VERSION } from './core/session.ts';
export type { AgentChannel, RefabA2uiSessionOptions, RendererToAgentMessage, TransportMetadata } from './core/session.ts';
export { BASIC_CATALOG_ID, REFAB_CATALOG_ID } from './core/catalogs.ts';
export {
  HUMAN_ONLY_COMPONENTS,
  HUMAN_ONLY_FUNCTIONS,
  AGENT_CARD_COMPONENTS,
  ID_ONLY_AGENT_COMPONENTS,
  REFAB_CATALOG_DOCUMENT,
  MACHINE_PROFILES,
  SETTINGS_SECTIONS,
} from './catalogs/refab-catalog.ts';
export { DesignProgressHub, MODEL_MAX_BYTES, SCALE_BAR_MAX_MM, SCALE_BAR_MIN_MM } from './core/design.ts';
export type {
  CameraHandle,
  CameraProps,
  CapturedPhoto,
  CaptureDevice,
  DesignApi,
  DesignInfo,
  DesignKit,
  DesignProgressFeed,
  DesignProgressUpdate,
  DesignVersionInfo,
  ModelSource,
  ModelViewProps,
  Paper,
  PhotoInfo,
  PhotoPose,
  PieceInfo,
  RenderRef,
  Size,
} from './core/design.ts';
export { EXPORT_MAX_BYTES, exportFileName, NOTE_MAX, PROJECT_NAME_MAX } from './core/project.ts';
export type {
  ComputeApi,
  ComputeKit,
  ComputeStatus,
  ExportedFile,
  PinnedTier,
  Project,
  ProjectApi,
  ProjectKit,
  UploadedFileInfo,
} from './core/project.ts';
export { ProjectControlsPart, ProjectNotesPart, deleteQuestion, projectFailureWords } from './native/project-views.ts';
export { HumanOnlyGate, HumanOnlyActivationError, userActivationFromPress } from './core/human-only.ts';
export type {
  ApprovalMode,
  ApprovalRequestView,
  AssistantCardApi,
  AssistantPatch,
  AssistantSaved,
  CurrentSettingsView,
  HumanOnlyApi,
  JobView,
  PrinterProfileView,
  PrinterSettingsView,
  PrinterView,
  ProposalView,
  SecretKind,
  SettingsPatch,
  SettingsSection,
  UserActivation,
} from './core/human-only.ts';
export { A2uiSurfaceView, buildRegistry };
export type { A2uiSurfaceViewProps, ViewOverrides, NativePrimitives };
export type { ViewComponent, ViewProps } from './native/kit.ts';
export { AWAY_BED_CLEAR_TEXT, AwayFromHomeContext } from './native/kit.ts';
export { CancelJobControl } from './native/refab-views.ts';

export interface RefabSurfaceViewProps {
  session: RefabA2uiSession;
  surfaceId: string;
  primitives: NativePrimitives;
  views?: ViewOverrides;
  openUrl?: (url: string) => void;
}

/** A surface of a RefabA2uiSession, with its human-only cards wired to the session's gate. */
export function RefabSurfaceView({ session, surfaceId, primitives, views, openUrl }: RefabSurfaceViewProps): unknown {
  const props: A2uiSurfaceViewProps = {
    processor: session.processor,
    surfaceId,
    primitives,
    views,
    humanOnly: session.humanOnly,
    openUrl,
  };
  return h(A2uiSurfaceView as never, props);
}
