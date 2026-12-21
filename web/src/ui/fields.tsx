// Inputs, ported from Qubit's fields.tsx. Every field is a vertical slot: the label, the control,
// then the error under it at the control's width. The slot owns that order so no field can put
// its error beside the input.
import {
  forwardRef,
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type InputHTMLAttributes,
  type ReactNode,
  type Ref,
} from "react";
import { Icon, type IconName } from "./icons/Icon.tsx";
import { Kbd, Spinner } from "./controls.tsx";
import { Menu, MenuOption } from "./overlay.tsx";

// ------------------------------------------------------------------------------------------ Slot

export interface FieldSlotProps {
  label?: string;
  hint?: ReactNode;
  /** Something to press that belongs to the field, like "Forgot password?". It stays when the field has an error. */
  action?: ReactNode;
  error?: string | null;
  /** The control's id, so the label points at it. */
  htmlFor?: string;
  errorId?: string;
  hintId?: string;
  className?: string;
  children: ReactNode;
}

/**
 * A label, the control, the hint, then the error. Always a column. An action sits at the end of the
 * label's line, and comes after the control in the markup so Tab reaches the control first.
 */
export function Field({ label, hint, action, error, htmlFor, errorId, hintId, className, children }: FieldSlotProps) {
  return (
    <div className={`field ${action ? "has-action" : ""} ${className ?? ""}`}>
      {label ? (
        <label className="field-label" htmlFor={htmlFor}>
          {label}
        </label>
      ) : null}
      {children}
      {hint && !error ? (
        <span className="field-hint" id={hintId}>
          {hint}
        </span>
      ) : null}
      {error ? (
        <span className="field-error" id={errorId} role="alert">
          {error}
        </span>
      ) : null}
      {action ? <span className="field-action">{action}</span> : null}
    </div>
  );
}

/** What a field shows at its right edge while it saves: a spinner, then a green check. */
export type SaveMark = "idle" | "saving" | "saved";

function Mark({ mark }: { mark?: SaveMark }) {
  if (mark === "saving") {
    return (
      <span className="field-mark" aria-label="Saving">
        <Spinner size={13} />
      </span>
    );
  }
  if (mark === "saved") {
    return (
      <span className="field-mark is-ok" aria-label="Saved">
        <Icon name="check" size={14} stroke={2.2} />
      </span>
    );
  }
  return null;
}

// ------------------------------------------------------------------------------------- TextField

export interface TextFieldProps extends Omit<InputHTMLAttributes<HTMLInputElement>, "onChange" | "value" | "size"> {
  label?: string;
  hint?: ReactNode;
  /** Something to press that belongs to the field. It stays when the field has an error. */
  action?: ReactNode;
  error?: string | null;
  value: string;
  onChange: (value: string) => void;
  /** Monospace for identifiers, images, quantities and commands. */
  mono?: boolean;
  icon?: IconName;
  suffix?: ReactNode;
  trailing?: ReactNode;
  mark?: SaveMark;
  className?: string;
}

export const TextField = forwardRef(function TextField(
  { label, hint, action, error, value, onChange, mono, icon, suffix, trailing, mark, className, id, disabled, ...rest }: TextFieldProps,
  ref: Ref<HTMLInputElement>,
) {
  const auto = useId();
  const inputId = id ?? auto;
  const errorId = `${inputId}-error`;
  const hintId = `${inputId}-hint`;
  return (
    <Field label={label} hint={hint} action={action} error={error} htmlFor={inputId} errorId={errorId} hintId={hintId} className={className}>
      <div className={`field-box ${error ? "is-invalid" : ""} ${disabled ? "is-disabled" : ""}`}>
        {icon ? <Icon name={icon} size={14} className="field-icon" /> : null}
        <input
          ref={ref}
          id={inputId}
          className={mono ? "mono" : undefined}
          value={value}
          disabled={disabled}
          spellCheck={mono ? false : undefined}
          autoCapitalize={mono ? "off" : undefined}
          autoCorrect={mono ? "off" : undefined}
          aria-invalid={error ? true : undefined}
          aria-describedby={error ? errorId : hint ? hintId : undefined}
          onChange={(e) => onChange(e.target.value)}
          {...rest}
        />
        {suffix ? <span className="field-suffix">{suffix}</span> : null}
        <Mark mark={mark} />
        {trailing}
      </div>
    </Field>
  );
});

