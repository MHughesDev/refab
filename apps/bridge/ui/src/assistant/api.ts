// The Assistant page's commands (desktop-app.md, "As built (W-06)"): the
// app socket is held in Rust with the tray credential. The window starts it
// (`assistant_connect`, a read), hears its frames as the app event
// `refab://assistant`, and sends a chat message or an agent card's action
// with `assistant_send`, which needs the press of `Send` or the card's own
// button, here and again in Rust. Human-only cards never use this: they act
// through the window's own pressed commands and `api` routes.

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { createContext, useContext } from "react";
import { NOT_ACTIVATED, takePress } from "../press";

/** The app event Rust emits for each server frame and each open or close. */
export const ASSISTANT_EVENT = "refab://assistant";

/** What the window may send (Rust checks it again). */
export type OutboundFrame =
  | { type: "user.text"; message_id: string; text: string }
  | { type: "a2ui"; message: { version: "1.0"; action: AgentAction } };

/** A renderer-to-agent `action` from an agent card. */
export interface AgentAction {
  name: string;
  surfaceId: string;
  sourceComponentId: string;
  timestamp: string;
  context: Record<string, string | number | boolean | null>;
}

export interface AssistantApi {
  /** Start the socket (once) and say whether it is open. */
  connect(): Promise<{ open: boolean }>;
  /** One frame, with the pending press; refused here without one. */
  send(frame: OutboundFrame): Promise<void>;
  /** Frames from Rust; returns the unsubscribe function. */
  onFrame(handler: (frame: unknown) => void): Promise<() => void>;
}

export const tauriAssistant: AssistantApi = {
  connect: () => invoke("assistant_connect"),
  send: (frame) => {
    const activation = takePress();
    if (!activation || !activation.trusted) return Promise.reject({ ...NOT_ACTIVATED });
    return invoke<void>("assistant_send", { frame, activation });
  },
  onFrame: (handler) => listen<unknown>(ASSISTANT_EVENT, (event) => handler(event.payload)),
};

/** The Assistant's commands; tests pass a fake. */
export const AssistantContext = createContext<AssistantApi>(tauriAssistant);

export function useAssistantApi(): AssistantApi {
  return useContext(AssistantContext);
}
