// The press behind a command that acts (desktop-app.md, "How the window
// reaches the server"). A control's own click, key press or submit handler
// calls `press(event)` before it calls the command; the command takes the
// press (once) and sends it with the call: the event's `isTrusted`, when it
// happened and a fresh nonce. Rust refuses a command that acts without a
// trusted press no older than 2 s, and never accepts a nonce twice.
//
// Nothing else creates a press: there is no keyboard shortcut, timer or
// effect that calls a command that acts (`npm test` checks the source).

/** What goes to Rust with a command that acts. */
export interface Activation {
  trusted: boolean;
  at_ms: number;
  nonce: string;
}

/** How long a press is good for (the same 2 s as on the phone). */
export const PRESS_LIFETIME_MS = 2000;

/** The part of a DOM event a press reads. */
export interface PressEvent {
  isTrusted: boolean;
}

let slot: Activation | null = null;

function nonce(): string {
  const bytes = new Uint8Array(16);
  crypto.getRandomValues(bytes);
  return Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
}

/**
 * Records the press of a control, from its own event handler. A press is
 * used by the next command that acts, once.
 */
export function press(event: PressEvent): void {
  slot = { trusted: event.isTrusted === true, at_ms: Date.now(), nonce: nonce() };
}

/** The pending press, if fresh; it is used up either way. */
export function takePress(): Activation | null {
  const p = slot;
  slot = null;
  if (!p || Date.now() - p.at_ms > PRESS_LIFETIME_MS) return null;
  return p;
}

/** A handler that records the press, then runs `act`. */
export function onPress<E extends PressEvent>(act: (event: E) => void): (event: E) => void {
  return (event: E) => {
    press(event);
    act(event);
  };
}

/** The error a command that acts gets without a press (the same as Rust's). */
export const NOT_ACTIVATED = {
  code: "not_user_activated",
  message: "This needs a click on its own button.",
} as const;
