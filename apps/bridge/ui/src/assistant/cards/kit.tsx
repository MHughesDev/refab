// What every card view shares: its props, a loader for what it reads by
// ID, and the card's frame.

import { useEffect, useState, type ReactNode } from "react";
import { errorMessage, errorOfAnswer, type TrayApi } from "../../api";
import type { Component, Surface } from "../surfaces";

/** A card view's props. */
export interface CardProps {
  node: Component;
  surface: Surface;
  /**
   * Sends the agent action in `node[prop]` (agent cards only), from the
   * press handler of the card's own button; `write` first puts the
   * person's choice in the surface's data model.
   */
  act: (prop: string, write?: { pointer: string; value: unknown }) => Promise<void>;
  /** Opens a printer's page (or Settings) in the window. */
  open: (place: { printerId?: string; settings?: boolean }) => void;
}

/** A string ID property of a node (the guard has checked it). */
export function idOf(node: Component, key: string): string {
  const v = node[key];
  return typeof v === "string" ? v : "";
}

/** Loads what a card shows, again whenever `key` changes. */
export function useLoad<T>(load: () => Promise<T>, key: string): { data: T | null; error: string | null; reload: () => void } {
  const [data, setData] = useState<T | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [n, setN] = useState(0);
  useEffect(() => {
    let gone = false;
    load().then(
      (d) => !gone && (setData(d), setError(null)),
      (e: unknown) => !gone && setError(errorMessage(e)),
    );
    return () => {
      gone = true;
    };
    // `load` is a new closure each render; `key` names what it reads.
  }, [key, n]);
  return { data, error, reload: () => setN((x) => x + 1) };
}

/** A read through the window's `api` command (no press: a GET). */
export async function readJson<T>(tray: Pick<TrayApi, "api">, path: string): Promise<T> {
  const answer = await tray.api({ method: "GET", path });
  if (answer.status >= 300) throw errorOfAnswer(answer);
  return JSON.parse(answer.body) as T;
}

/** The frame of one card in the chat. */
export function CardFrame({ label, title, children }: { label: string; title?: string; children: ReactNode }) {
  return (
    <article className="card chat-card" aria-label={label}>
      {title && <h3>{title}</h3>}
      {children}
    </article>
  );
}

/** A loading or error line. */
export function Loading({ error }: { error: string | null }) {
  return error ? (
    <p className="error" role="alert">
      {error}
    </p>
  ) : (
    <p className="muted">Loading…</p>
  );
}
