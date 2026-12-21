// The one way the dashboard talks to the server. Every call is same-origin under /api/v1 with the
// session cookie; unsafe methods carry the CSRF header the server asks for (docs/api.md, Signing
// in). Failures become an `ApiError` carrying the server's envelope, so forms can show each
// violation under its field and pages can say what to do next.
import type { ApiErrorBody, ErrorCode, Violation } from "./types.ts";

export const API_PREFIX = "/api/v1";

/** Fired when a signed-in request answers 401: the session provider drops the session. */
export const SESSION_ENDED = "quark:session-ended";

/** Codes the client adds for failures that never reached the server's error envelope. */
export type ClientCode = "network";

export class ApiError extends Error {
  readonly status: number;
  readonly code: ErrorCode | ClientCode;
  readonly hint: string | null;
  readonly retryable: boolean;
  readonly violations: Violation[];
  readonly requestId: string | null;
  /** Seconds the server asked us to wait, from `Retry-After`. */
  readonly retryAfter: number | null;

  constructor(
    status: number,
    body: Pick<ApiErrorBody, "message"> & Partial<Omit<ApiErrorBody, "code" | "message">> & { code: ErrorCode | ClientCode },
    retryAfter: number | null = null,
  ) {
    super(sentence(body.message));
    this.name = "ApiError";
    this.status = status;
    this.code = body.code;
    this.hint = body.hint ? sentence(body.hint) : null;
    this.retryable = body.retryable ?? false;
    this.violations = body.violations ?? [];
    this.requestId = body.request_id ?? null;
    this.retryAfter = retryAfter;
  }

  /** The violation for one field, or for any field under it (`resources` matches `resources.cpu`). */
  violationFor(field: string): Violation | undefined {
    return this.violations.find((v) => v.field === field) ?? this.violations.find((v) => v.field.startsWith(`${field}.`) || v.field.startsWith(`${field}[`));
  }
}

const STATUS_CODES: Record<number, ErrorCode> = {
  400: "invalid_request",
  401: "unauthenticated",
  403: "forbidden",
  404: "not_found",
  409: "conflict",
  413: "invalid_request",
  415: "invalid_request",
  422: "validation_failed",
  429: "rate_limited",
  501: "not_configured",
  502: "unavailable",
  503: "unavailable",
  504: "unavailable",
};

// A 401 from these answers the screen that asked (a wrong password, a used invite, nobody signed
// in yet). It is not a session that ended under a signed-in page.
const NO_SESSION_END = [/^\/auth\/(login|setup|me|logout|invites|device$|device\/token)/, /^\/info$/];

export interface RequestOptions {
  method?: "GET" | "POST" | "PUT" | "PATCH" | "DELETE";
  body?: unknown;
  query?: Record<string, string | number | boolean | string[] | null | undefined>;
  signal?: AbortSignal;
  /** Bytes sent as they are, with the blob's type, in place of a JSON `body`. */
  raw?: Blob;
  /** Sent as `Idempotency-Key` so a retried create returns the first result instead of a second thing. */
  idempotencyKey?: string;
  headers?: Record<string, string>;
}

/** Builds `/api/v1<path>?query`, repeating array values (`state=queued&state=running`). */
export function apiUrl(path: string, query?: RequestOptions["query"]): string {
  const params = new URLSearchParams();
  for (const [k, v] of Object.entries(query ?? {})) {
    if (v === undefined || v === null || v === "" || v === false) {
      continue;
    }
    for (const one of Array.isArray(v) ? v : [v]) {
      params.append(k, String(one));
    }
  }
  const qs = params.toString();
  return `${API_PREFIX}${path}${qs ? `?${qs}` : ""}`;
}

/** The value of a readable cookie, or null. */
export function readCookie(name: string): string | null {
  for (const part of document.cookie.split(";")) {
    const [k, ...rest] = part.trim().split("=");
    if (k === name) {
      return decodeURIComponent(rest.join("="));
    }
  }
  return null;
}

function headersFor(method: string, opts: RequestOptions): Record<string, string> {
  const headers: Record<string, string> = { Accept: "application/json", ...opts.headers };
  if (method !== "GET") {
    // The server checks this against the session's token on every unsafe method. Over HTTPS the
    // cookie that carries it is bound to this host (`__Host-`), so that one is read first: a
    // page on a neighbouring hostname can plant the plain name, never the bound one.
    const csrf = readCookie("__Host-quark_csrf") ?? readCookie("quark_csrf");
    if (csrf) {
      headers["X-Quark-CSRF"] = csrf;
    }
  }
  if (opts.raw) {
    headers["Content-Type"] = opts.raw.type || "application/octet-stream";
  } else if (opts.body !== undefined) {
    headers["Content-Type"] = "application/json";
  }
  if (opts.idempotencyKey) {
    headers["Idempotency-Key"] = opts.idempotencyKey;
  }
  return headers;
}

