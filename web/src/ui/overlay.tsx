// Our own menu, submenu, tooltip, modal and toast, ported from Qubit's overlay.tsx. Never the
// browser's select, confirm, alert or title tooltip. Added here: a modal that animates out as well
// as in, a confirm dialog, menu typeahead and Home/End.
import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type CSSProperties,
  type ReactElement,
  type ReactNode,
  type RefObject,
} from "react";
import { createPortal } from "react-dom";
import { Icon, type IconName } from "./icons/Icon.tsx";

const MARGIN = 8;

// ------------------------------------------------------------------------------------------ Menu

function useAnchoredPosition(anchor: RefObject<HTMLElement | null>, panel: RefObject<HTMLElement | null>, open: boolean, align: "start" | "end") {
  const [pos, setPos] = useState<{ top: number; left: number } | null>(null);
  const place = useCallback(() => {
    const a = anchor.current?.getBoundingClientRect();
    const p = panel.current;
    if (!a || !p) {
      return;
    }
    const w = p.offsetWidth;
    const h = p.offsetHeight;
    let left = align === "end" ? a.right - w : a.left;
    left = Math.min(Math.max(MARGIN, left), window.innerWidth - w - MARGIN);
    let top = a.bottom + 6;
    if (top + h > window.innerHeight - MARGIN && a.top - h - 6 > MARGIN) {
      top = a.top - h - 6;
    }
    setPos({ top, left });
  }, [anchor, panel, align]);

  useLayoutEffect(() => {
    if (!open) {
      setPos(null);
      return;
    }
    place();
    window.addEventListener("resize", place);
    window.addEventListener("scroll", place, true);
    // A panel that takes its width after it opens (a picker as wide as its field) is placed again,
    // so a menu aligned to its trigger's end never runs off the screen.
    const ro = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(() => place());
    if (ro && panel.current) {
      ro.observe(panel.current);
    }
    return () => {
      window.removeEventListener("resize", place);
      window.removeEventListener("scroll", place, true);
      ro?.disconnect();
    };
  }, [open, place]);
  return pos;
}

function items(root: HTMLElement | null) {
  return root ? Array.from(root.querySelectorAll<HTMLElement>("[role^=menuitem]:not([aria-disabled=true])")) : [];
}

function menuKeys(e: React.KeyboardEvent, root: HTMLElement | null) {
  const list = items(root);
  if (!list.length) {
    return;
  }
  const i = list.indexOf(document.activeElement as HTMLElement);
  if (e.key === "ArrowDown" || e.key === "ArrowUp") {
    e.preventDefault();
    const d = e.key === "ArrowDown" ? 1 : -1;
    list[(i + d + list.length) % list.length].focus();
  } else if (e.key === "Home" || e.key === "End") {
    e.preventDefault();
    list[e.key === "Home" ? 0 : list.length - 1].focus();
  } else if (e.key.length === 1 && /\S/.test(e.key) && !e.metaKey && !e.ctrlKey && !(e.target instanceof HTMLInputElement)) {
    // Typeahead: jump to the next item starting with the letter.
    const k = e.key.toLowerCase();
    const order = [...list.slice(i + 1), ...list.slice(0, i + 1)];
    order.find((el) => (el.textContent ?? "").trim().toLowerCase().startsWith(k))?.focus();
  }
}

/**
 * One row is lit at a time, and only the one being pointed at: the pointer takes the keyboard's
 * place on the row it is over, so a row the keys had reached does not stay lit beside it. Not
 * while a filter is being typed into, which keeps the keys.
 */
function followPointer(e: React.PointerEvent<HTMLElement>) {
  if (e.pointerType !== "mouse" || document.activeElement instanceof HTMLInputElement) {
    return;
  }
  const row = (e.target as Element).closest<HTMLElement>("[role^=menuitem]:not([aria-disabled=true])");
  if (row && row !== document.activeElement && e.currentTarget.contains(row)) {
    row.focus({ preventScroll: true });
  }
}

