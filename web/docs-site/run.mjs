// Builds the docs site, or serves it while you write.
//
//   node docs-site/run.mjs               build into dist/docs (npm run build does this)
//   node docs-site/run.mjs --out DIR     build into DIR
//   node docs-site/run.mjs --serve       build, serve on http://localhost:5212/docs, rebuild on change
//
// The generator is TypeScript with JSX, so it is compiled with esbuild into docs-site/.build/
// first (two levels under web/, like its sources, so its relative paths hold).
import { spawn } from "node:child_process";
import { existsSync, readFileSync, statSync, watch } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { extname, join, normalize } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import * as esbuild from "esbuild";

const SITE = fileURLToPath(new URL("./", import.meta.url));
const WEB = join(SITE, "..");
const ROOT = join(WEB, "..");
const OUTFILE = join(SITE, ".build/build.mjs");

async function compileGenerator() {
  await esbuild.build({
    entryPoints: [join(SITE, "build.tsx")],
    outfile: OUTFILE,
    bundle: true,
    platform: "node",
    format: "esm",
    target: "node22",
    packages: "external",
    jsx: "automatic",
    logLevel: "warning",
  });
}

const args = process.argv.slice(2);

if (!args.includes("--serve")) {
  await compileGenerator();
  const { main } = await import(pathToFileURL(OUTFILE).href);
  try {
    await main(args);
  } catch (e) {
    console.error(e instanceof Error && e.constructor.name === "DocsError" ? `docs: the build failed:\n${e.message}` : e);
    process.exit(1);
  }
} else {
  const port = Number(process.env.DOCS_PORT ?? 5212);
  const out = join(tmpdir(), "quark-docs-preview");
  let building = false;
  let again = false;
  const rebuild = async () => {
    if (building) {
      again = true;
      return;
    }
    building = true;
    try {
      await compileGenerator();
      // A fresh process each time, so a change to the generator is picked up.
      await new Promise((resolve) => spawn(process.execPath, ["-e", `import(${JSON.stringify(pathToFileURL(OUTFILE).href)}).then(m => m.main(["--out", ${JSON.stringify(out)}])).catch(e => { console.error(e.message ?? e); })`], { stdio: "inherit" }).on("exit", resolve));
    } catch (e) {
      console.error(e);
    }
    building = false;
    if (again) {
      again = false;
      void rebuild();
    }
  };
  await rebuild();
  let timer;
  for (const dir of [join(ROOT, "docs"), join(ROOT, "skills"), SITE, join(WEB, "src/ui")]) {
    watch(dir, { recursive: true }, (_event, name) => {
      if (name && (name.startsWith(".build") || name.includes("node_modules"))) {
        return;
      }
      clearTimeout(timer);
      timer = setTimeout(rebuild, 150);
    });
  }
  const TYPES = { ".html": "text/html; charset=utf-8", ".css": "text/css", ".js": "text/javascript", ".json": "application/json", ".md": "text/markdown; charset=utf-8", ".txt": "text/plain; charset=utf-8", ".svg": "image/svg+xml", ".png": "image/png", ".jpg": "image/jpeg", ".webp": "image/webp", ".woff2": "font/woff2" };
  // The server's rules (crates/quark-server/src/web/docs.rs), closely enough to preview with.
  createServer((req, res) => {
    const url = new URL(req.url ?? "/", "http://localhost");
    let path = decodeURIComponent(url.pathname);
    if (path === "/") {
      res.writeHead(302, { Location: "/docs" }).end();
      return;
    }
    if (path !== "/docs" && !path.startsWith("/docs/")) {
      res.writeHead(404).end("Only /docs is served here.");
      return;
    }
    if (path.endsWith("/") && path !== "/docs/") {
      path = path.slice(0, -1);
    }
    const rel = normalize(path.replace(/^\/docs\/?/, ""));
    const candidates = rel === "." || rel === "" ? ["index.html"] : [rel, join(rel, "index.html")];
    for (const c of candidates) {
      const file = join(out, c);
      if (file.startsWith(out) && existsSync(file) && statSync(file).isFile()) {
        res.writeHead(200, { "Content-Type": TYPES[extname(file)] ?? "application/octet-stream", "Cache-Control": "no-store" }).end(readFileSync(file));
        return;
      }
    }
    res.writeHead(404, { "Content-Type": "text/html; charset=utf-8" }).end(existsSync(join(out, "404.html")) ? readFileSync(join(out, "404.html")) : "Not found");
  }).listen(port, () => console.log(`docs: http://localhost:${port}/docs (rebuilds on change)`));
}