/** A password field with a show or hide toggle at its right edge. */
export const PasswordField = forwardRef(function PasswordField(props: Omit<TextFieldProps, "type" | "trailing">, ref: Ref<HTMLInputElement>) {
  const [shown, setShown] = useState(false);
  return (
    <TextField
      ref={ref}
      {...props}
      type={shown ? "text" : "password"}
      trailing={
        <button
          type="button"
          className="field-trailing"
          aria-label={shown ? "Hide password" : "Show password"}
          aria-pressed={shown}
          onClick={() => setShown((s) => !s)}
        >
          <Icon name={shown ? "eye-off" : "eye"} size={14} />
        </button>
      }
    />
  );
});

export interface TextAreaProps {
  label?: string;
  /** The field's name where no label is drawn, as in a setting row that names it beside it. */
  "aria-label"?: string;
  hint?: ReactNode;
  error?: string | null;
  value: string;
  onChange: (value: string) => void;
  mono?: boolean;
  rows?: number;
  placeholder?: string;
  id?: string;
  name?: string;
  disabled?: boolean;
  onBlur?: () => void;
  className?: string;
}

export function TextArea({ label, "aria-label": ariaLabel, hint, error, value, onChange, mono, rows = 4, placeholder, id, name, disabled, onBlur, className }: TextAreaProps) {
  const auto = useId();
  const inputId = id ?? auto;
  const errorId = `${inputId}-error`;
  const hintId = `${inputId}-hint`;
  return (
    <Field label={label} hint={hint} error={error} htmlFor={inputId} errorId={errorId} hintId={hintId} className={className}>
      <div className={`field-box is-area ${error ? "is-invalid" : ""} ${disabled ? "is-disabled" : ""}`}>
        <textarea
          id={inputId}
          name={name}
          className={mono ? "mono" : undefined}
          rows={rows}
          value={value}
          placeholder={placeholder}
          disabled={disabled}
          spellCheck={mono ? false : undefined}
          aria-label={label ? undefined : ariaLabel}
          aria-invalid={error ? true : undefined}
          aria-describedby={error ? errorId : hint ? hintId : undefined}
          onChange={(e) => onChange(e.target.value)}
          onBlur={onBlur}
        />
      </div>
    </Field>
  );
}

// ------------------------------------------------------------------------------------ SearchField

export interface SearchFieldProps {
  value: string;
  onChange: (value: string) => void;
  /** Read out as the field's name; also the placeholder unless one is given. */
  label: string;
  placeholder?: string;
  /** A key that focuses it, shown at its right edge while it is empty. */
  shortcut?: string;
  autoFocus?: boolean;
  width?: number | string;
  className?: string;
  onKeyDown?: (e: React.KeyboardEvent<HTMLInputElement>) => void;
}

/** The one search field: filled, round, a magnifier at its left edge. Used in menus too. */
export const SearchField = forwardRef(function SearchField(
  { value, onChange, label, placeholder, shortcut, autoFocus, width, className, onKeyDown }: SearchFieldProps,
  ref: Ref<HTMLInputElement>,
) {
  return (
    <label className={`search ${className ?? ""}`} style={width !== undefined ? { width } : undefined}>
      <Icon name="search" size={14} className="search-icon" />
      <input
        ref={ref}
        type="search"
        value={value}
        aria-label={label}
        placeholder={placeholder ?? label}
        autoFocus={autoFocus}
        spellCheck={false}
        autoComplete="off"
        onChange={(e) => onChange(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Escape" && value) {
            e.stopPropagation();
            onChange("");
          }
          onKeyDown?.(e);
        }}
      />
      {shortcut && !value ? <Kbd>{shortcut}</Kbd> : null}
    </label>
  );
});

// ------------------------------------------------------------------------------------------ Picker

export interface PickerOption<T extends string> {
  value: T;
  title: string;
  /** A short value at the row's end: a unit's example, a username, a date. Never a sentence. */
  hint?: ReactNode;
  icon?: IconName;
  iconColor?: string;
}

export interface PickerProps<T extends string> {
  value: T;
  options: PickerOption<T>[];
  onChange: (value: T) => void;
  /** The control's name for screen readers, and its label when `showLabel` is set. */
  label: string;
  showLabel?: boolean;
  hint?: ReactNode;
  error?: string | null;
  compact?: boolean;
  /** A search field at the top of the menu, for long lists. */
  searchable?: boolean;
  menuWidth?: number;
  align?: "start" | "end";
  disabled?: boolean;
  mark?: SaveMark;
  className?: string;
}