export interface MenuProps {
  anchor: RefObject<HTMLElement | null>;
  open: boolean;
  onClose: () => void;
  width?: number;
  /** In place of `width`: as wide as its longest row, and never narrower than this. */
  minWidth?: number;
  align?: "start" | "end";
  label: string;
  /** Focus the first item on open. Off for menus that focus their own search. */
  autoFocus?: boolean;
  children: ReactNode;
}

export function Menu({ anchor, open, onClose, width, minWidth, align = "start", label, autoFocus = true, children }: MenuProps) {
  const panel = useRef<HTMLDivElement>(null);
  const pos = useAnchoredPosition(anchor, panel, open, align);

  useEffect(() => {
    if (!open) {
      return;
    }
    const down = (e: PointerEvent) => {
      const t = e.target as Element;
      if (panel.current?.contains(t) || anchor.current?.contains(t) || t.closest?.(".menu-flyout")) {
        return;
      }
      onClose();
    };
    const key = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.stopPropagation();
        onClose();
        anchor.current?.focus();
      } else if (e.key === "Tab") {
        onClose();
      }
    };
    document.addEventListener("pointerdown", down);
    document.addEventListener("keydown", key);
    return () => {
      document.removeEventListener("pointerdown", down);
      document.removeEventListener("keydown", key);
    };
  }, [open, onClose, anchor]);

  useEffect(() => {
    if (open && pos && autoFocus) {
      const list = items(panel.current);
      (list.find((el) => el.getAttribute("aria-checked") === "true") ?? list[0])?.focus({ preventScroll: true });
    }
    // Only when the menu first lands, not on every reposition.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, pos !== null, autoFocus]);

  if (!open) {
    return null;
  }
  return createPortal(
    <div
      ref={panel}
      role="menu"
      aria-label={label}
      className={`menu ${pos ? "is-placed" : ""}`}
      style={{ ...(minWidth === undefined ? { width: width ?? 232 } : { width: "max-content", minWidth }), top: pos?.top ?? -9999, left: pos?.left ?? -9999 }}
      onKeyDown={(e) => menuKeys(e, panel.current)}
      onPointerMove={followPointer}
    >
      {children}
    </div>,
    document.body,
  );
}

/** A menu that owns its trigger's open state. */
export function useMenu() {
  const anchor = useRef<HTMLButtonElement>(null);
  const [open, setOpen] = useState(false);
  const close = useCallback(() => setOpen(false), []);
  const toggle = useCallback(() => setOpen((o) => !o), []);
  return { anchor, open, close, toggle, setOpen };
}

export interface OptionProps {
  icon?: IconName;
  iconColor?: string;
  title: string;
  /** A short value at the row's end: a unit's example, a username, a date. Never a sentence. */
  hint?: ReactNode;
  selected?: boolean;
  disabled?: boolean;
  onSelect: () => void;
}

/** A choice: one line with an icon and its name, a short value at the end, a check on the chosen one. */
export function MenuOption({ icon, iconColor, title, hint, selected, disabled, onSelect }: OptionProps) {
  return (
    <button
      type="button"
      role="menuitemradio"
      aria-checked={!!selected}
      aria-disabled={disabled || undefined}
      className="menu-option"
      onClick={() => !disabled && onSelect()}
    >
      {icon ? (
        <span className="menu-option-icon" style={iconColor ? { color: iconColor } : undefined}>
          <Icon name={icon} size={16} />
        </span>
      ) : null}
      <span className="menu-option-title">{title}</span>
      {hint ? <span className="menu-option-hint">{hint}</span> : null}
      <span className="menu-check" aria-hidden="true">
        {selected ? <Icon name="check" size={16} stroke={1.8} /> : null}
      </span>
    </button>
  );
}

/**
 * An action: one line, an icon, an optional value at its end (`detail`: an id, a count), cut with
 * an ellipsis where the menu is too narrow for it. `note` is a second line under the label, for
 * why the action is held back ("Mounted by 2 workloads"). Danger rows go last, in red.
 */
export function MenuRow({
  icon,
  label,
  detail,
  note,
  danger,
  disabled,
  onSelect,
}: {
  icon?: IconName;
  label: string;
  detail?: ReactNode;
  note?: ReactNode;
  danger?: boolean;
  disabled?: boolean;
  onSelect: () => void;
}) {
  return (
    <button
      type="button"
      role="menuitem"
      aria-disabled={disabled || undefined}
      className={`menu-row ${danger ? "is-danger" : ""} ${note ? "has-note" : ""}`}
      onClick={() => !disabled && onSelect()}
    >
      {icon ? <Icon name={icon} size={16} /> : null}
      {note ? (
        <span className="menu-row-text">
          <span>{label}</span>
          <span className="menu-row-note">{note}</span>
        </span>
      ) : (
        <span className="menu-row-label">{label}</span>
      )}
      {detail ? <span className="menu-row-detail">{detail}</span> : null}
    </button>
  );
}

export function MenuSeparator() {
  return <div className="menu-sep" role="separator" />;
}

export function MenuHeading({ children }: { children: ReactNode }) {
  return <div className="menu-heading">{children}</div>;
}

/** A row that opens a side panel: on hover with a mouse, on click or tap otherwise. */
export function Submenu({ icon, label, width = 220, children }: { icon?: IconName; label: string; width?: number; children: ReactNode }) {
  const trigger = useRef<HTMLButtonElement>(null);
  const panel = useRef<HTMLDivElement>(null);
  const [open, setOpen] = useState(false);
  const [pos, setPos] = useState<{ top: number; left: number; width?: number } | null>(null);
  const closeTimer = useRef<number | undefined>(undefined);

  useLayoutEffect(() => {
    if (!open) {
      setPos(null);
      return;
    }
    const a = trigger.current?.getBoundingClientRect();
    const p = panel.current;
    if (!a || !p) {
      return;
    }
    const menu = trigger.current?.closest(".menu")?.getBoundingClientRect() ?? a;
    const w = p.offsetWidth;
    let left = menu.right + 4;
    if (left + w > window.innerWidth - MARGIN) {
      left = menu.left - w - 4;
    }
    if (left < MARGIN) {
      // No room either side (a phone): stack it under the row, as wide as its menu.
      setPos({ top: a.bottom + 4, left: menu.left, width: menu.width });
      return;
    }
    setPos({ top: Math.min(a.top - 5, window.innerHeight - p.offsetHeight - MARGIN), left });
  }, [open]);

  useEffect(() => () => window.clearTimeout(closeTimer.current), []);

  // Touch fires pointerenter and then click; opening on enter would toggle it straight shut.
  const hoverOpen = (e: React.PointerEvent) => {
    if (e.pointerType === "mouse") {
      window.clearTimeout(closeTimer.current);
      setOpen(true);
    }
  };
  const hoverClose = (e: React.PointerEvent) => {
    if (e.pointerType === "mouse") {
      closeTimer.current = window.setTimeout(() => setOpen(false), 160);
    }
  };

  return (
    <div onPointerEnter={hoverOpen} onPointerLeave={hoverClose}>
      <button
        ref={trigger}
        type="button"
        role="menuitem"
        aria-haspopup="menu"
        aria-expanded={open}
        className={`menu-row ${open ? "is-open" : ""}`}
        onClick={() => setOpen((o) => !o)}
        onKeyDown={(e) => {
          if (e.key === "ArrowRight" || e.key === "Enter" || e.key === " ") {
            e.preventDefault();
            setOpen(true);
            requestAnimationFrame(() => items(panel.current)[0]?.focus());
          }
        }}
      >
        {icon ? <Icon name={icon} size={16} /> : null}
        <span className="menu-row-label">{label}</span>
        <Icon name="chevron-right" size={16} className="menu-row-chev" />
      </button>
      {open
        ? createPortal(
            <div
              ref={panel}
              role="menu"
              aria-label={label}
              className={`menu menu-flyout ${pos ? "is-placed" : ""}`}
              style={{ width: pos?.width ?? width, top: pos?.top ?? -9999, left: pos?.left ?? -9999 }}
              onPointerEnter={hoverOpen}
              onPointerLeave={hoverClose}
              onPointerMove={followPointer}
              onKeyDown={(e) => {
                if (e.key === "ArrowLeft" || e.key === "Escape") {
                  e.stopPropagation();
                  e.nativeEvent.stopImmediatePropagation();
                  setOpen(false);
                  trigger.current?.focus();
                } else {
                  menuKeys(e, panel.current);
                }
              }}
            >
              {children}
            </div>,
            document.body,
          )
        : null}
    </div>
  );
}

// ---------------------------------------------------------------------------------------- Tooltip

/**
 * Our own hint, on hover (after a beat) and on keyboard focus, portalled so nothing clips it.
 * `className` and `style` go on the box that wraps the child, for a child that has to fill it.
 * With nothing to say (`label` null or empty) no bubble shows, so a child can keep its wrapper
 * while what it says comes and goes.
 */
export function Tooltip({ label, children, delay = 350, className, style }: { label: ReactNode; children: ReactElement; delay?: number; className?: string; style?: CSSProperties }) {
  const wrap = useRef<HTMLSpanElement>(null);
  const timer = useRef<number | undefined>(undefined);
  const [at, setAt] = useState<{ x: number; y: number; below: boolean } | null>(null);
  const place = () => {
    const r = wrap.current?.getBoundingClientRect();
    if (r) {
      const below = r.top < 64;
      setAt({ x: r.left + r.width / 2, y: below ? r.bottom + 6 : r.top - 6, below });
    }
  };
  const show = (e: React.PointerEvent | React.FocusEvent) => {
    window.clearTimeout(timer.current);
    if (e.type === "focus") {
      // Only keyboard focus shows it; a click's focus should not.
      if ((e.target as HTMLElement).matches?.(":focus-visible")) {
        place();
      }
      return;
    }
    if ((e as React.PointerEvent).pointerType === "mouse") {
      timer.current = window.setTimeout(place, delay);
    }
  };
  const hide = () => {
    window.clearTimeout(timer.current);
    setAt(null);
  };
  useEffect(() => () => window.clearTimeout(timer.current), []);
  return (
    <span ref={wrap} className={`tip-anchor ${className ?? ""}`} style={style} onPointerEnter={show} onPointerLeave={hide} onFocus={show} onBlur={hide} onPointerDown={hide}>
      {children}
      {at && label != null && label !== false && label !== ""
        ? createPortal(
            <span role="tooltip" className={`tooltip ${at.below ? "is-below" : ""}`} style={{ left: Math.min(Math.max(at.x, 168), window.innerWidth - 168), top: at.y }}>
              {label}
            </span>,
            document.body,
          )
        : null}
    </span>
  );
}

// ------------------------------------------------------------------------------------------ Modal

export interface ModalProps {
  open: boolean;
  onClose: () => void;
  title?: string;
  /** The dialog's name for screen readers when the visible heading is inside the body. */
  srTitle?: string;
  line?: ReactNode;
  width?: number;
  children?: ReactNode;
  footer?: ReactNode;
  /** Keep the dialog open on Escape and outside clicks, while something is being saved. */
  locked?: boolean;
}

/** Stays mounted for the exit fade after `open` turns false. */
function usePresence(open: boolean, ms = 180): { mounted: boolean; shown: boolean } {
  const [mounted, setMounted] = useState(open);
  const [shown, setShown] = useState(false);
  useEffect(() => {
    if (open) {
      setMounted(true);
      const raf = requestAnimationFrame(() => requestAnimationFrame(() => setShown(true)));
      return () => cancelAnimationFrame(raf);
    }
    setShown(false);
    const t = window.setTimeout(() => setMounted(false), ms);
    return () => window.clearTimeout(t);
  }, [open, ms]);
  return { mounted, shown };
}

export function Modal({ open, onClose, title, srTitle, line, width = 420, children, footer, locked }: ModalProps) {
  const card = useRef<HTMLDivElement>(null);
  const { mounted, shown } = usePresence(open);
  const closeRef = useRef(onClose);
  closeRef.current = onClose;
  const lockedRef = useRef(locked);
  lockedRef.current = locked;
  const titleId = useRef(`m-${Math.random().toString(36).slice(2)}`).current;

  useEffect(() => {
    if (!open) {
      return;
    }
    const prev = document.activeElement as HTMLElement | null;
    const key = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !document.querySelector(".menu") && !lockedRef.current) {
        closeRef.current();
      }
      if (e.key === "Tab" && card.current) {
        trapTab(e, card.current);
      }
    };
    document.addEventListener("keydown", key);
    document.body.classList.add("has-modal");
    const raf = requestAnimationFrame(() => {
      const root = card.current;
      const first =
        root?.querySelector<HTMLElement>("[data-autofocus]") ??
        root?.querySelector<HTMLElement>("input:not([disabled]), textarea:not([disabled])") ??
        root?.querySelector<HTMLElement>("button:not(:disabled)");
      first?.focus();
    });
    return () => {
      cancelAnimationFrame(raf);
      document.removeEventListener("keydown", key);
      document.body.classList.remove("has-modal");
      prev?.focus?.({ preventScroll: true });
    };
  }, [open]);

  if (!mounted) {
    return null;
  }
  return createPortal(
    <div className={`modal-backdrop ${shown ? "is-shown" : ""}`} onPointerDown={(e) => e.target === e.currentTarget && !locked && onClose()}>
      <div
        ref={card}
        className="modal"
        role="dialog"
        aria-modal="true"
        aria-labelledby={title ? titleId : undefined}
        aria-label={title ? undefined : srTitle}
        style={{ width }}
      >
        {title ? (
          <div className="modal-head">
            <h2 id={titleId} className="modal-title">
              {title}
            </h2>
            {line ? <p className="modal-line">{line}</p> : null}
          </div>
        ) : null}
        {children ? <div className="modal-body">{children}</div> : null}
        {footer ? <div className="modal-foot">{footer}</div> : null}
      </div>
    </div>,
    document.body,
  );
}

