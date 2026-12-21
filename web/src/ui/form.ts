// Form state with the validation rules every form follows:
// - each field is checked in the browser with the server's own rules (lib/validation.ts);
// - a required field stays quiet until it has been left or the form submitted, while a value that
//   is actually wrong speaks as soon as it is typed;
// - submit is disabled while anything is wrong, so a wrong value is never sent;
// - the server's `violations` land under the fields they name, and anything left over (or an error
//   with no violations) goes in the red line under the form.
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { ApiError, errorMessage, isAbort } from "../api/client.ts";
import type { Violation } from "../api/types.ts";

/** A rule returns the error sentence, or null when the value is fine. */
export type Rule<V, K extends keyof V> = (value: V[K], values: V) => string | null;
export type Rules<V> = { [K in keyof V]?: Rule<V, K> };

export interface ServerErrors<K extends string> {
  fields: Partial<Record<K, string>>;
  /** The line under the form, or null when every problem has a field to sit under. */
  line: string | null;
}

/**
 * Sorts a failed request's violations onto the form's fields. `paths` names the server path each
 * field is sent as (`cpu` → `resources.cpu`); a field without one is sent under its own name.
 */
/** Sorts violations onto fields by path; what matches no field is returned as `rest`. */
export function sortViolations<K extends string>(violations: Violation[], keys: readonly K[], paths: Partial<Record<K, string>> = {}): { fields: Partial<Record<K, string>>; rest: string[] } {
  const fields: Partial<Record<K, string>> = {};
  const rest: string[] = [];
  for (const v of violations) {
    const key = keys.find((k) => {
      const path = paths[k] ?? k;
      return v.field === path || v.field.startsWith(`${path}.`) || v.field.startsWith(`${path}[`);
    });
    if (key && !fields[key]) {
      fields[key] = v.message;
    } else if (!key) {
      rest.push(v.message);
    }
  }
  return { fields, rest };
}

/**
 * Sorts a failed request's violations onto the form's fields. `paths` names the server path each
 * field is sent as (`cpu` → `resources.cpu`); a field without one is sent under its own name.
 */
export function mapViolations<K extends string>(error: unknown, keys: readonly K[], paths: Partial<Record<K, string>> = {}): ServerErrors<K> {
  if (!(error instanceof ApiError) || error.violations.length === 0) {
    return { fields: {}, line: error ? errorMessage(error) + (error instanceof ApiError && error.hint ? ` ${error.hint}` : "") : null };
  }
  const { fields, rest } = sortViolations(error.violations, keys, paths);
  return { fields, line: rest.length ? rest.join(" ") : null };
}

// ------------------------------------------------------------------------------------- Presses

// A field left by pressing something else must not put its error on the page while the button is
// still down. The line it adds moves everything under the field, the release lands on something
// else, and the click is lost: "Forgot password?" under an empty field could not be clicked.
// So what a blur shows waits until the press is over and its click has been delivered.
let pressed = false;
const waiting = new Set<() => void>();

function flush() {
  if (pressed) {
    return;
  }
  const run = [...waiting];
  waiting.clear();
  for (const fn of run) {
    fn();
  }
}

function release() {
  pressed = false;
  if (waiting.size) {
    // The click comes in the same task as the release, so a timer runs after it.
    setTimeout(flush, 0);
  }
}

if (typeof window !== "undefined") {
  const press = (e: Event) => {
    // Only the main button makes a click. A press that opens the context menu may never be released.
    if ((e as MouseEvent).button === 0) {
      pressed = true;
    }
  };
  window.addEventListener("pointerdown", press, true);
  window.addEventListener("mousedown", press, true);
  for (const type of ["pointerup", "mouseup", "pointercancel", "dragend", "contextmenu", "keydown"]) {
    window.addEventListener(type, release, true);
  }
  // Not captured: a field's own blur passes the window on its way down, and is not the window's.
  window.addEventListener("blur", release);
}

/**
 * Runs `fn` now, or once the press in progress is over and its click delivered. Use it for what a
 * blur puts on the page. When it waits, it returns a way to call it off; null when it ran at once.
 */
export function afterPress(fn: () => void): (() => void) | null {
  if (!pressed) {
    fn();
    return null;
  }
  waiting.add(fn);
  return () => {
    waiting.delete(fn);
  };
}

function isEmpty(v: unknown): boolean {
  return v === "" || v === null || v === undefined || (Array.isArray(v) && v.length === 0);
}

export interface FormOptions<V> {
  initial: V;
  rules?: Rules<V>;
  /** Fields that must not be empty, and the sentence that says so. */
  required?: Partial<Record<keyof V, string>>;
  /** Server paths for fields whose name differs from the request's. */
  paths?: Partial<Record<keyof V & string, string>>;
}

