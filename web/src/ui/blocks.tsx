// Pieces the resource pages share, kept in the kit so no page styles its own: the state for a part
// of the server that is switched off, a list of cards that makes one clear choice, code annotated
// line by line, a chain of stages, and a value that must be copied whole on its own line.
import { useRef, type CSSProperties, type ReactNode } from "react";
import { ApiError } from "../api/client.ts";
import { Avatar } from "./controls.tsx";
import { Icon, type IconName } from "./icons/Icon.tsx";
import "./blocks.css";

// ------------------------------------------------------------------------------- PartOff

/** The server runs without the part that serves this route (`not_configured`, 501). */
export function isPartOff(e: unknown): e is ApiError {
  return e instanceof ApiError && e.code === "not_configured";
}

/**
 * A part of the server that is switched off. It is a state the server is allowed to be in, not a
 * failure: no red and no retry. It says what is missing in the server's own words, and the hint
 * (who can switch it on) as the server wrote it.
 */
export function PartOff({ title, error, compact }: { title: string; error: unknown; compact?: boolean }) {
  const message = error instanceof ApiError ? error.message : "This server does not offer this part.";
  const hint = error instanceof ApiError && error.hint ? error.hint : "Whoever runs the server switches its parts on in its configuration.";
  return (
    <div className={`part-off ${compact ? "is-compact" : ""}`} role="status">
      <span className="part-off-icon" aria-hidden="true">
        <Icon name="plug-off" size={19} />
      </span>
      <div className="part-off-title">{title}</div>
      <div className="part-off-line">
        {message} {hint}
      </div>
    </div>
  );
}

// ------------------------------------------------------------------------------- Notice

/** One sentence about the page as a whole (at a limit, read only), with an optional action. */
export function Notice({ tone = "info", icon, children, action }: { tone?: "info" | "wait"; icon?: IconName; children: ReactNode; action?: ReactNode }) {
  return (
    <div className={`notice is-${tone}`} role="status">
      <span className="notice-icon">
        <Icon name={icon ?? (tone === "wait" ? "alert-triangle" : "info-circle")} size={14} />
      </span>
      <span className="notice-body">{children}</span>
      {action ? <span className="notice-action">{action}</span> : null}
    </div>
  );
}

// ------------------------------------------------------------------------------- PersonChips

/** People picked for something (who may open a service), each removable. */
export function PersonChips({ people, onRemove }: { people: string[]; onRemove?: (username: string) => void }) {
  return (
    <div className="person-chips">
      {people.map((u) => (
        <span key={u} className="person-chip">
          <Avatar name={u} seed={u} size={20} />
          <span>{u}</span>
          {onRemove ? (
            <button type="button" className="icon-btn is-small" aria-label={`Remove ${u}`} onClick={() => onRemove(u)}>
              <Icon name="x" size={12} />
            </button>
          ) : (
            <span style={{ width: 6 }} />
          )}
        </span>
      ))}
    </div>
  );
}

// ------------------------------------------------------------------------------- ChoiceList

export interface Choice<T extends string> {
  value: T;
  title: string;
  desc?: string;
  icon?: IconName;
  /** Shown instead of being choosable, with one line that says why. */
  disabled?: string | false;
}

/**
 * One clear choice among a few, as cards: an icon, a title and one line, a radio on the right.
 * What the chosen option needs next (`children`) opens inside its card. Arrow keys move the choice.
 */
export function ChoiceList<T extends string>({
  label,
  value,
  options,
  onChange,
  children,
  row,
}: {
  label: string;
  value: T;
  options: Choice<T>[];
  onChange: (v: T) => void;
  /** The chosen option's details, drawn inside its card. */
  children?: ReactNode;
  /** Side by side instead of stacked, for two or three short options without details. */
  row?: boolean;
}) {
  const root = useRef<HTMLDivElement>(null);
  const enabled = options.filter((o) => !o.disabled);
  const move = (d: number) => {
    const i = enabled.findIndex((o) => o.value === value);
    const next = enabled[(i + d + enabled.length) % enabled.length];
    if (next) {
      onChange(next.value);
      requestAnimationFrame(() => root.current?.querySelector<HTMLElement>(".choice.is-on .choice-head")?.focus());
    }
  };
  return (
    <div
      ref={root}
      role="radiogroup"
      aria-label={label}
      className={`choices ${row ? "is-row" : ""}`}
      onKeyDown={(e) => {
        if ((e.target as HTMLElement).closest(".choice-body")) {
          return;
        }
        if (e.key === "ArrowDown" || e.key === "ArrowRight") {
          e.preventDefault();
          move(1);
        } else if (e.key === "ArrowUp" || e.key === "ArrowLeft") {
          e.preventDefault();
          move(-1);
        }
      }}
    >
      {options.map((o) => {
        const on = o.value === value;
        return (
          <div key={o.value} className={`choice ${on ? "is-on" : ""} ${o.disabled ? "is-disabled" : ""}`}>
            <button
              type="button"
              role="radio"
              aria-checked={on}
              aria-disabled={o.disabled ? true : undefined}
              disabled={!!o.disabled}
              tabIndex={on || (!enabled.some((x) => x.value === value) && o === enabled[0]) ? 0 : -1}
              className="choice-head"
              onClick={() => onChange(o.value)}
            >
              {o.icon ? (
                <span className="choice-icon">
                  <Icon name={o.icon} size={17} />
                </span>
              ) : null}
              <span className="choice-text">
                <span className="choice-title">{o.title}</span>
                {o.disabled ? <span className="choice-why">{o.disabled}</span> : o.desc ? <span className="choice-desc">{o.desc}</span> : null}
              </span>
              <span className="choice-radio" aria-hidden="true">
                {on ? <Icon name="check" size={11} stroke={2.6} /> : null}
              </span>
            </button>
            {on && children ? <div className="choice-body">{children}</div> : null}
          </div>
        );
      })}
    </div>
  );
}

