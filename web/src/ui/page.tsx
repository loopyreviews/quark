// The page frame, ported from Qubit's page.tsx: the shared header every page opens with, flat
// cards, sections, setting rows, link rows, empty and error states, and skeleton bones.
import type { CSSProperties, ReactNode } from "react";
import { ApiError, errorMessage } from "../api/client.ts";
import { linkClick } from "../router.ts";
import { Button } from "./controls.tsx";
import { Icon, type IconName } from "./icons/Icon.tsx";

/**
 * The one page header: the title as the page's only `h1`, the main action on the right of the same
 * line. It sits outside any loading state, so the title never flashes.
 */
export function PageHeader({
  title,
  back,
  lead,
  children,
}: {
  title: ReactNode;
  /** Where the back arrow goes, and its label for screen readers. */
  back?: { href: string; label: string };
  /** Marks before the title, such as a state pill. */
  lead?: ReactNode;
  /** The page's actions, right-aligned. */
  children?: ReactNode;
}) {
  return (
    <header className="page-header">
      <div className="page-title-wrap">
        {back ? (
          <a href={back.href} className="icon-btn page-back" aria-label={back.label} onClick={(e) => linkClick(e, back.href)}>
            <Icon name="arrow-left" size={15} />
          </a>
        ) : null}
        <h1 className="page-title">{title}</h1>
        {lead}
      </div>
      {children ? <div className="page-actions">{children}</div> : null}
    </header>
  );
}

export function Page({ children }: { children: ReactNode }) {
  return <div className="page">{children}</div>;
}

export function Card({ children, pad, clip, className, style }: { children: ReactNode; pad?: boolean; clip?: boolean; className?: string; style?: CSSProperties }) {
  return (
    <div className={`card ${pad ? "card-pad" : ""} ${clip ? "is-clip" : ""} ${className ?? ""}`} style={style}>
      {children}
    </div>
  );
}

/** A section under the page header: a smaller heading, an optional action, then its content. */
export function Section({ title, action, children, id }: { title?: ReactNode; action?: ReactNode; children: ReactNode; id?: string }) {
  return (
    <section className="section" id={id} aria-label={typeof title === "string" ? title : undefined}>
      {title || action ? (
        <div className="section-head">
          {title ? <h2 className="section-title">{title}</h2> : <span />}
          {action}
        </div>
      ) : null}
      {children}
    </section>
  );
}

/** One setting: its name and one line of why on the left, a compact control on the right. */
export function SettingRow({ name, why, children, top, inline }: { name: string; why?: ReactNode; children: ReactNode; top?: boolean; inline?: boolean }) {
  return (
    <div className={`setting ${top ? "is-top" : ""}`}>
      <div className="setting-label">
        <span className="setting-name">{name}</span>
        {why ? <span className="setting-why">{why}</span> : null}
      </div>
      <div className={`setting-control ${inline ? "is-row" : ""}`}>{children}</div>
    </div>
  );
}

export function Settings({ children }: { children: ReactNode }) {
  return <div className="settings">{children}</div>;
}

/** A definition list of plain values. */
export function Kv({ items }: { items: [ReactNode, ReactNode][] }) {
  return (
    <dl className="kv">
      {items.map(([k, v], i) => (
        <div key={i} style={{ display: "contents" }}>
          <dt>{k}</dt>
          <dd>{v}</dd>
        </div>
      ))}
    </dl>
  );
}

export function Rows({ children, label }: { children: ReactNode; label?: string }) {
  return (
    <div className="rows" role="list" aria-label={label}>
      {children}
    </div>
  );
}

/**
 * A list row that leads with its name. With `href` the whole row is a link and ends in a chevron;
 * `end` holds its state and figures, and `mine` marks rows that belong to the person looking.
 */
export function Row({
  href,
  lead,
  name,
  line,
  sub,
  end,
  mine,
  chevron = !!href,
  onClick,
}: {
  href?: string;
  lead?: ReactNode;
  name: ReactNode;
  /** Marks right after the name, on its line. */
  line?: ReactNode;
  sub?: ReactNode;
  end?: ReactNode;
  mine?: boolean;
  chevron?: boolean;
  onClick?: () => void;
}) {
  const body = (
    <>
      {lead}
      <span className="row-main">
        <span className="row-line">
          <span className="row-name">{name}</span>
          {line}
        </span>
        {sub ? <span className="row-sub">{sub}</span> : null}
      </span>
      {end ? <span className="row-end">{end}</span> : null}
      {chevron ? <Icon name="chevron-right" size={14} className="row-chev" /> : null}
    </>
  );
  const cls = `row ${href || onClick ? "is-link" : ""} ${mine ? "is-mine" : ""}`;
  if (href) {
    return (
      <a role="listitem" href={href} className={cls} onClick={(e) => linkClick(e, href)}>
        {body}
      </a>
    );
  }
  if (onClick) {
    return (
      <button role="listitem" type="button" className={cls} onClick={onClick}>
        {body}
      </button>
    );
  }
  return (
    <div role="listitem" className={cls}>
      {body}
    </div>
  );
}