export interface FieldBinding<T> {
  value: T;
  onChange: (value: T) => void;
  onBlur: () => void;
  error: string | null;
}

export function useForm<V extends Record<string, unknown>>({ initial, rules = {}, required = {}, paths = {} }: FormOptions<V>) {
  type K = keyof V & string;
  const [values, setValues] = useState<V>(initial);
  const [touched, setTouched] = useState<Partial<Record<K, boolean>>>({});
  const [submitted, setSubmitted] = useState(false);
  const [server, setServer] = useState<ServerErrors<K>>({ fields: {}, line: null });
  const [busy, setBusy] = useState(false);
  const initialRef = useRef(initial);
  const keys = useMemo(() => Object.keys(initial) as K[], [initial]);
  // Blurs still waiting for a press to end. A reset, or the form going away, calls them off.
  const pending = useRef(new Set<() => void>());
  const callOff = useCallback(() => {
    for (const cancel of pending.current) {
      cancel();
    }
    pending.current.clear();
  }, []);
  useEffect(() => callOff, [callOff]);

  /** Every field's current problem, shown or not. */
  const problems = useMemo(() => {
    const out: Partial<Record<K, { error: string; required: boolean }>> = {};
    for (const k of keys) {
      const v = values[k];
      const req = (required as Record<string, string | undefined>)[k];
      if (req && isEmpty(v)) {
        out[k] = { error: req, required: true };
        continue;
      }
      const rule = (rules as Record<string, Rule<V, K> | undefined>)[k];
      const e = rule ? rule(v as V[K], values) : null;
      if (e) {
        out[k] = { error: e, required: false };
      }
    }
    return out;
  }, [keys, values, rules, required]);

  /** The error to show under a field now. */
  const errorOf = useCallback(
    (k: K): string | null => {
      const p = problems[k];
      if (p) {
        const changed = values[k] !== initialRef.current[k];
        // A missing value waits for blur or submit; a wrong value speaks as soon as it is typed.
        if (p.required ? touched[k] || submitted : changed || touched[k] || submitted) {
          return p.error;
        }
        return null;
      }
      return server.fields[k] ?? null;
    },
    [problems, server, touched, submitted, values],
  );

  const set = useCallback(<F extends K>(k: F, v: V[F]) => {
    setValues((prev) => ({ ...prev, [k]: v }));
    // Editing a field answers the server's complaint about it.
    setServer((s) => (s.fields[k] ? { ...s, fields: { ...s.fields, [k]: undefined } } : s));
  }, []);

  const field = <F extends K>(k: F): FieldBinding<V[F]> => ({
    value: values[k],
    onChange: (v) => set(k, v),
    onBlur: () => {
      let cancel: (() => void) | null = null;
      cancel = afterPress(() => {
        if (cancel) {
          pending.current.delete(cancel);
        }
        setTouched((t) => (t[k] ? t : { ...t, [k]: true }));
      });
      if (cancel) {
        pending.current.add(cancel);
      }
    },
    error: errorOf(k),
  });

  const valid = Object.keys(problems).length === 0;

  /** Whether any of these fields has a problem, shown or not: one step of a longer form. */
  const wrong = (ks: readonly K[]): boolean => ks.some((k) => problems[k] !== undefined);

  /** Lets these fields speak, as leaving each of them would: what "Next" does for its own step. */
  const touch = (ks: readonly K[]) => setTouched((t) => (ks.every((k) => t[k]) ? t : { ...t, ...Object.fromEntries(ks.map((k) => [k, true])) }));

  /**
   * Runs `send` when every field is fine. A failure maps onto the fields and the form's line; an
   * abort (the form went away) is ignored. Returns whether `send` succeeded.
   */
  const submit = async (send: (values: V) => Promise<void>): Promise<boolean> => {
    setSubmitted(true);
    if (!valid || busy) {
      return false;
    }
    setBusy(true);
    setServer({ fields: {}, line: null });
    try {
      await send(values);
      return true;
    } catch (e) {
      if (!isAbort(e)) {
        setServer(mapViolations(e, keys, paths as Partial<Record<K, string>>));
      }
      return false;
    } finally {
      setBusy(false);
    }
  };

  const reset = (next: V = initialRef.current) => {
    callOff();
    initialRef.current = next;
    setValues(next);
    setTouched({});
    setSubmitted(false);
    setServer({ fields: {}, line: null });
  };

  return {
    values,
    set,
    field,
    errorOf,
    valid,
    wrong,
    touch,
    busy,
    submitted,
    submit,
    reset,
    serverFields: server.fields,
    serverLine: server.line,
    setServerLine: (line: string | null) => setServer((s) => ({ ...s, line })),
  };
}
