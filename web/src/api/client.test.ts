import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ApiError, SESSION_ENDED, api, apiUrl, errorMessage, isAbort, splitLines, streamLines } from "./client.ts";

/** Resolves with the error a request failed with, and fails the test if it succeeded. */
function failure(p: Promise<unknown>): Promise<ApiError> {
  return p.then(
    () => {
      throw new Error("The request was expected to fail.");
    },
    (e: unknown) => e as ApiError,
  );
}

function json(status: number, body: unknown, headers: Record<string, string> = {}) {
  return new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json", ...headers } });
}

describe("apiUrl", () => {
  it("repeats arrays and skips empty values", () => {
    expect(apiUrl("/jobs", { state: ["queued", "running"], name: "", all: false, user: null, limit: 50, x: undefined })).toBe("/api/v1/jobs?state=queued&state=running&limit=50");
    expect(apiUrl("/info")).toBe("/api/v1/info");
  });
});

describe("api", () => {
  const fetchMock = vi.fn<typeof fetch>();
  beforeEach(() => {
    vi.stubGlobal("fetch", fetchMock);
    document.cookie = "quark_csrf=tok123";
  });
  afterEach(() => {
    fetchMock.mockReset();
    vi.unstubAllGlobals();
    document.cookie = "quark_csrf=; expires=Thu, 01 Jan 1970 00:00:00 GMT";
  });

  it("parses the error envelope into a typed error with violations", async () => {
    fetchMock.mockResolvedValue(
      json(422, {
        error: {
          code: "validation_failed",
          message: "the job spec needs fixing",
          hint: "fix the fields",
          retryable: false,
          request_id: "req-1",
          violations: [{ field: "resources.memory", code: "memory_required", message: "Say how much memory." }],
        },
      }),
    );
    const err = await failure(api("/jobs", { method: "POST", body: {} }));
    expect(err).toBeInstanceOf(ApiError);
    expect(err.status).toBe(422);
    expect(err.code).toBe("validation_failed");
    // Messages read as sentences even when the server sends a fragment.
    expect(err.message).toBe("The job spec needs fixing.");
    expect(err.hint).toBe("Fix the fields.");
    expect(err.requestId).toBe("req-1");
    expect(err.violationFor("resources")?.message).toBe("Say how much memory.");
    expect(err.violationFor("resources.memory")?.code).toBe("memory_required");
    expect(err.violationFor("image")).toBeUndefined();
  });

  it("falls back to the status when the body is not the envelope", async () => {
    fetchMock.mockResolvedValue(new Response("<html>Bad gateway</html>", { status: 502 }));
    const err = await failure(api("/queue"));
    expect(err.code).toBe("unavailable");
    expect(err.retryable).toBe(true);
    expect(err.message).toMatch(/did not answer/);
    expect(err.hint).toMatch(/Try again/);
  });

  it("reads Retry-After", async () => {
    fetchMock.mockResolvedValue(json(429, { error: { code: "rate_limited", message: "Slow down.", retryable: true } }, { "Retry-After": "12" }));
    const err = await failure(api("/jobs"));
    expect(err.retryAfter).toBe(12);
  });

  it("turns a network failure into a sentence that says what to do", async () => {
    fetchMock.mockRejectedValue(new TypeError("Failed to fetch"));
    const err = await failure(api("/jobs"));
    expect(err).toBeInstanceOf(ApiError);
    expect(err.code).toBe("network");
    expect(errorMessage(err)).toMatch(/Check your connection/);
  });

  it("keeps a line that is already in words, and has a fallback for everything else", () => {
    expect(errorMessage("That username or password is not right.")).toBe("That username or password is not right.");
    expect(errorMessage(new Error("boom"))).toMatch(/Something went wrong/);
    expect(errorMessage("  ")).toMatch(/Something went wrong/);
    expect(errorMessage(null)).toMatch(/Something went wrong/);
  });

  it("lets an abort through untouched", async () => {
    fetchMock.mockRejectedValue(new DOMException("The operation was aborted.", "AbortError"));
    const err = await failure(api("/jobs"));
    expect(isAbort(err)).toBe(true);
  });

  it("sends the CSRF header on unsafe methods only, and the idempotency key", async () => {
    fetchMock.mockImplementation(async () => json(200, { ok: true }));
    await api("/jobs");
    await api("/jobs", { method: "POST", body: { name: "a" }, idempotencyKey: "k1" });
    const [, get] = fetchMock.mock.calls[0];
    const [, post] = fetchMock.mock.calls[1];
    expect((get!.headers as Record<string, string>)["X-Quark-CSRF"]).toBeUndefined();
    expect((post!.headers as Record<string, string>)["X-Quark-CSRF"]).toBe("tok123");
    expect((post!.headers as Record<string, string>)["Idempotency-Key"]).toBe("k1");
    expect(post!.body).toBe('{"name":"a"}');
  });

  it("sends raw bytes as they are, with their own type", async () => {
    fetchMock.mockImplementation(async () => json(200, { ok: true }));
    const picture = new Blob([new Uint8Array([0x52, 0x49, 0x46, 0x46])], { type: "image/webp" });
    await api("/users/ada/avatar", { method: "PUT", raw: picture });
    await api("/users/ada/avatar", { method: "PUT", raw: new Blob([new Uint8Array([1])]) });
    const [, typed] = fetchMock.mock.calls[0];
    const [, untyped] = fetchMock.mock.calls[1];
    expect(typed!.body).toBe(picture);
    expect((typed!.headers as Record<string, string>)["Content-Type"]).toBe("image/webp");
    expect((typed!.headers as Record<string, string>)["X-Quark-CSRF"]).toBe("tok123");
    expect((untyped!.headers as Record<string, string>)["Content-Type"]).toBe("application/octet-stream");
  });

  it("sends the token of the cookie bound to this host when there is one", async () => {
    // Over HTTPS the dashboard's cookies carry the __Host- prefix. A page on a neighbouring
    // hostname can plant the plain name for the shared domain; it must not be the one sent.
    const cookies = vi.spyOn(document, "cookie", "get").mockReturnValue("quark_csrf=planted; __Host-quark_csrf=bound");
    fetchMock.mockImplementation(async () => json(200, { ok: true }));
    await api("/jobs", { method: "POST", body: {} });
    cookies.mockRestore();
    const [, post] = fetchMock.mock.calls[0];
    expect((post!.headers as Record<string, string>)["X-Quark-CSRF"]).toBe("bound");
  });

  it("returns null for an empty body", async () => {
    fetchMock.mockResolvedValue(new Response(null, { status: 204 }));
    expect(await api("/tokens/t1", { method: "DELETE" })).toBeNull();
  });

  it("says so when a success body can't be read", async () => {
    fetchMock.mockResolvedValue(new Response("not json", { status: 200 }));
    const err = await failure(api("/jobs"));
    expect(err.code).toBe("internal");
    expect(err.hint).toMatch(/Reload/);
  });

  it("ends the session on a 401, except from the routes that answer the sign-in screen", async () => {
    const ended = vi.fn();
    window.addEventListener(SESSION_ENDED, ended);
    fetchMock.mockImplementation(async () => json(401, { error: { code: "unauthenticated", message: "Sign in.", retryable: false } }));
    await api("/auth/login", { method: "POST", body: {} }).catch(() => undefined);
    await api("/auth/me").catch(() => undefined);
    expect(ended).not.toHaveBeenCalled();
    await api("/jobs").catch(() => undefined);
    expect(ended).toHaveBeenCalledTimes(1);
    window.removeEventListener(SESSION_ENDED, ended);
  });
});

describe("streamLines", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("joins lines split across chunks and keeps a last line without a newline", async () => {
    const enc = new TextEncoder();
    const body = new ReadableStream<Uint8Array>({
      start(c) {
        c.enqueue(enc.encode("one\ntw"));
        c.enqueue(enc.encode("o\r\nthr"));
        c.enqueue(enc.encode("ee"));
        c.close();
      },
    });
    vi.stubGlobal("fetch", vi.fn(async () => new Response(body, { status: 200 })));
    const got: string[][] = [];
    await streamLines("/jobs/j1/logs", { onLines: (l) => got.push(l) });
    expect(got.flat()).toEqual(["one", "two", "three"]);
  });

  it("rejects with the typed error when the stream can't start", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => json(404, { error: { code: "not_found", message: "No such job.", retryable: false } })));
    const err = await failure(streamLines("/jobs/nope/logs", { onLines: () => undefined }));
    expect(err.code).toBe("not_found");
  });
});

describe("splitLines", () => {
  it("returns complete lines and the unfinished rest", () => {
    expect(splitLines("a\nb\r\nc")).toEqual({ lines: ["a", "b"], partial: "c" });
    expect(splitLines("")).toEqual({ lines: [], partial: "" });
  });
});