/** Nothing to show: an icon, one heading, one line, and the way forward. */
export function EmptyState({ icon, title, line, action, compact }: { icon?: IconName; title: string; line?: ReactNode; action?: ReactNode; compact?: boolean }) {
  return (
    <div className={`empty ${compact ? "is-compact" : ""}`}>
      {icon ? <Icon name={icon} size={22} className="empty-icon" /> : null}
      <div className="empty-title">{title}</div>
      {line ? <div className="empty-line">{line}</div> : null}
      {action ? <div className="empty-action">{action}</div> : null}
    </div>
  );
}

/**
 * A load that failed, inside the card it would have filled: what went wrong, what to do about it,
 * and a retry when trying again could help.
 */
export function ErrorState({ error, onRetry, title = "This didn't load", compact }: { error: unknown; onRetry?: () => void; title?: string; compact?: boolean }) {
  const hint = error instanceof ApiError ? error.hint : undefined;
  const retryable = !(error instanceof ApiError) || error.retryable || error.code === "network" || error.status >= 500;
  return (
    <EmptyState
      icon="alert-triangle"
      compact={compact}
      title={title}
      line={
        <>
          {errorMessage(error)}
          {hint ? <> {hint}</> : null}
        </>
      }
      action={
        onRetry && retryable ? (
          <Button icon="refresh" onClick={onRetry}>
            Try again
          </Button>
        ) : undefined
      }
    />
  );
}

/** A one-line failure under a form or a card. */
export function ErrorLine({ error }: { error: unknown }) {
  if (!error) {
    return null;
  }
  const hint = error instanceof ApiError ? error.hint : undefined;
  return (
    <p className="error-line" role="alert">
      {errorMessage(error)}
      {hint ? <span className="hint"> {hint}</span> : null}
    </p>
  );
}

export function Stats({ children, count }: { children: ReactNode; count: number }) {
  return (
    <div className="stats" style={{ "--stats-n": count } as CSSProperties}>
      {children}
    </div>
  );
}

export function Stat({ label, value, sub }: { label: string; value: ReactNode; sub?: ReactNode }) {
  return (
    <div className="stat">
      <span className="stat-label">{label}</span>
      <span className="stat-value">
        {value}
        {sub ? <span className="soft"> {sub}</span> : null}
      </span>
    </div>
  );
}

// ------------------------------------------------------------------------------------- Skeletons

export function Bone({ w, h = 12, round, style }: { w: number | string; h?: number; round?: boolean; style?: CSSProperties }) {
  return <span className={`bone ${round ? "is-round" : ""}`} style={{ width: w, height: h, ...style }} aria-hidden="true" />;
}

/** Placeholder rows shaped like a list of named rows with a figure at the end. */
export function RowsSkeleton({ rows = 5, lead = true, end = true }: { rows?: number; lead?: boolean; end?: boolean }) {
  return (
    <div className="rows" aria-busy="true" aria-label="Loading">
      {Array.from({ length: rows }, (_, i) => (
        <div key={i} className="skeleton-row">
          {lead ? <Bone w={22} h={22} round /> : null}
          <span style={{ display: "flex", flexDirection: "column", gap: 6, flex: 1 }}>
            <Bone w={`${38 + ((i * 17) % 30)}%`} />
            <Bone w={`${22 + ((i * 11) % 20)}%`} h={10} />
          </span>
          {end ? <Bone w={64} h={20} round /> : null}
        </div>
      ))}
    </div>
  );
}

export function StatsSkeleton({ count = 4 }: { count?: number }) {
  return (
    <Stats count={count}>
      {Array.from({ length: count }, (_, i) => (
        <div key={i} className="stat" aria-hidden="true">
          <Bone w={70} h={10} style={{ margin: "3px 0" }} />
          <Bone w={90} h={20} style={{ margin: "4px 0" }} />
        </div>
      ))}
    </Stats>
  );
}
