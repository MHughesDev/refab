// The Assistant page (desktop-app.md, "Assistant" and "As built (W-06)"):
// the same conversation as the phone, over the app socket that Rust holds
// with the tray credential. The Assistant's cards render as web views of
// the Refab catalog; the human-only ones act only from a click here.

import { useEffect, useMemo, useRef, useState, type FormEvent } from "react";
import {
  addItem,
  assistantNotice,
  chatFromHistory,
  mergeHistory,
  statusOf,
  type AssistantOverview,
  type AssistantState,
  type ChatItem,
  type ConversationMessage,
} from "@refab/client";
import { errorMessage } from "../api";
import { ModelApiKey } from "../components/Settings";
import { useApi } from "../context";
import { useLive } from "../live";
import { onPress } from "../press";
import type { PageId } from "../shell/Sidebar";
import { PageHeader } from "../ui";
import { useAssistantApi, type AgentAction } from "./api";
import { SurfaceView, type CardProps } from "./cards";
import { readJson } from "./cards/kit";
import { SurfaceStore, resolve, type Component } from "./surfaces";
import "./assistant.css";

/** How many stored messages the page reads when it opens. */
export const HISTORY_LIMIT = 50;

function newMessageId(): string {
  const bytes = new Uint8Array(12);
  crypto.getRandomValues(bytes);
  return `win_${Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("")}`;
}

function isObject(v: unknown): v is Record<string, unknown> {
  return v !== null && typeof v === "object" && !Array.isArray(v);
}

/** The context of an agent action, resolved against the surface's data: plain values only. */
function actionContext(context: unknown, data: Record<string, unknown>): AgentAction["context"] {
  const out: AgentAction["context"] = {};
  if (!isObject(context)) return out;
  for (const [k, v] of Object.entries(context).slice(0, 16)) {
    const r = resolve(v, data);
    out[k] = typeof r === "string" || typeof r === "number" || typeof r === "boolean" ? r : null;
  }
  return out;
}