/** A dropdown built from our menu: each option one line, an icon and its name. */
export function Picker<T extends string>({
  value,
  options,
  onChange,
  label,
  showLabel,
  hint,
  error,
  compact,
  searchable,
  menuWidth,
  align = "start",
  disabled,
  mark,
  className,
}: PickerProps<T>) {
  const anchor = useRef<HTMLButtonElement>(null);
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [width, setWidth] = useState<number | undefined>(undefined);
  const id = useId();
  const current = options.find((o) => o.value === value);

  useLayoutEffect(() => {
    if (open && anchor.current) {
      // At least as wide as the field; past that the longest row decides.
      setWidth(Math.max(anchor.current.offsetWidth, menuWidth ?? 160));
    }
    if (!open) {
      setQuery("");
    }
  }, [open, menuWidth]);

  const shown = useMemo(() => {
    const q = query.trim().toLowerCase();
    return q ? options.filter((o) => `${o.title} ${typeof o.hint === "string" ? o.hint : ""} ${o.value}`.toLowerCase().includes(q)) : options;
  }, [options, query]);

  const trigger = (
    <button
      ref={anchor}
      id={id}
      type="button"
      className={`picker ${compact ? "is-compact" : ""} ${open ? "is-open" : ""}`}
      aria-haspopup="menu"
      aria-expanded={open}
      aria-label={showLabel ? undefined : label}
      aria-invalid={error ? true : undefined}
      disabled={disabled}
      onClick={() => setOpen((o) => !o)}
      onKeyDown={(e) => {
        if (e.key === "ArrowDown" && !open) {
          e.preventDefault();
          setOpen(true);
        }
      }}
    >
      <span className="picker-value">
        {current?.icon ? (
          <span className="picker-icon" style={current.iconColor ? { color: current.iconColor } : undefined}>
            <Icon name={current.icon} size={14} />
          </span>
        ) : null}
        <span>{current?.title ?? "Choose"}</span>
      </span>
      {mark === "saving" ? (
        <Spinner size={13} />
      ) : mark === "saved" ? (
        <Icon name="check" size={14} stroke={2.2} className="field-ok" />
      ) : (
        <Icon name="chevron-down" size={14} className="picker-chev" />
      )}
    </button>
  );

  const menu = (
    <Menu anchor={anchor} open={open} onClose={() => setOpen(false)} minWidth={width ?? 160} align={align} label={label} autoFocus={!searchable}>
      {searchable ? (
        <div className="menu-search">
          <SearchField
            value={query}
            onChange={setQuery}
            label="Filter"
            autoFocus
            onKeyDown={(e) => {
              if (e.key === "ArrowDown") {
                e.preventDefault();
                (e.currentTarget.closest(".menu")?.querySelector("[role^=menuitem]") as HTMLElement | null)?.focus();
              } else if (e.key === "Enter" && shown.length) {
                e.preventDefault();
                onChange(shown[0].value);
                setOpen(false);
              }
            }}
          />
        </div>
      ) : null}
      {shown.map((o) => (
        <MenuOption
          key={o.value}
          icon={o.icon}
          iconColor={o.iconColor}
          title={o.title}
          hint={o.hint}
          selected={o.value === value}
          onSelect={() => {
            onChange(o.value);
            setOpen(false);
            anchor.current?.focus();
          }}
        />
      ))}
      {shown.length === 0 ? <div className="menu-empty">Nothing matches “{query.trim()}”.</div> : null}
    </Menu>
  );

  if (!showLabel && !hint && !error) {
    return (
      <div className={className}>
        {trigger}
        {menu}
      </div>
    );
  }
  return (
    <Field label={showLabel ? label : undefined} hint={hint} error={error} htmlFor={id} className={className}>
      {trigger}
      {menu}
    </Field>
  );
}

// --------------------------------------------------------------------------------------- Segmented

export interface SegmentedOption<T extends string> {
  value: T;
  label: string;
  icon?: IconName;
  count?: number;
}

