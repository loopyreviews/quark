import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { Me } from "./api/types.ts";
import { SessionProvider, useSession } from "./session.tsx";

function Show() {
  const { state, signedIn } = useSession();
  if (state.status === "ready") {
    return (
      <>
        <p>{`ready, ${state.me ? state.me.user.username : "nobody"}, setup ${state.info.setup_required}`}</p>
        <p>{`pushes to ${state.info.registry?.push_host || "nowhere yet"}`}</p>
        <button onClick={() => signedIn({ user: { id: "u-1", username: "ada" } } as Me)}>sign in</button>
      </>
    );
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
  afterEach(() => {
    cleanup();
    vi.unstubAllGlobals();
  });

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

  it("asks the server about itself again once somebody signs in", async () => {
    const routes: Record<string, [number, unknown]> = {
      "/info": [200, { ...info(false), registry: { push_host: "", pull_host: "", insecure: false } }],
      "/auth/me": [401, { error: { code: "unauthenticated", message: "Sign in to continue.", retryable: false } }],
    };
    respond(routes);
    render(
      <SessionProvider>
        <Show />
      </SessionProvider>,
    );
    await waitFor(() => expect(screen.getByText("pushes to nowhere yet")).toBeTruthy());
    // The same question gets a fuller answer from a signed-in caller.
    routes["/info"] = [200, { ...info(false), registry: { push_host: "quark.example.com", pull_host: "registry.internal", insecure: false } }];
    fireEvent.click(screen.getByText("sign in"));
    await waitFor(() => expect(screen.getByText("pushes to quark.example.com")).toBeTruthy());
    expect(screen.getByText("ready, ada, setup false")).toBeTruthy();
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
