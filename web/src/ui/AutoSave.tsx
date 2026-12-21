// Controls that save themselves, for settings rows: no Save button. A text field saves when it is
// left or Enter is pressed, and only if its value changed and is valid; a picker or a switch saves
// the moment it changes. Progress shows on the control (a spinner, then a green check for a
// moment); only a failure gets words, under the field. Saves made through one queue run in order,
// so the last choice is the one that sticks.
import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { ApiError, errorMessage } from "../api/client.ts";
import { Switch, Picker, TextField, type PickerOption, type SaveMark } from "./fields.tsx";
import "./part2.css";

/** Runs saves one after another. Each call waits for the ones before it. */
export function useSaveQueue() {
  const tail = useRef<Promise<unknown>>(Promise.resolve());
  return useCallback(<T,>(fn: () => Promise<T>): Promise<T> => {
    const next = tail.current.then(fn, fn);
    tail.current = next.catch(() => undefined);
    return next;
  }, []);
}

/** The words for a failed save: the server's message and hint, or its first violation. */
export function saveError(e: unknown): string {
  if (e instanceof ApiError) {
    const v = e.violations[0]?.message;
    const text = v && v !== e.message ? v : e.message;
    return e.hint && !v ? `${text} ${e.hint}` : text;
  }
  return errorMessage(e);
}

/** A mark that shows "saved" for a moment and then goes back to idle. */
function useMark(): [SaveMark, (m: SaveMark) => void] {
  const [mark, setMark] = useState<SaveMark>("idle");
  const timer = useRef<number | undefined>(undefined);
  useEffect(() => () => window.clearTimeout(timer.current), []);
  const set = useCallback((m: SaveMark) => {
    window.clearTimeout(timer.current);
    setMark(m);
    if (m === "saved") {
      timer.current = window.setTimeout(() => setMark("idle"), 1500);
    }
  }, []);
  return [mark, set];
}

export interface AutoTextFieldProps {
  /** What the server holds now, as text. The field follows it while it is not being edited. */
  value: string;
  /** The error sentence for a draft, or null when it may be saved. */
  validate?: (draft: string) => string | null;
  /** Saves the draft. A rejection keeps the draft on screen with the reason under it. */
  save: (draft: string) => Promise<void>;
  label: string;
  showLabel?: boolean;
  mono?: boolean;
  placeholder?: string;
  suffix?: ReactNode;
  disabled?: boolean;
  inputMode?: "text" | "numeric" | "decimal";
  /** A secret: typed hidden, and never filled in by the browser. */
  secret?: boolean;
  className?: string;
  /** Hears every keystroke, and the value the field goes back to, for previews that follow typing. */
  onDraft?: (draft: string) => void;
}

export function AutoTextField({ value, validate, save, label, showLabel, mono, placeholder, suffix, disabled, inputMode, secret, className, onDraft }: AutoTextFieldProps) {
  const [draft, setDraft] = useState(value);
  const [editing, setEditing] = useState(false);
  const [serverError, setServerError] = useState<string | null>(null);
  const [mark, setMark] = useMark();

  // Follow the server's value while nobody is typing, so a live update shows.
  useEffect(() => {
    if (!editing && mark !== "saving") {
      setDraft(value);
      setServerError(null);
    }
  }, [value, editing, mark]);

  const draftRef = useRef(onDraft);
  draftRef.current = onDraft;
  useEffect(() => draftRef.current?.(draft), [draft]);

  const problem = draft !== value ? (validate?.(draft) ?? null) : null;

  const commit = async () => {
    // A wrong value is neither saved nor thrown away: it stays with its reason until it is put
    // right, or Escape brings the saved value back. So nothing under the field moves as it is
    // left, and a press on the control below still counts.
    if (problem) {
      return;
    }
    setEditing(false);
    if (draft === value) {
      return;
    }
    setMark("saving");
    setServerError(null);
    try {
      await save(draft);
      setMark("saved");
    } catch (e) {
      setMark("idle");
      setEditing(true);
      setServerError(saveError(e));
    }
  };

  return (
    <TextField
      label={showLabel ? label : undefined}
      aria-label={showLabel ? undefined : label}
      className={className}
      value={draft}
      mono={mono}
      placeholder={placeholder}
      suffix={suffix}
      disabled={disabled}
      inputMode={inputMode}
      type={secret ? "password" : undefined}
      autoComplete={secret ? "new-password" : undefined}
      mark={mark}
      error={problem ?? serverError}
      onChange={(v) => {
        setEditing(true);
        setServerError(null);
        setDraft(v);
      }}
      onFocus={() => setEditing(true)}
      onBlur={() => void commit()}
      onKeyDown={(e) => {
        if (e.key === "Enter") {
          (e.target as HTMLInputElement).blur();
        } else if (e.key === "Escape" && draft !== value) {
          e.stopPropagation();
          setDraft(value);
          setServerError(null);
        }
      }}
    />
  );
}

export interface AutoPickerProps<T extends string> {
  value: T;
  options: PickerOption<T>[];
  label: string;
  save: (v: T) => Promise<void>;
  disabled?: boolean;
  menuWidth?: number;
  align?: "start" | "end";
}

/** A picker that saves its choice at once; the chevron turns into the save mark. */
export function AutoPicker<T extends string>({ value, options, label, save, disabled, menuWidth, align = "end" }: AutoPickerProps<T>) {
  const [shown, setShown] = useState<T>(value);
  const [mark, setMark] = useMark();
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    if (mark !== "saving") {
      setShown(value);
    }
  }, [value, mark]);
  return (
    <Picker
      label={label}
      value={shown}
      options={options}
      disabled={disabled}
      menuWidth={menuWidth}
      align={align}
      mark={mark}
      error={error}
      onChange={async (v) => {
        if (v === shown) {
          return;
        }
        const before = shown;
        setShown(v);
        setError(null);
        setMark("saving");
        try {
          await save(v);
          setMark("saved");
        } catch (e) {
          setShown(before);
          setMark("idle");
          setError(saveError(e));
        }
      }}
    />
  );
}

/** A switch that saves at once and flips back, with the reason under it, if the save fails. */
export function AutoSwitch({ checked, label, save, disabled }: { checked: boolean; label: string; save: (v: boolean) => Promise<void>; disabled?: boolean }) {
  const [shown, setShown] = useState(checked);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    if (!busy) {
      setShown(checked);
    }
  }, [checked, busy]);
  return (
    <span className="auto-switch">
      <Switch
        checked={shown}
        label={label}
        disabled={disabled || busy}
        onChange={async (v) => {
          setShown(v);
          setBusy(true);
          setError(null);
          try {
            await save(v);
          } catch (e) {
            setShown(!v);
            setError(saveError(e));
          } finally {
            setBusy(false);
          }
        }}
      />
      {error ? (
        <span className="field-error" role="alert">
          {error}
        </span>
      ) : null}
    </span>
  );
}