export interface SegmentedProps<T extends string> {
  value: T;
  options: SegmentedOption<T>[];
  onChange: (value: T) => void;
  label: string;
  /** A card-coloured pill on the tint, for secondary switches; the default pill is ink. */
  quiet?: boolean;
  /** Stretch to the parent's width with equal tabs. */
  block?: boolean;
  className?: string;
}

/** A view switch: one pill slides (and resizes) to the chosen tab. Arrow keys move along it. */
export function Segmented<T extends string>({ value, options, onChange, label, quiet, block, className }: SegmentedProps<T>) {
  const root = useRef<HTMLDivElement>(null);
  const [geo, setGeo] = useState<{ x: number; w: number } | null>(null);
  const [fresh, setFresh] = useState(true);

  useLayoutEffect(() => {
    const measure = () => {
      const el = root.current?.querySelector<HTMLElement>(".segmented-tab.is-active");
      if (el && root.current) {
        // The tab's real box, to the fraction of a pixel: offsetLeft rounds, and a pill a third of
        // a pixel off its tab shows.
        const tab = el.getBoundingClientRect();
        const box = root.current.getBoundingClientRect();
        setGeo(tab.width ? { x: tab.left - box.left, w: tab.width } : { x: el.offsetLeft, w: el.offsetWidth });
      }
    };
    measure();
    const ro = new ResizeObserver(measure);
    if (root.current) {
      ro.observe(root.current);
    }
    return () => ro.disconnect();
  }, [value, options]);

  useEffect(() => {
    // The first placement lands without sliding in from the left edge.
    if (geo && fresh) {
      const raf = requestAnimationFrame(() => setFresh(false));
      return () => cancelAnimationFrame(raf);
    }
  }, [geo, fresh]);

  const move = (d: number) => {
    const i = options.findIndex((o) => o.value === value);
    const next = options[(i + d + options.length) % options.length];
    onChange(next.value);
    requestAnimationFrame(() => root.current?.querySelector<HTMLElement>(".segmented-tab.is-active")?.focus());
  };

  return (
    <div
      ref={root}
      role="tablist"
      aria-label={label}
      className={`segmented ${quiet ? "is-quiet" : ""} ${block ? "is-block" : ""} ${fresh ? "is-fresh" : ""} ${className ?? ""}`}
      style={geo ? ({ "--x": `${geo.x}px`, "--w": `${geo.w}px` } as React.CSSProperties) : undefined}
      onKeyDown={(e) => {
        if (e.key === "ArrowRight" || e.key === "ArrowLeft") {
          e.preventDefault();
          move(e.key === "ArrowRight" ? 1 : -1);
        }
      }}
    >
      {geo ? <span className="segmented-pill" aria-hidden="true" /> : null}
      {options.map((o) => {
        const active = o.value === value;
        return (
          <button
            key={o.value}
            type="button"
            role="tab"
            aria-selected={active}
            tabIndex={active ? 0 : -1}
            className={`segmented-tab ${active ? "is-active" : ""}`}
            onClick={() => onChange(o.value)}
          >
            {o.icon ? <Icon name={o.icon} size={13} /> : null}
            <span>{o.label}</span>
            {o.count !== undefined ? <span className="segmented-count">{o.count}</span> : null}
          </button>
        );
      })}
    </div>
  );
}

// ------------------------------------------------------------------------------ Switch and check

export function Switch({
  checked,
  onChange,
  label,
  disabled,
}: {
  checked: boolean;
  onChange: (checked: boolean) => void;
  label: string;
  disabled?: boolean;
}) {
  return <button type="button" role="switch" className="switch" aria-checked={checked} aria-label={label} disabled={disabled} onClick={() => onChange(!checked)} />;
}

/** Our own checkbox: a box, a title and an optional line under it. The whole row toggles. */
export function CheckRow({
  checked,
  onChange,
  title,
  desc,
  disabled,
}: {
  checked: boolean;
  onChange: (checked: boolean) => void;
  title: string;
  desc?: string;
  disabled?: boolean;
}) {
  return (
    <button type="button" role="checkbox" className="check" aria-checked={checked} disabled={disabled} onClick={() => onChange(!checked)}>
      <span className="check-box" aria-hidden="true">
        {checked ? <Icon name="check" size={12} stroke={2.6} /> : null}
      </span>
      <span className="check-text">
        <span>{title}</span>
        {desc ? <span className="check-desc">{desc}</span> : null}
      </span>
    </button>
  );
}
