// What every page reads, kept up to date (desktop-app.md, "How the window
// reaches the server"): the tray's status and its printers (with the local
// auto-approve tick), and from the server the printers, their bridge and
// settings, the jobs not yet final, the kill switch and the events. Polled
// every 2 s while the window is visible and every 30 s while it is hidden;
// a page marks what it shows as stale past 10 s without a fresh read.
//
// The temperature chart's readings are kept here, in memory, for 30
// minutes: nothing is stored.

import { createContext, useCallback, useContext, useEffect, useRef, useState } from "react";
import { loadFrame, type FrameData } from "@refab/client";
import type { Phone, PrinterRow, TrayApi, TrayStatus } from "./api";
import type { WindowApi } from "./server";

export const VISIBLE_POLL_MS = 2_000;
export const HIDDEN_POLL_MS = 30_000;
export const STALE_AFTER_MS = 10_000;
export const HISTORY_MS = 30 * 60_000;
const PHONES_EVERY_MS = 30_000;

/** One temperature reading, for the chart. */
export interface Reading {
  /** Unix milliseconds. */
  t: number;
  nozzle?: number;
  nozzleTarget?: number;
  bed?: number;
  bedTarget?: number;
}

export interface LiveState {
  status: TrayStatus | null;
  /** The tray's printers: the bridge's state and the local tick. */
  rows: PrinterRow[];
  /** The server's view; `null` until the first read (or while it is down). */
  frame: FrameData | null;
  phones: Phone[] | null;
  /** The readings per printer, oldest first, at most 30 minutes. */
  history: Record<string, Reading[]>;
  /** When the server's view was last read, Unix ms. */
  lastOk: number | null;
  /** Now, Unix ms (moves with each poll). */
  now: number;
  /** Counts the polls that brought new events: pages re-read their own data on change. */
  eventSeq: number;
}

export interface Live extends LiveState {
  /** Read everything now (after a press). */
  refresh(): void;
}

export const EMPTY_LIVE: Live = {
  status: null,
  rows: [],
  frame: null,
  phones: null,
  history: {},
  lastOk: null,
  now: Date.now(),
  eventSeq: 0,
  refresh: () => {},
};

export const LiveContext = createContext<Live>(EMPTY_LIVE);

export function useLive(): Live {
  return useContext(LiveContext);
}

/** Whether the server's view is older than 10 s. */
export function staleFor(live: Pick<LiveState, "lastOk" | "now">): number | null {
  if (live.lastOk === null) return null;
  const age = live.now - live.lastOk;
  return age > STALE_AFTER_MS ? Math.round(age / 1000) : null;
}

/** Adds this poll's readings to the history, dropping what is older than 30 minutes. */
export function addReadings(history: Record<string, Reading[]>, frame: FrameData, at: number): Record<string, Reading[]> {
  const next: Record<string, Reading[]> = {};
  for (const item of frame.items) {
    const old = (history[item.printerId] ?? []).filter((r) => at - r.t <= HISTORY_MS);
    if (item.nozzle || item.bed) {
      old.push({
        t: at,
        nozzle: item.nozzle?.actual,
        nozzleTarget: item.nozzle?.target,
        bed: item.bed?.actual,
        bedTarget: item.bed?.target,
      });
    }
    next[item.printerId] = old;
  }
  return next;
}

function hidden(): boolean {
  try {
    return document.visibilityState === "hidden";
  } catch {
    return false;
  }
}

/** The live data, polled. */
export function useLiveSource(tray: TrayApi, server: WindowApi): Live {
  const [state, setState] = useState<LiveState>(() => ({ ...EMPTY_LIVE, now: Date.now() }));
  const lastEvent = useRef<string | undefined>(undefined);
  const phonesAt = useRef(0);
  const running = useRef(false);
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const alive = useRef(true);

  const poll = useCallback(async () => {
    if (running.current) return;
    running.current = true;
    try {
      const now = Date.now();
      const status = await tray.status().catch(() => null);
      const rows = await tray.printers().catch(() => null);
      const up = status?.server.state === "running";
      const frame = up ? await loadFrame(server, Math.floor(now / 1000)).catch(() => null) : null;
      let newEvents = false;
      if (up) {
        const events = await server.listEvents(lastEvent.current).catch(() => null);
        if (events && events.length > 0) {
          newEvents = lastEvent.current !== undefined;
          lastEvent.current = events[events.length - 1]!.event_id;
        }
      }
      let phones: Phone[] | null | undefined;
      if (up && now - phonesAt.current >= PHONES_EVERY_MS) {
        phones = await tray.phones().catch(() => null);
        phonesAt.current = now;
      }
      if (!alive.current) return;
      setState((s) => ({
        status: status ?? s.status,
        rows: rows ?? s.rows,
        frame: frame ?? s.frame,
        phones: phones === undefined || phones === null ? s.phones : phones,
        history: frame ? addReadings(s.history, frame, now) : s.history,
        lastOk: frame ? now : s.lastOk,
        now: Date.now(),
        eventSeq: newEvents ? s.eventSeq + 1 : s.eventSeq,
      }));
    } finally {
      running.current = false;
    }
  }, [tray, server]);

  const schedule = useCallback(() => {
    if (timer.current) clearTimeout(timer.current);
    timer.current = setTimeout(
      () => {
        void poll().finally(() => {
          if (alive.current) schedule();
        });
      },
      hidden() ? HIDDEN_POLL_MS : VISIBLE_POLL_MS,
    );
  }, [poll]);

  const refresh = useCallback(() => {
    void poll();
    phonesAt.current = 0;
  }, [poll]);

  useEffect(() => {
    alive.current = true;
    void poll().finally(() => {
      if (alive.current) schedule();
    });
    const onVisible = () => {
      if (!hidden()) {
        void poll();
        schedule();
      }
    };
    document.addEventListener("visibilitychange", onVisible);
    return () => {
      alive.current = false;
      if (timer.current) clearTimeout(timer.current);
      document.removeEventListener("visibilitychange", onVisible);
    };
  }, [poll, schedule]);

  return { ...state, refresh };
}
