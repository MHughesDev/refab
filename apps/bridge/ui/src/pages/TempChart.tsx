// The printer page's temperature chart (desktop-app.md, "A printer"): the
// last 30 minutes of nozzle and bed, actual as a line and target as a
// dashed line, from the readings the window kept in memory. Our own small
// SVG, no chart library. Colours from the theme; a text summary for
// screen readers.

import type { Reading } from "../live";
import { HISTORY_MS } from "../live";

const W = 640;
const H = 200;
const PAD = { left: 36, right: 12, top: 12, bottom: 24 };

type Key = "nozzle" | "nozzleTarget" | "bed" | "bedTarget";

/** The SVG path of one series; a gap where a reading is missing. */
export function seriesPath(readings: readonly Reading[], key: Key, x: (t: number) => number, y: (c: number) => number): string {
  let d = "";
  let pen = false;
  for (const r of readings) {
    const v = r[key];
    if (v === undefined) {
      pen = false;
      continue;
    }
    d += `${pen ? "L" : "M"}${x(r.t).toFixed(1)},${y(v).toFixed(1)}`;
    pen = true;
  }
  return d;
}

/** The top of the scale: a round 50° above the hottest value, at least 100°. */
export function scaleTop(readings: readonly Reading[]): number {
  let max = 0;
  for (const r of readings) for (const v of [r.nozzle, r.nozzleTarget, r.bed, r.bedTarget]) if (v !== undefined && v > max) max = v;
  return Math.max(100, Math.ceil((max + 10) / 50) * 50);
}

export function TempChart({ readings, now }: { readings: readonly Reading[]; now: number }) {
  const from = now - HISTORY_MS;
  const top = scaleTop(readings);
  const x = (t: number) => PAD.left + ((t - from) / HISTORY_MS) * (W - PAD.left - PAD.right);
  const y = (c: number) => PAD.top + (1 - c / top) * (H - PAD.top - PAD.bottom);
  const last = readings[readings.length - 1];
  const summary = last
    ? `Now: nozzle ${last.nozzle ?? "—"}°${last.nozzleTarget ? ` of ${last.nozzleTarget}°` : ""}, bed ${last.bed ?? "—"}°${last.bedTarget ? ` of ${last.bedTarget}°` : ""}.`
    : "No readings yet.";
  const ticks = [0, top / 2, top];
  return (
    <figure className="chart">
      <svg viewBox={`0 0 ${W} ${H}`} role="img" aria-label={`Temperatures, last 30 minutes. ${summary}`} preserveAspectRatio="none">
        {ticks.map((c) => (
          <g key={c}>
            <line className="chart-grid" x1={PAD.left} x2={W - PAD.right} y1={y(c)} y2={y(c)} />
            <text className="chart-axis" x={PAD.left - 6} y={y(c) + 4} textAnchor="end">
              {c}°
            </text>
          </g>
        ))}
        <text className="chart-axis" x={PAD.left} y={H - 6}>
          30 min ago
        </text>
        <text className="chart-axis" x={W - PAD.right} y={H - 6} textAnchor="end">
          Now
        </text>
        <path className="chart-line nozzle target" d={seriesPath(readings, "nozzleTarget", x, y)} />
        <path className="chart-line bed target" d={seriesPath(readings, "bedTarget", x, y)} />
        <path className="chart-line nozzle" d={seriesPath(readings, "nozzle", x, y)} />
        <path className="chart-line bed" d={seriesPath(readings, "bed", x, y)} />
      </svg>
      <figcaption className="chart-key">
        <span className="key nozzle">Nozzle</span>
        <span className="key bed">Bed</span>
        <span className="key target">Target</span>
        <span className="muted small">{summary}</span>
      </figcaption>
    </figure>
  );
}
