// Printers (desktop-app.md, "Pages"): a table of every printer, and the
// primary `Add printer`. A row opens the printer's page.

import { useState } from "react";
import { chipOf, printerLine, printersNeedingYou, type ScanResponse, type StripItem } from "@refab/client";
import { useServer } from "../context";
import { useLive } from "../live";
import { onPress } from "../press";
import { Icon, PageHeader, Status } from "../ui";
import { AddPrinter } from "./AddPrinter";
import { runningJob, tempsPair } from "./Home";

/** `USB · COM3` or `Network · 192.168.1.20`. */
export function connectionWord(connection: { kind: string; port?: string; host?: string; baud?: number | null } | undefined): string {
  if (!connection) return "—";
  if (connection.kind === "usb") return [connection.port ? `USB · ${connection.port}` : "USB", connection.baud ? `${connection.baud} baud` : ""].filter(Boolean).join(" · ");
  return connection.host ? `Network · ${connection.host}` : "Network";
}

export function PrintersPage({ onOpenPrinter }: { onOpenPrinter: (printerId: string, edit?: boolean) => void }) {
  const live = useLive();
  const server = useServer();
  const [scan, setScan] = useState<Promise<ScanResponse> | null>(null);
  const items: StripItem[] = live.frame?.items ?? [];
  const jobs = live.frame?.jobs ?? null;
  const needsYou = printersNeedingYou(jobs);
  const nowS = Math.floor(live.now / 1000);
  const up = live.status?.server.state === "running";
  // The scan starts in the click's own handler, with its press.
  const startScan = onPress(() => setScan(server.scanPrinters()));
  return (
    <>
      <PageHeader
        title="Printers"
        actions={
          <button type="button" className="primary" onClick={startScan} disabled={!up}>
            <Icon name="plus" /> Add printer
          </button>
        }
      />
      {live.frame && items.length === 0 && (
        <div className="card empty">
          <p>No printers yet. Plug one in by USB, switch it on, then add it.</p>
        </div>
      )}
      {items.length > 0 && (
        <div className="card flush">
          <table className="table rows" aria-label="Printers">
            <thead>
              <tr>
                <th scope="col">Name</th>
                <th scope="col">Status</th>
                <th scope="col">Job</th>
                <th scope="col">Nozzle / bed</th>
                <th scope="col">Connection</th>
                <th scope="col">Approval</th>
              </tr>
            </thead>
            <tbody>
              {items.map((item) => {
                const record = live.frame?.printers.find((p) => p.printer_id === item.printerId);
                const job = runningJob(jobs, item.printerId);
                const chip = chipOf(item, needsYou);
                return (
                  <tr key={item.printerId}>
                    <th scope="row">
                      <button type="button" className="link-row" onClick={() => onOpenPrinter(item.printerId)}>
                        {item.name}
                      </button>
                    </th>
                    <td>
                      <Status mark={chip.mark} word={printerLine(item, needsYou, nowS)} />
                    </td>
                    <td>{job ? job.name : <span className="muted">—</span>}</td>
                    <td className="temps">{tempsPair(item)}</td>
                    <td>{connectionWord(record?.connection as never)}</td>
                    <td>{item.approvalLabel}</td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      )}
      {scan && (
        <AddPrinter
          scan={scan}
          onRescan={() => setScan(server.scanPrinters())}
          onClose={() => setScan(null)}
          onDone={(id, edit) => {
            setScan(null);
            live.refresh();
            onOpenPrinter(id, edit);
          }}
        />
      )}
    </>
  );
}
