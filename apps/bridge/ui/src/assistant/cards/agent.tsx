// The agent cards (ADR-0022): the Assistant fills them, and their buttons
// answer it with an A2UI `event` action through the socket, from the press
// of the card's own button. `PrintProgress` carries the human-only Cancel
// pinned to it, which never goes through the socket. `DesignPreview` takes
// IDs only and shows what the API says.

import { useState } from "react";
import { stateText } from "@refab/client";
import type { DesignInfo, DesignVersionInfo } from "../../../../../mobile/src/a2ui/core/design.ts";
import { useApi } from "../../context";
import { onPress } from "../../press";
import { Progress, Result } from "../../ui";
import { durationWord } from "../../words";
import { resolve } from "../surfaces";
import { CancelJobView } from "./human";
import { CardFrame, Loading, idOf, readJson, useLoad, type CardProps } from "./kit";

function text(v: unknown): string | null {
  return typeof v === "string" && v.trim() !== "" ? v : null;
}

function num(v: unknown): number | null {
  return typeof v === "number" && Number.isFinite(v) ? v : null;
}

type Outcome = { ok: boolean; text: string } | null;

function useSend(act: CardProps["act"]) {
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<Outcome>(null);
  const send = (prop: string, done: string, write?: { pointer: string; value: unknown }) => {
    setBusy(true);
    setResult(null);
    act(prop, write).then(
      () => setResult({ ok: true, text: done }),
      (e: unknown) =>
        setResult({ ok: false, text: e && typeof e === "object" && "message" in e ? String(e.message) : "That did not go through. Try again." }),
    ).finally(() => setBusy(false));
  };
  return { busy, result, send };
}

interface PickerRow {
  printerId: string;
  name: unknown;
  status?: unknown;
  detail?: unknown;
}

export function PrinterPickerCard({ node, surface, act }: CardProps) {
  const { busy, result, send } = useSend(act);
  const rows = (Array.isArray(node.printers) ? node.printers : []) as PickerRow[];
  const binding = node.value;
  const pointer =
    binding && typeof binding === "object" && "@path" in binding && typeof binding["@path"] === "string" ? binding["@path"] : null;
  const chosen = pointer ? resolve(binding, surface.data) : null;
  const label = text(resolve(node.label, surface.data)) ?? "Pick a printer";
  return (
    <CardFrame label={label} title={label}>
      <ul className="picker" aria-label={label}>
        {rows.map((p) => {
          const name = text(resolve(p.name, surface.data)) ?? "A printer";
          const line = [text(resolve(p.status, surface.data)), text(resolve(p.detail, surface.data))].filter(Boolean).join(" · ");
          return (
            <li key={p.printerId}>
              <button
                type="button"
                className={chosen === p.printerId ? "found-row on" : "found-row"}
                aria-pressed={chosen === p.printerId}
                disabled={busy}
                onClick={onPress(() => send("action", `You picked ${name}.`, pointer ? { pointer, value: p.printerId } : undefined))}
              >
                <strong>{name}</strong>
                {line && <span className="muted small">{line}</span>}
              </button>
            </li>
          );
        })}
      </ul>
      <Result result={result} />
    </CardFrame>
  );
}

export function SliceSummaryCard({ node, surface, act }: CardProps) {
  const { busy, result, send } = useSend(act);
  const title = text(resolve(node.title, surface.data)) ?? "Sliced";
  const facts = [
    text(resolve(node.printerName, surface.data)),
    text(resolve(node.material, surface.data)),
    durationWord(num(resolve(node.printTimeSeconds, surface.data))),
    (() => {
      const g = num(resolve(node.filamentGrams, surface.data));
      return g === null ? null : `${Math.round(g)} g of filament`;
    })(),
    text(resolve(node.cost, surface.data)),
  ].filter(Boolean);
  const actionLabel = text(resolve(node.actionLabel, surface.data));
  return (
    <CardFrame label={title} title={title}>
      <p>{facts.join(" · ")}</p>
      {node.action !== undefined && actionLabel && (
        <div className="card-actions">
          <button type="button" className="outlined" disabled={busy} onClick={onPress(() => send("action", "Sent."))}>
            {actionLabel}
          </button>
        </div>
      )}
      <Result result={result} />
    </CardFrame>
  );
}

