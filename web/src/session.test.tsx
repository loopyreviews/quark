import { render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { SessionProvider, useSession } from "./session.tsx";

function Show() {
  const { state } = useSession();
  if (state.status === "ready") {
    return <p>{`ready, ${state.me ? state.me.user.username : "nobody"}, setup ${state.info.setup_required}`}</p>;
  }
  return <p>{state.status}</p>;
}

function respond(routes: Record<string, [number, unknown]>) {
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string) => {
      const path = new URL(url, "http://localhost").pathname.replace("/api/v1", "");
      const [status, body] = routes[path] ?? [404, { error: { code: "not_found", message: "No such route.", retryable: false } }];
      return new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });
    }),
  );
}

const info = (setup: boolean) => ({ version: "0.1.0", setup_required: setup });

describe("SessionProvider", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("treats a fresh install as signed out, so the app can send the visitor to setup", async () => {
    respond({
      "/info": [200, info(true)],
      "/auth/me": [409, { error: { code: "setup_required", message: "Quark has no admin yet.", retryable: false } }],
    });
    render(
      <SessionProvider>
        <Show />
      </SessionProvider>,
    );
    await waitFor(() => expect(screen.getByText("ready, nobody, setup true")).toBeTruthy());
  });

  it("treats a missing session as signed out", async () => {
    respond({
      "/info": [200, info(false)],
      "/auth/me": [401, { error: { code: "unauthenticated", message: "Sign in to continue.", retryable: false } }],
    });
    render(
      <SessionProvider>
        <Show />
      </SessionProvider>,
    );
    await waitFor(() => expect(screen.getByText("ready, nobody, setup false")).toBeTruthy());
  });

  it("reports the server as down when it fails for any other reason", async () => {
    respond({
      "/info": [503, { error: { code: "unavailable", message: "Quark is restarting.", retryable: true } }],
      "/auth/me": [503, { error: { code: "unavailable", message: "Quark is restarting.", retryable: true } }],
    });
    render(
      <SessionProvider>
        <Show />
      </SessionProvider>,
    );
    await waitFor(() => expect(screen.getByText("down")).toBeTruthy());
  });
});