async function send(path: string, opts: RequestOptions): Promise<Response> {
  const method = opts.method ?? "GET";
  try {
    return await fetch(apiUrl(path, opts.query), {
      method,
      headers: headersFor(method, opts),
      body: opts.raw ?? (opts.body === undefined ? undefined : JSON.stringify(opts.body)),
      credentials: "same-origin",
      signal: opts.signal,
    });
  } catch (e) {
    if (isAbort(e)) {
      throw e;
    }
    throw new ApiError(0, {
      code: "network",
      message: "Can't reach Quark. Check your connection, then try again.",
      retryable: true,
    });
  }
}

/** Turns a failed response into an `ApiError`, reading the envelope when there is one. */
export async function errorFrom(res: Response, path: string): Promise<ApiError> {
  const retryAfterRaw = res.headers.get("Retry-After");
  const retryAfter = retryAfterRaw && /^\d+$/.test(retryAfterRaw) ? Number(retryAfterRaw) : null;
  let err: ApiError | null = null;
  try {
    const parsed = (await res.json()) as { error?: ApiErrorBody };
    if (parsed?.error && typeof parsed.error.message === "string" && typeof parsed.error.code === "string") {
      err = new ApiError(res.status, parsed.error, retryAfter);
    }
  } catch {
    // Not JSON: a proxy's error page or an empty body. Fall back to the status below.
  }
  if (!err) {
    const code = STATUS_CODES[res.status] ?? "internal";
    const unreachable = res.status === 502 || res.status === 504;
    err = new ApiError(
      res.status,
      {
        code,
        message: unreachable ? "Quark did not answer. It may be restarting." : `The server answered with an error (${res.status}).`,
        hint: unreachable ? "Try again in a moment." : undefined,
        retryable: code === "unavailable" || code === "rate_limited",
      },
      retryAfter,
    );
  }
  if (res.status === 401 && !NO_SESSION_END.some((re) => re.test(path))) {
    window.dispatchEvent(new Event(SESSION_ENDED));
  }
  return err;
}

/** Calls the API and returns the parsed JSON body (`null` for an empty one, like 204). */
export async function api<T>(path: string, opts: RequestOptions = {}): Promise<T> {
  const res = await send(path, opts);
  if (!res.ok) {
    throw await errorFrom(res, path);
  }
  const text = await res.text();
  if (!text) {
    return null as T;
  }
  try {
    return JSON.parse(text) as T;
  } catch {
    throw new ApiError(res.status, { code: "internal", message: "The server sent an answer the dashboard could not read.", hint: "Reload the page. If it keeps happening, the server and the dashboard may be on different versions." });
  }
}

/**
 * Reads a streamed text body line by line, as `GET /jobs/{job}/logs?follow=true` sends it. Calls
 * `onLines` with each batch of complete lines. Resolves when the stream ends; rejects with an
 * `ApiError` on a failed response, or with an AbortError when `signal` aborts.
 */
export async function streamLines(path: string, opts: RequestOptions & { onLines: (lines: string[]) => void }): Promise<void> {
  const res = await send(path, { ...opts, headers: { ...opts.headers, Accept: "text/plain" } });
  if (!res.ok) {
    throw await errorFrom(res, path);
  }
  if (!res.body) {
    const text = await res.text();
    opts.onLines(splitLines(text).lines);
    return;
  }
  const reader = res.body.getReader();
  const decoder = new TextDecoder();
  let rest = "";
  for (;;) {
    const { value, done } = await reader.read();
    if (done) {
      break;
    }
    const { lines, partial } = splitLines(rest + decoder.decode(value, { stream: true }));
    rest = partial;
    if (lines.length) {
      opts.onLines(lines);
    }
  }
  rest += decoder.decode();
  if (rest) {
    opts.onLines([rest]);
  }
}

/** Splits text into complete lines and the unfinished remainder after the last newline. */
export function splitLines(text: string): { lines: string[]; partial: string } {
  const parts = text.split("\n");
  const partial = parts.pop() ?? "";
  return { lines: parts.map((l) => (l.endsWith("\r") ? l.slice(0, -1) : l)), partial };
}

export function isAbort(e: unknown): boolean {
  return e instanceof DOMException && e.name === "AbortError";
}

/**
 * One sentence for any failure: the server's message, a line already put into words (a form's
 * `serverLine`), or a plain fallback for anything else.
 */
export function errorMessage(e: unknown): string {
  if (e instanceof ApiError) {
    return e.message;
  }
  if (typeof e === "string" && e.trim()) {
    return e;
  }
  return "Something went wrong. Try again.";
}

/** A fresh key for `Idempotency-Key`. */
export function newIdempotencyKey(): string {
  return typeof crypto !== "undefined" && "randomUUID" in crypto ? crypto.randomUUID() : `${Date.now()}-${Math.random().toString(36).slice(2)}`;
}

function sentence(s: string): string {
  const t = s.trim();
  if (!t) {
    return t;
  }
  const first = t[0].toUpperCase() + t.slice(1);
  return /[.!?]$/.test(first) ? first : `${first}.`;
}
