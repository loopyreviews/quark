/// <reference types="vitest/config" />
// The dashboard's build. In development `/api/v1` is served by the mock in `mock/`, which this
// config only loads for `vite` (serve); `vite build` never sees it, so no fixture reaches the
// bundle the server embeds. Set `QUARK_API` to a running server's origin to develop against it
// instead: requests to `/api` and `/grafana` are then proxied there and the mock stays off.
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import react from "@vitejs/plugin-react";
import { defineConfig, type Plugin } from "vite";
import { mockApi } from "./mock/plugin.ts";

const BRAND = fileURLToPath(new URL("../brand/", import.meta.url));

/**
 * The files the browser asks for by URL, served from `brand/` rather than copied into `web/`:
 * the name under `/brand/`, then where it lives in `brand/` and its type.
 */
const BRAND_FILES: Record<string, { from: string; type: string }> = {
  "favicon.svg": { from: "favicon.svg", type: "image/svg+xml" },
  "apple-touch-icon.png": { from: "apple-touch-icon.png", type: "image/png" },
  "social.jpg": { from: "renders/social.jpg", type: "image/jpeg" },
};

/**
 * Serves the favicon, touch icon and link-preview image at `/brand/*` in development and copies
 * them into `dist/brand/` at build time, so `brand/` stays their one home.
 */
function brandAssets(): Plugin {
  return {
    name: "quark-brand-assets",
    configureServer(server) {
      server.middlewares.use("/brand", (req, res, next) => {
        const name = (req.url ?? "").replace(/^\//, "").split("?")[0];
        const file = BRAND_FILES[name];
        if (!file) {
          next();
          return;
        }
        res.setHeader("Content-Type", file.type);
        res.end(readFileSync(BRAND + file.from));
      });
    },
    generateBundle() {
      for (const [name, file] of Object.entries(BRAND_FILES)) {
        this.emitFile({ type: "asset", fileName: `brand/${name}`, source: readFileSync(BRAND + file.from) });
      }
    },
  };
}

const REAL_API = process.env.QUARK_API;

export default defineConfig(({ command }) => ({
  plugins: [react(), brandAssets(), command === "serve" && !REAL_API ? mockApi() : null],
  server: {
    port: Number(process.env.PORT ?? 5180),
    strictPort: true,
    fs: { allow: [".."] },
    // The server's cookies are scoped to its own origin; the proxy keeps the browser on this one,
    // so the session and CSRF cookies it sets land here and are sent back.
    // The embedded Grafana keeps the address the browser asked for: the server lets its pages
    // post only from the origin their requests name.
    proxy: REAL_API
      ? {
          "/api": { target: REAL_API, changeOrigin: true, cookieDomainRewrite: "" },
          "/grafana": { target: REAL_API, changeOrigin: false, ws: true },
        }
      : undefined,
  },
  build: {
    outDir: "dist",
    emptyOutDir: true,
    assetsDir: "assets",
    sourcemap: false,
    chunkSizeWarningLimit: 700,
  },
  test: {
    environment: "jsdom",
    include: ["src/**/*.test.{ts,tsx}", "docs-site/**/*.test.ts"],
    restoreMocks: true,
  },
}));
