// Buttons, badges and the small marks that carry state. Ported from Qubit's controls.tsx and
// re-skinned with the Rex canvas: the ink pill is primary, the tinted pill secondary, and only
// destructive actions and badges carry colour.
import { forwardRef, useEffect, useRef, useState, type ButtonHTMLAttributes, type ReactNode } from "react";
import { Icon, type IconName } from "./icons/Icon.tsx";
import { Tooltip } from "./overlay.tsx";

export type Tone = "primary" | "secondary" | "danger";

interface ButtonProps extends ButtonHTMLAttributes<HTMLButtonElement> {
  tone?: Tone;
  icon?: IconName;
  /** Shows a spinner in place of the icon, disables the button and sets aria-busy. */
  busy?: boolean;
  size?: "row" | "pill" | "chip";
  block?: boolean;
}

export const Button = forwardRef<HTMLButtonElement, ButtonProps>(function Button(
  { tone = "secondary", icon, busy, size = "row", block, className, children, disabled, type = "button", ...rest },
  ref,
) {
  const cls = ["btn", `btn-${tone}`, size !== "row" ? `btn-${size}` : "", block ? "btn-block" : "", busy ? "is-busy" : "", className ?? ""]
    .filter(Boolean)
    .join(" ");
  const iconSize = size === "pill" ? 16 : size === "chip" ? 12 : 14;
  return (
    <button ref={ref} type={type} className={cls} disabled={disabled || busy} aria-busy={busy || undefined} {...rest}>
      {busy ? <Spinner size={iconSize - 1} /> : icon ? <Icon name={icon} size={iconSize} /> : null}
      {children != null ? <span>{children}</span> : null}
    </button>
  );
});

/** A round icon-only button. The label is required: it is the button's accessible name and tooltip. */
export const IconButton = forwardRef<HTMLButtonElement, ButtonHTMLAttributes<HTMLButtonElement> & { icon: IconName; label: string; small?: boolean; tip?: boolean }>(
  function IconButton({ icon, label, small, tip = true, className, type = "button", ...rest }, ref) {
    const btn = (
      <button ref={ref} type={type} className={`icon-btn ${small ? "is-small" : ""} ${className ?? ""}`} aria-label={label} {...rest}>
        <Icon name={icon} size={small ? 13 : 15} />
      </button>
    );
    return tip ? <Tooltip label={label}>{btn}</Tooltip> : btn;
  },
);

export type BadgeTone = "green" | "red" | "orange" | "yellow" | "violet" | "grey";

/** A solid, vibrant status or role badge. Its text is upper case; pass it that way. */
export function Badge({ tone, icon, children }: { tone: BadgeTone; icon?: IconName; children: ReactNode }) {
  return (
    <span className={`badge badge-${tone}`}>
      {icon ? <Icon name={icon} size={11} stroke={2.2} /> : null}
      {children}
    </span>
  );
}

export type StateTone = "ok" | "wait" | "err" | "info" | "idle";

const DOT: Record<StateTone, string> = {
  ok: "var(--ok-dot)",
  wait: "var(--wait-dot)",
  err: "var(--err-dot)",
  info: "var(--info-dot)",
  idle: "var(--ink-faint)",
};

/**
 * A workload's state: a quiet pill with a coloured dot, or an icon in the dot's place. `live` is
 * work under way: a small ring that turns stands where the dot would.
 */
export function StatePill({ tone, label, icon, live, quiet }: { tone: StateTone; label: string; icon?: IconName; live?: boolean; quiet?: boolean }) {
  return (
    <span className={`state ${live ? "is-live" : ""} ${quiet ? "is-quiet" : ""}`} style={{ ["--dot" as string]: DOT[tone] }}>
      {icon ? <Icon name={icon} size={12} stroke={2} /> : <span className={live ? "state-ring" : "state-dot"} aria-hidden="true" />}
      {label}
    </span>
  );
}

export function Dot({ tone }: { tone: StateTone }) {
  return <span className="dot" style={{ ["--dot" as string]: DOT[tone] }} aria-hidden="true" />;
}

export function Chip({ children, icon }: { children: ReactNode; icon?: IconName }) {
  return (
    <span className="chip">
      {icon ? <Icon name={icon} size={12} /> : null}
      {children}
    </span>
  );
}