function trapTab(e: KeyboardEvent, root: HTMLElement) {
  const list = Array.from(root.querySelectorAll<HTMLElement>("button:not(:disabled), input:not(:disabled), textarea:not(:disabled), a[href], [tabindex='0']"));
  if (!list.length) {
    return;
  }
  const first = list[0];
  const last = list[list.length - 1];
  if (e.shiftKey && document.activeElement === first) {
    e.preventDefault();
    last.focus();
  } else if (!e.shiftKey && document.activeElement === last) {
    e.preventDefault();
    first.focus();
  }
}

// ------------------------------------------------------------------------------------------ Toast

export interface ToastInput {
  message: string;
  kind?: "ok" | "error";
  action?: { label: string; onClick: () => void };
}

interface ToastData extends ToastInput {
  id: number;
}

const ToastContext = createContext<(t: ToastInput) => void>(() => {});

/** Toasts are for failures of things done in the background, and for undo. Success stays inline. */
export function useToast() {
  return useContext(ToastContext);
}

export function ToastProvider({ children }: { children: ReactNode }) {
  const [toast, setToast] = useState<ToastData | null>(null);
  const timer = useRef<number | undefined>(undefined);
  const show = useCallback((t: ToastInput) => {
    window.clearTimeout(timer.current);
    setToast({ ...t, id: Date.now() });
    timer.current = window.setTimeout(() => setToast(null), t.action ? 8000 : 5000);
  }, []);
  useEffect(() => () => window.clearTimeout(timer.current), []);
  return (
    <ToastContext.Provider value={show}>
      {children}
      {toast
        ? createPortal(
            <div key={toast.id} className="toast" role={toast.kind === "error" ? "alert" : "status"}>
              <span className={`toast-mark ${toast.kind === "error" ? "is-error" : ""}`}>
                <Icon name={toast.kind === "error" ? "alert-triangle" : "check"} size={12} stroke={2.2} />
              </span>
              <span className="toast-text">{toast.message}</span>
              {toast.action ? (
                <button
                  type="button"
                  className="btn btn-chip"
                  onClick={() => {
                    toast.action?.onClick();
                    setToast(null);
                  }}
                >
                  <span>{toast.action.label}</span>
                </button>
              ) : null}
              <button type="button" className="toast-close" aria-label="Dismiss" onClick={() => setToast(null)}>
                <Icon name="x" size={13} />
              </button>
            </div>,
            document.body,
          )
        : null}
    </ToastContext.Provider>
  );
}
