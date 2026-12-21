// Form state with the validation rules every form follows:
// - each field is checked in the browser with the server's own rules (lib/validation.ts);
// - a required field stays quiet until it has been left or the form submitted, while a value that
//   is actually wrong speaks as soon as it is typed;
// - submit is disabled while anything is wrong, so a wrong value is never sent;
// - the server's `violations` land under the fields they name, and anything left over (or an error
//   with no violations) goes in the red line under the form.
import { useCallback, useMemo, useRef, useState } from "react";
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
    onBlur: () => setTouched((t) => (t[k] ? t : { ...t, [k]: true })),
    error: errorOf(k),
  });

  const valid = Object.keys(problems).length === 0;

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
    initialRef.current = next;
    setValues(next);
    setTouched({});
    setSubmitted(false);
    setServer({ fields: {}, line: null });
  };

  return { values, set, field, errorOf, valid, busy, submitted, submit, reset, serverLine: server.line, setServerLine: (line: string | null) => setServer((s) => ({ ...s, line })) };
}