/** The first `max` chips, then a "+N" chip whose tooltip lists the rest. Never wraps a row. */
export function Chips({ items, max = 3 }: { items: string[]; max?: number }) {
  const shown = items.slice(0, max);
  const rest = items.slice(max);
  return (
    <span className="chips">
      {shown.map((t) => (
        <Chip key={t}>{t}</Chip>
      ))}
      {rest.length ? (
        <Tooltip label={rest.join(", ")}>
          <span className="chip" tabIndex={0}>
            +{rest.length}
          </span>
        </Tooltip>
      ) : null}
    </span>
  );
}

export function MonoPill({ children }: { children: ReactNode }) {
  return <span className="mono-pill">{children}</span>;
}

export function Kbd({ children }: { children: ReactNode }) {
  return <kbd className="kbd">{children}</kbd>;
}

// No blue among them. The mail templates draw the same initials: keep `quark-mail`'s list in step.
const AVATAR_COLORS = ["#9b4f96", "#2f8f3a", "#986d18", "#c56a1c", "#8f55d0", "#11836b", "#b34d6b"];

/** Qubit's colour pick: a wrapping 31× hash of the name's bytes. */
export function avatarColor(name: string): string {
  let h = 7;
  for (const b of new TextEncoder().encode(name)) {
    h = (Math.imul(h, 31) + b) >>> 0;
  }
  return AVATAR_COLORS[h % AVATAR_COLORS.length];
}

export function initials(name: string): string {
  return (
    name
      .split(/[\s@._-]+/)
      .filter(Boolean)
      .slice(0, 2)
      .map((s) => s[0].toUpperCase())
      .join("") || "?"
  );
}

/**
 * A person: their picture when they have one, else their initials on a colour picked from `seed`
 * (the username), so a renamed person keeps their colour. The initials stay until the picture has
 * loaded, and come back if it fails.
 */
export function Avatar({ name, seed, src, size = 26 }: { name: string; seed?: string; src?: string | null; size?: number }) {
  // The source that loaded, and the one that failed: a new `src` starts over without an effect.
  const [loaded, setLoaded] = useState<string | null>(null);
  const [failed, setFailed] = useState<string | null>(null);
  const shown = !!src && loaded === src;
  return (
    <span
      className={`avatar ${shown ? "has-picture" : ""}`}
      style={{ width: size, height: size, fontSize: Math.round(size * 0.4), background: shown ? undefined : avatarColor(seed ?? name) }}
      aria-hidden="true"
    >
      {shown ? null : initials(name)}
      {src && failed !== src ? (
        <img className="avatar-img" src={src} alt="" draggable={false} decoding="async" onLoad={() => setLoaded(src)} onError={() => setFailed(src)} />
      ) : null}
    </span>
  );
}

export function Spinner({ size = 13, label = "Loading" }: { size?: number; label?: string }) {
  return <span className="spinner" style={{ width: size, height: size }} role="status" aria-label={label} />;
}

/** Copies `text`; the button turns green and says "Copied" for a moment. */
export function CopyButton({ text, label = "Copy", size = "row", tone = "secondary" }: { text: string; label?: string; size?: "row" | "chip"; tone?: Tone }) {
  const [done, setDone] = useState<"ok" | "failed" | null>(null);
  const timer = useRef<number | undefined>(undefined);
  useEffect(() => () => window.clearTimeout(timer.current), []);
  const copy = async () => {
    const ok = await copyText(text);
    setDone(ok ? "ok" : "failed");
    window.clearTimeout(timer.current);
    timer.current = window.setTimeout(() => setDone(null), 1600);
  };
  return (
    <Button tone={done === "ok" ? "secondary" : tone} size={size} icon={done === "ok" ? "check" : "copy"} onClick={copy} className={done === "ok" ? "btn-done" : ""} aria-live="polite">
      {done === "ok" ? "Copied" : done === "failed" ? "Copy failed" : label}
    </Button>
  );
}

/** Writes to the clipboard, falling back to a hidden textarea where the API is not allowed. */
export async function copyText(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    try {
      const ta = document.createElement("textarea");
      ta.value = text;
      ta.setAttribute("readonly", "");
      ta.style.position = "fixed";
      ta.style.opacity = "0";
      document.body.appendChild(ta);
      ta.select();
      const ok = document.execCommand("copy");
      ta.remove();
      return ok;
    } catch {
      return false;
    }
  }
}
