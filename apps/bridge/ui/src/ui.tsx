// Small building blocks of the window: line icons (the shared set,
// packages/client), status marks, a progress bar, a page header and a panel.
// Every icon has a text or an accessible label.

import { useEffect, useRef, type ReactNode } from "react";
import { ICONS, STROKE, type IconName, type StatusMark } from "@refab/client";

export function Icon({ name, size = 18, label }: { name: IconName; size?: number; label?: string }) {
  return (
    <svg
      className="icon"
      width={size}
      height={size}
      viewBox="0 0 24 24"
      role={label ? "img" : undefined}
      aria-label={label}
      aria-hidden={label ? undefined : true}
      fill="none"
      stroke="currentColor"
      strokeWidth={STROKE}
      strokeLinecap="round"
      strokeLinejoin="round"
    >
      {ICONS[name].map((s, i) => {
        const fill = "fill" in s && s.fill ? "currentColor" : "none";
        if ("path" in s) return <path key={i} d={s.path} fill={fill} />;
        if ("rect" in s) {
          const [x, y, w, h, rx] = s.rect;
          return <rect key={i} x={x} y={y} width={w} height={h} rx={rx} fill={fill} />;
        }
        const [cx, cy, r] = s.circle;
        return <circle key={i} cx={cx} cy={cy} r={r} fill={fill} />;
      })}
    </svg>
  );
}

/** A status mark: a ring while printing, else a dot in a status colour. */
export function Mark({ mark }: { mark: StatusMark }) {
  return <span className={`mark mark-${mark}`} aria-hidden="true" />;
}

/** A mark and its word. */
export function Status({ mark, word }: { mark: StatusMark; word: string }) {
  return (
    <span className="status">
      <Mark mark={mark} />
      <span>{word}</span>
    </span>
  );
}

export function Progress({ pct, label }: { pct: number; label: string }) {
  const v = Math.max(0, Math.min(100, pct));
  return (
    <div className="progress" role="progressbar" aria-label={label} aria-valuenow={Math.round(v)} aria-valuemin={0} aria-valuemax={100}>
      <div className="progress-fill" style={{ width: `${v}%` }} />
    </div>
  );
}

/** The page's title, with its breadcrumb and its one primary action on the right. */
export function PageHeader({ title, crumbs, actions }: { title: string; crumbs?: ReactNode; actions?: ReactNode }) {
  return (
    <header className="page-header">
      <div>
        {crumbs && <nav className="crumbs" aria-label="Breadcrumb">{crumbs}</nav>}
        <h1>{title}</h1>
      </div>
      {actions && <div className="page-actions">{actions}</div>}
    </header>
  );
}

/** A card with a section title. */
export function Card({ title, actions, children, label }: { title?: string; actions?: ReactNode; children: ReactNode; label?: string }) {
  return (
    <section className="card" aria-label={label ?? title}>
      {(title || actions) && (
        <div className="card-head">
          {title && <h2>{title}</h2>}
          {actions}
        </div>
      )}
      {children}
    </section>
  );
}

/** Whether focus is in a field that can be typed in: there `Esc` belongs to
 * Windows' autofill and pickers, whose popups it closes. */
function typingIn(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  if (target.isContentEditable) return true;
  if (target instanceof HTMLTextAreaElement || target instanceof HTMLSelectElement) return true;
  if (!(target instanceof HTMLInputElement)) return false;
  return !["button", "checkbox", "radio", "submit", "reset", "range", "color", "file"].includes(target.type);
}

/** A panel over the page; `Esc` or × closes it. Focus moves into it. `Esc`
 * in a text field does not close it: it would throw away what was typed when
 * meant for an autofill popup. */
export function Panel({ title, onClose, children }: { title: string; onClose: () => void; children: ReactNode }) {
  const ref = useRef<HTMLDivElement>(null);
  const close = useRef(onClose);
  close.current = onClose;
  useEffect(() => {
    const previous = document.activeElement as HTMLElement | null;
    ref.current?.focus();
    const key = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !e.defaultPrevented && !typingIn(e.target)) close.current();
    };
    window.addEventListener("keydown", key);
    return () => {
      window.removeEventListener("keydown", key);
      previous?.focus?.();
    };
  }, []);
  return (
    <div className="scrim">
      <div className="panel" role="dialog" aria-modal="true" aria-label={title} tabIndex={-1} ref={ref}>
        <div className="panel-head">
          <h2>{title}</h2>
          <button type="button" className="icon-button" onClick={onClose} aria-label="Close">
            <Icon name="close" />
          </button>
        </div>
        <div className="panel-body">{children}</div>
      </div>
    </div>
  );
}

/** A one-line answer to a press: `Sent`, or what went wrong. */
export function Result({ result }: { result: { ok: boolean; text: string } | null }) {
  if (!result) return null;
  return (
    <span className={result.ok ? "ok" : "error"} role={result.ok ? "status" : "alert"}>
      {result.text}
    </span>
  );
}
