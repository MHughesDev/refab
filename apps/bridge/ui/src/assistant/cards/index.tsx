// A React DOM view for every component of the Refab catalog (ADR-0022,
// ADR-0035; desktop-app.md, "Assistant"). `every_catalog_card_has_a_web_view`
// reads the catalog and fails on a component without a view here.

import type { ComponentType } from "react";
import type { Surface } from "../surfaces";
import { DesignPreviewCard, PrintProgressCard, PrinterPickerCard, SliceSummaryCard } from "./agent";
import {
  ApprovalCardView,
  ApproveDesignView,
  BedClearCardView,
  CancelJobView,
  CaptureCardView,
  KillSwitchView,
  SecureInputView,
  SettingsCardView,
  StopPrinterView,
} from "./human";
import type { CardProps } from "./kit";
import { ComputeTierCardView, ProjectCardView, ProjectImportCardView } from "./projects";

export type { CardProps } from "./kit";

/** The web view of each catalog component, by its name. */
export const WEB_VIEWS: Readonly<Record<string, ComponentType<CardProps>>> = {
  // Agent cards.
  PrinterPicker: PrinterPickerCard,
  SliceSummary: SliceSummaryCard,
  PrintProgress: PrintProgressCard,
  DesignPreview: DesignPreviewCard,
  // Human-only cards: a click in this window, never the socket.
  ApprovalCard: ApprovalCardView,
  BedClearCard: BedClearCardView,
  CancelJobButton: CancelJobView,
  StopPrinterButton: StopPrinterView,
  KillSwitch: KillSwitchView,
  SecureInput: SecureInputView,
  SettingsCard: SettingsCardView,
  CaptureCard: CaptureCardView,
  ApproveDesignButton: ApproveDesignView,
  ComputeTierCard: ComputeTierCardView,
  ProjectCard: ProjectCardView,
  ProjectImportCard: ProjectImportCardView,
};

/** One surface: its root component's view, or nothing when it has none. */
export function SurfaceView({ surface, act, open }: { surface: Surface; act: CardProps["act"]; open: CardProps["open"] }) {
  const root = surface.components["root"];
  if (!root) return null;
  const View = Object.prototype.hasOwnProperty.call(WEB_VIEWS, root.component) ? WEB_VIEWS[root.component] : undefined;
  if (!View) return null;
  return <View node={root} surface={surface} act={act} open={open} />;
}