export function AssistantPage({ onGo, onOpenPrinter }: { onGo: (page: PageId) => void; onOpenPrinter: (printerId: string) => void }) {
  const tray = useApi();
  const assistant = useAssistantApi();
  const live = useLive();
  const store = useMemo(() => new SurfaceStore(), []);
  const [items, setItems] = useState<ChatItem[]>([]);
  const [status, setStatus] = useState<AssistantState>({ available: null });
  const [open, setOpen] = useState(false);
  const [, setVersion] = useState(0);
  const [draft, setDraft] = useState("");
  const [sendError, setSendError] = useState<string | null>(null);
  const end = useRef<HTMLDivElement>(null);
  const refresh = useRef(live.refresh);
  refresh.current = live.refresh;

  useEffect(() => {
    let gone = false;
    let stop: (() => void) | null = null;
    const onFrame = (raw: unknown) => {
      if (gone || !isObject(raw) || typeof raw.type !== "string") return;
      const f = raw;
      switch (f.type) {
        case "window.link":
          setOpen(f.open === true);
          return;
        case "assistant.status":
          setStatus(statusOf(f as never));
          return;
        case "assistant.text":
        case "user.text":
          if (typeof f.message_id === "string" && typeof f.text === "string") {
            const item: ChatItem = { kind: f.type === "user.text" ? "me" : "assistant", id: f.message_id, text: f.text };
            setItems((list) => addItem(list, item));
          }
          return;
        case "assistant.a2ui": {
          const applied = store.apply(f.payload);
          // A payload that breaks a rule changes nothing and shows nothing.
          if (!applied.ok) return;
          setItems((list) => {
            let next = list.filter((i) => i.kind !== "card" || !applied.deleted.includes(i.surfaceId));
            for (const surfaceId of applied.created) next = addItem(next, { kind: "card", id: `card:${surfaceId}`, surfaceId });
            return next;
          });
          setVersion((v) => v + 1);
          return;
        }
        case "event":
          refresh.current();
          return;
        case "error":
          setSendError(typeof f.message === "string" ? f.message : "The Assistant did not take that.");
          return;
        default:
          return;
      }
    };
    assistant
      .onFrame(onFrame)
      .then(
        (unlisten) => {
          if (gone) unlisten();
          else stop = unlisten;
          return assistant.connect();
        },
        () => assistant.connect(),
      )
      .then(
        (s) => !gone && s && setOpen((o) => o || s.open),
        () => {},
      );
    readJson<{ messages: ConversationMessage[] }>(tray, `/v1/assistant/conversation?limit=${HISTORY_LIMIT}`).then(
      (r) => !gone && setItems((list) => mergeHistory(chatFromHistory(r.messages ?? []), list)),
      () => {},
    );
    readJson<AssistantOverview>(tray, "/v1/assistant").then(
      (r) => !gone && r.status && setStatus((s) => (s.available === null ? statusOf(r.status) : s)),
      () => {},
    );
    return () => {
      gone = true;
      stop?.();
    };
  }, [assistant, tray, store]);

  useEffect(() => {
    end.current?.scrollIntoView?.({ block: "end" });
  }, [items.length]);

  /** An agent card's action, from the press of its own button. */
  const actFor =
    (surfaceId: string, node: Component): CardProps["act"] =>
    (prop, write) => {
      const surface = write ? store.write(surfaceId, write.pointer, write.value) : store.get(surfaceId);
      if (write) setVersion((v) => v + 1);
      const action = node[prop];
      if (!surface || !isObject(action) || !isObject(action.event) || typeof action.event.name !== "string") {
        return Promise.reject({ code: "not_allowed", message: "This card has nothing to send." });
      }
      return assistant.send({
        type: "a2ui",
        message: {
          version: "1.0",
          action: {
            name: action.event.name,
            surfaceId,
            sourceComponentId: node.id,
            timestamp: new Date().toISOString(),
            context: actionContext(action.event.context, surface.data),
          },
        },
      });
    };

  const openPlace: CardProps["open"] = (place) => {
    if (place.printerId) onOpenPrinter(place.printerId);
    else onGo("settings");
  };

  const submit = (e: FormEvent) => {
    e.preventDefault();
    const text = draft.trim();
    if (!text) return;
    const message_id = newMessageId();
    setSendError(null);
    assistant.send({ type: "user.text", message_id, text }).then(
      () => {
        setDraft("");
        setItems((list) => addItem(list, { kind: "me", id: message_id, text }));
      },
      (err: unknown) => setSendError(errorMessage(err)),
    );
  };

  const notice = assistantNotice(status);
  const serverUp = live.status === null || live.status.server.state === "running";

  return (
    <>
      <PageHeader title="Assistant" />
      <section className="chat" aria-label="Conversation">
        {items.length === 0 && status.available !== false && <p className="muted">Ask the Assistant to print, slice or check on a printer.</p>}
        <ol className="chat-list">
          {items.map((item) => {
            if (item.kind === "card") {
              const surface = store.get(item.surfaceId);
              const root = surface?.components["root"];
              if (!surface || !root) return null;
              return (
                <li key={item.id} className="chat-card-row">
                  <SurfaceView surface={surface} act={actFor(item.surfaceId, root)} open={openPlace} />
                </li>
              );
            }
            return (
              <li key={item.id} className={item.kind === "me" ? "chat-me" : "chat-assistant"} aria-label={item.kind === "me" ? "You" : "Assistant"}>
                <p className="chat-text">{item.text}</p>
              </li>
            );
          })}
        </ol>
        <div ref={end} />
      </section>

      {notice?.fix === "off" && (
        <section className="card" aria-label="The Assistant is off">
          <h2>The Assistant is off</h2>
          <p className="muted">Use Claude Code, Claude Desktop or another agent on this PC.</p>
          <div className="card-actions">
            <button type="button" className="outlined" onClick={() => onGo("settings")}>
              Assistant settings
            </button>
            <button type="button" className="primary" onClick={() => onGo("connections")}>
              Set up an agent
            </button>
          </div>
        </section>
      )}
      {notice?.fix === "enter_key" && (
        <section className="notice" aria-label="The Assistant needs a key">
          <p role="status">{notice.message}</p>
          <ModelApiKey />
        </section>
      )}
      {notice?.fix === "settings" && (
        <section className="card notice" aria-label="The Assistant cannot answer">
          <p role="status">{notice.message}</p>
          <div className="card-actions">
            <button type="button" className="outlined" onClick={() => onGo("settings")}>
              Assistant settings
            </button>
          </div>
        </section>
      )}

      {!notice && !open && serverUp && (
        <p className="muted" role="status">
          Connecting to the Assistant…
        </p>
      )}
      {!notice && open && (
        <form className="composer" onSubmit={onPress(submit)} aria-label="Message the Assistant">
          <label htmlFor="assistant-draft" className="sr-only">
            Message
          </label>
          <input
            id="assistant-draft"
            value={draft}
            maxLength={8000}
            autoComplete="off"
            placeholder="Ask the Assistant"
            onChange={(e) => setDraft(e.target.value)}
          />
          <button type="submit" className="primary" disabled={!draft.trim()}>
            Send
          </button>
        </form>
      )}
      {sendError && (
        <p className="error" role="alert">
          {sendError}
        </p>
      )}
      <p className="muted small">Approvals, Stop and the kill switch work without the Assistant.</p>
    </>
  );
}