// ------------------------------------------------------------------------------- AnnotatedCode

export interface CodeNote {
  /** 1-based line. */
  line: number;
  message: string;
  tone?: "err" | "warn";
}

/**
 * Code with its line numbers, each note drawn under the line it is about. Used to show a pasted
 * manifest with every problem next to the line that causes it.
 */
export function AnnotatedCode({ code, notes, label, maxHeight }: { code: string; notes: CodeNote[]; label: string; maxHeight?: number }) {
  const lines = code.replace(/\n$/, "").split("\n");
  const byLine = new Map<number, CodeNote[]>();
  for (const n of notes) {
    const at = Math.min(Math.max(1, n.line), lines.length);
    byLine.set(at, [...(byLine.get(at) ?? []), n]);
  }
  return (
    <div className="annotated" role="region" aria-label={label} tabIndex={0} style={maxHeight ? { maxHeight } : undefined}>
      <div className="annotated-inner">
        {lines.map((text, i) => {
          const here = byLine.get(i + 1) ?? [];
          const tone = here.some((n) => (n.tone ?? "err") === "err") ? "is-err" : here.length ? "is-warn" : "";
          return (
            <Line key={i} n={i + 1} text={text} tone={tone}>
              {here.map((n, k) => (
                <div key={k} className={`annotated-note ${(n.tone ?? "err") === "err" ? "is-err" : "is-warn"}`}>
                  <Icon name={(n.tone ?? "err") === "err" ? "alert-triangle" : "info-circle"} size={13} />
                  <span>{n.message}</span>
                </div>
              ))}
            </Line>
          );
        })}
      </div>
    </div>
  );
}

function Line({ n, text, tone, children }: { n: number; text: string; tone: string; children?: ReactNode }) {
  return (
    <>
      <span className={`annotated-num ${tone}`} aria-hidden="true">
        {n}
      </span>
      <span className={`annotated-line ${tone}`}>{text || " "}</span>
      {children}
    </>
  );
}

// ------------------------------------------------------------------------------- Chain

export interface ChainStage {
  key: string;
  /** The dot's colour: a status token like `var(--ok-dot)`. */
  dot?: string;
  items: ReactNode;
}

/** Stages in order on one rail, each stage's items side by side under its dot. */
export function Chain({ stages, label }: { stages: ChainStage[]; label: string }) {
  return (
    <ol className="chain" aria-label={label}>
      {stages.map((s) => (
        <li key={s.key} className="chain-stage">
          <span className="chain-rail" aria-hidden="true">
            <span className="chain-dot" style={{ "--dot": s.dot } as CSSProperties} />
          </span>
          <div className="chain-items">{s.items}</div>
        </li>
      ))}
    </ol>
  );
}

// ------------------------------------------------------------------------------- ValueLine

/** A URL, digest or command on its own full-width line, with its actions (copy, open) at the end. */
export function ValueLine({ icon, children, actions, label }: { icon?: IconName; children: ReactNode; actions?: ReactNode; label?: string }) {
  return (
    <div className="value-line" aria-label={label}>
      {icon ? (
        <span className="value-line-icon">
          <Icon name={icon} size={14} />
        </span>
      ) : null}
      <span className="value-line-text">{children}</span>
      {actions ? <span className="value-line-actions">{actions}</span> : null}
    </div>
  );
}

export function ValueLines({ children }: { children: ReactNode }) {
  return <div className="value-lines">{children}</div>;
}