export function PrintProgressCard({ node, surface, ...rest }: CardProps) {
  const title = text(resolve(node.title, surface.data)) ?? "Print job";
  const fraction = Math.max(0, Math.min(1, num(resolve(node.progress, surface.data)) ?? 0));
  const status = text(resolve(node.status, surface.data));
  const left = durationWord(num(resolve(node.remainingSeconds, surface.data)));
  const line = [status ? stateText(status) : null, `${Math.round(fraction * 100)}%`, left ? `${left} left` : null].filter(Boolean).join(" · ");
  return (
    <CardFrame label={title} title={title}>
      <Progress pct={fraction * 100} label={`${title} progress`} />
      <p className="muted small">{line}</p>
      {/* The human-only Cancel, pinned by the app: the agent cannot remove or relabel it. */}
      <CancelJobView {...rest} surface={surface} node={{ id: `${node.id}:cancel`, component: "CancelJobButton", jobId: idOf(node, "jobId") }} pinned />
    </CardFrame>
  );
}

function size(s: { x: number; y: number; z: number } | null | undefined): string | null {
  if (!s) return null;
  const r = (v: number) => Math.round(v * 10) / 10;
  return `${r(s.x)} × ${r(s.y)} × ${r(s.z)} mm`;
}

const UNITS: Record<string, string> = { mm: " mm", deg: "°", count: "", ratio: "" };

export function DesignPreviewCard({ node }: CardProps) {
  const tray = useApi();
  const designId = idOf(node, "designId");
  const versionId = idOf(node, "designVersionId");
  const { data, error } = useLoad(async () => {
    const d = await readJson<{ design: DesignInfo; version: DesignVersionInfo | null }>(tray, `/v1/designs/${encodeURIComponent(designId)}`);
    const version = versionId
      ? (await readJson<{ version: DesignVersionInfo }>(tray, `/v1/design-versions/${encodeURIComponent(versionId)}`)).version
      : null;
    return { design: d.design, version };
  }, `${designId}/${versionId}`);
  if (!data) {
    return (
      <CardFrame label="A design">
        <Loading error={error} />
      </CardFrame>
    );
  }
  const { design, version } = data;
  const title = version ? `${design.name}, version ${version.version}` : design.name;
  const box = size(version ? version.bounding_box_mm : design.scan?.bounding_box_mm);
  return (
    <CardFrame label={title} title={title}>
      {version?.change?.summary && <p>{version.change.summary}</p>}
      <dl className="facts">
        {box && (
          <>
            <dt>Size</dt>
            <dd>{box}</dd>
          </>
        )}
        {version?.key_dimensions.map((k) => (
          <div key={k.name} className="fact">
            <dt>{k.name}</dt>
            <dd>
              {k.value}
              {UNITS[k.unit] ?? ""}
            </dd>
          </div>
        ))}
        {version?.target && (
          <>
            <dt>Printer</dt>
            <dd>
              {version.target.printer_name}
              {version.fits_target === true ? ", fits" : version.fits_target === false ? ", too big: printed in pieces" : ""}
            </dd>
          </>
        )}
        {version && version.pieces.length > 1 && (
          <>
            <dt>Pieces</dt>
            <dd>
              {version.pieces.map((p) => `${p.index + 1}: ${size(p.bounding_box_mm) ?? ""}`).join("; ")}
            </dd>
          </>
        )}
      </dl>
      <p className="muted small">The 3D view of this design opens in Projects.</p>
    </CardFrame>
  );
}
