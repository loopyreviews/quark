// Regenerates every image the docs use: screenshots of the dashboard in light and dark, taken
// against the dev server and its mock API (invented people and data only), and the home page's
// hero, cut from the brand renders. Starts its own dev server and stops it when done.
//
//   node scripts/docs-shots.mjs            # everything
//   node scripts/docs-shots.mjs jobs queue # only these (screenshot names, or `hero`)
//
// Screenshots: 1280×800 CSS px at 2x, the visible window only, so every shot is the same size;
// saved as `docs/images/screens/<name>-light.webp` and `-dark.webp`. The hero:
// `docs/images/renders/hero-light.webp` and `-dark.webp`.
//
// Needs Google Chrome (CHROME), cwebp (CWEBP; `brew install webp`) and, for the hero, Python 3
// with Pillow (PYTHON). Fails, and writes nothing more, when a page shows a skeleton, an error,
// a toast or logs an error to the console.
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, rmSync, statSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import puppeteer from "puppeteer-core";
import { createServer } from "vite";

const ROOT = fileURLToPath(new URL("../../", import.meta.url));
const SCREENS = join(ROOT, "docs/images/screens");
const RENDERS = join(ROOT, "docs/images/renders");
const CHROME = process.env.CHROME ?? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
const CWEBP = process.env.CWEBP ?? (existsSync("/opt/homebrew/bin/cwebp") ? "/opt/homebrew/bin/cwebp" : "cwebp");
const PYTHON = process.env.PYTHON ?? "python3";
const PORT = Number(process.env.DOCS_SHOTS_PORT ?? 5211);
const BASE = `http://localhost:${PORT}`;
const VIEWPORT = { width: 1280, height: 800, deviceScaleFactor: 2 };
const QUALITY = "82";
const only = new Set(process.argv.slice(2));
const want = (name) => only.size === 0 || only.has(name);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

try {
  execFileSync(CWEBP, ["-version"], { stdio: "ignore" });
} catch {
  console.error(`cwebp not found (tried ${CWEBP}). Install it (brew install webp) or set CWEBP.`);
  process.exit(2);
}

mkdirSync(SCREENS, { recursive: true });
mkdirSync(RENDERS, { recursive: true });
const tmp = mkdtempSync(join(tmpdir(), "quark-docs-shots-"));
const written = [];

function toWebp(png, out) {
  execFileSync(CWEBP, ["-quiet", "-q", QUALITY, "-m", "6", "-metadata", "none", png, "-o", out]);
  written.push(out);
}

/**
 * The hero: the wide tile renders (3200×1800) cut to 2:1 and scaled to 1600×800. The cut drops a
 * strip off the top and keeps the clear floor at the lower left, where a headline can sit.
 */
function hero() {
  for (const theme of ["light", "dark"]) {
    const src = join(ROOT, `brand/renders/tiles-wide-${theme}.jpg`);
    const png = join(tmp, `hero-${theme}.png`);
    const code = [
      "import sys",
      "from PIL import Image",
      "im = Image.open(sys.argv[1]).convert('RGB')",
      "w, h = im.size",
      "ch = w // 2",
      "top = round((h - ch) * 0.35)",
      "im.crop((0, top, w, top + ch)).resize((1600, 800), Image.LANCZOS).save(sys.argv[2])",
    ].join("\n");
    execFileSync(PYTHON, ["-c", code, src, png]);
    toWebp(png, join(RENDERS, `hero-${theme}.webp`));
  }
}

// Everything that moves or is drawn by the dev server rather than the app.
const STILL = `
*, *::before, *::after { animation: none !important; transition: none !important; caret-color: transparent !important; }
.live-note, vite-error-overlay { display: none !important; }
`;

let server;
let browser;
const problems = [];

async function open(theme) {
  // A context of its own: no cookies from a page signed in before.
  const context = await browser.createBrowserContext();
  const page = await context.newPage();
  await page.setViewport(VIEWPORT);
  await page.emulateMediaFeatures([
    { name: "prefers-color-scheme", value: theme },
    { name: "prefers-reduced-motion", value: "reduce" },
  ]);
  await page.evaluateOnNewDocument((t) => localStorage.setItem("quark-theme", t), theme);
  page.on("pageerror", (e) => problems.push(`${page.url()}: ${e.message}`));
  page.on("console", (m) => {
    if (m.type() === "error" && !/Failed to load resource/.test(m.text())) {
      problems.push(`${page.url()}: console: ${m.text()}`);
    }
  });
  return page;
}

async function signIn(page, user = "ada") {
  // From a static file on the same origin, so the app can't redirect away mid-request.
  await page.goto(`${BASE}/brand/favicon.svg`);
  await page.evaluate(async (u) => {
    const r = await fetch("/api/v1/auth/login", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ login: u, password: "correct-horse-battery" }) });
    if (!r.ok) {
      throw new Error(`sign-in failed: ${r.status}`);
    }
  }, user);
}

async function ids(page) {
  return page.evaluate(async () => {
    const get = async (p) => (await fetch(`/api/v1${p}`)).json();
    const jobs = (await get("/jobs?all=true&limit=500")).items;
    const svcs = (await get("/services?all=true&limit=500")).items;
    return {
      // The reader is ada: her own running job with more than one worker, so the logs interleave.
      running: (jobs.find((j) => j.state === "running" && j.owner === "ada" && (j.spec.workers ?? 1) > 1) ?? jobs.find((j) => j.state === "running" && (j.spec.workers ?? 1) > 1))?.id,
      modelApi: svcs.find((s) => s.spec.name === "model-api" && s.owner === "ada")?.id,
    };
  });
}

/** What must never be in a docs screenshot. */
function blemishes() {
  const out = [];
  const seen = (sel, what) => {
    for (const el of document.querySelectorAll(sel)) {
      const r = el.getBoundingClientRect();
      if (r.width && r.height) {
        out.push(`${what}: "${(el.textContent ?? "").trim().slice(0, 60)}"`);
        return;
      }
    }
  };
  seen(".bone", "skeleton");
  seen(".toast", "toast");
  seen("[role=alert]", "alert");
  seen(".empty:not(.is-compact)", "empty or error state");
  seen(".spinner", "spinner");
  return out;
}

async function shot(page, name, theme, path, opts = {}) {
  for (let attempt = 0; ; attempt++) {
    for (let i = 0; i < 2; i++) {
      await page.goto(`${BASE}${path}`, { waitUntil: "load" }).catch(() => undefined);
      if (page.url() === `${BASE}${path}`) {
        break;
      }
    }
    await page.addStyleTag({ content: STILL });
    await page.waitForFunction(() => document.querySelector("#root > *") && !document.querySelector(".bone"), { timeout: 10000 }).catch(() => undefined);
    try {
      if (opts.act) {
        await opts.act(page);
      }
      break;
    } catch (e) {
      // Vite reloads the page the first time it meets a dependency it hasn't optimised yet.
      if (attempt > 0 || !/context was destroyed|detached|No element found/i.test(String(e?.message))) {
        throw e;
      }
    }
  }
  await sleep(opts.wait ?? 900);
  for (const b of await page.evaluate(blemishes)) {
    if (!(opts.allow ?? []).some((a) => b.startsWith(a))) {
      problems.push(`${name}-${theme}: ${b}`);
    }
  }
  const png = join(tmp, `${name}-${theme}.png`);
  await page.screenshot({ path: png });
  toWebp(png, join(SCREENS, `${name}-${theme}.webp`));
}

/** Types into the field named `label`, by its aria-label or by the <label> that points at it. */
async function typeInto(page, label, text) {
  const handle = await page.waitForFunction(
    (l) => {
      const byAria = document.querySelector(`input[aria-label="${l}"]`);
      if (byAria) {
        return byAria;
      }
      const tag = [...document.querySelectorAll("label")].find((x) => x.textContent?.trim() === l);
      return tag?.htmlFor ? document.getElementById(tag.htmlFor) : null;
    },
    { timeout: 8000 },
    label,
  );
  await handle.click({ clickCount: 3 });
  await handle.type(text);
}

/** Presses the button with this name: its aria-label, or else its text. */
async function press(page, name) {
  const handle = await page.waitForFunction((n) => [...document.querySelectorAll("button")].find((b) => (b.getAttribute("aria-label") ?? b.textContent ?? "").trim() === n), { timeout: 8000 }, name);
  await handle.click();
}

/** Ticks the check rows with these titles. */
async function tick(page, ...titles) {
  for (const t of titles) {
    const handle = await page.waitForFunction((x) => [...document.querySelectorAll("button.check")].find((b) => b.querySelector(".check-text > span")?.textContent === x), { timeout: 8000 }, t);
    await handle.click();
  }
}

/** The screenshots, in the order a reader meets them. Each takes (page, ids). */
const SHOTS = [
  ["overview", "/", { wait: 1400 }],
  ["account", "/account"],
  [
    "palette",
    "/",
    {
      wait: 1000,
      act: async (p) => {
        await p.keyboard.down("Meta");
        await p.keyboard.press("k");
        await p.keyboard.up("Meta");
        await p.waitForSelector('input[aria-label="Search commands"]', { timeout: 8000 });
        await p.type('input[aria-label="Search commands"]', "tra");
        await p.waitForFunction(() => document.querySelector('input[aria-label="Search commands"]')?.value === "tra");
      },
    },
  ],
  ["jobs", "/jobs"],
  ["job-logs", (id) => `/jobs/${id.running}`, { wait: 2000 }],
  [
    "job-new",
    "/jobs/new",
    {
      wait: 1200,
      act: async (p) => {
        // The second of its five steps, where the estimate has something to say.
        await typeInto(p, "Name", "train-resnet");
        await typeInto(p, "Image", "ada/trainer:1.4");
        await p.keyboard.press("Enter");
        await typeInto(p, "Memory", "64Gi");
        await typeInto(p, "Time limit", "12h");
      },
    },
  ],
  [
    "job-storage",
    "/jobs/new",
    {
      wait: 1200,
      act: async (p) => {
        // The third step: one volume mounted from the map, and one the job would make.
        await typeInto(p, "Name", "train-resnet");
        await typeInto(p, "Image", "ada/trainer:1.4");
        await p.keyboard.press("Enter");
        await typeInto(p, "Memory", "64Gi");
        await p.keyboard.press("Enter");
        await press(p, "scratch, 20 GiB");
        await press(p, "New volume");
        await typeInto(p, "Volume name", "ablation-out");
        await typeInto(p, "Size", "50Gi");
        await typeInto(p, "Path for ablation-out", "/out");
        // Out of the field, so the shot shows no caret or focus ring.
        await p.evaluate(() => document.activeElement?.blur());
      },
    },
  ],
  ["queue", "/queue"],
  ["pipelines", "/pipelines"],
  ["pipeline", "/pipelines/moons", { wait: 1200 }],
  ["service", (id) => `/services/${id.modelApi}`, { wait: 1500 }],
  ["controls", "/controls"],
  [
    "control-new",
    "/controls/new",
    {
      wait: 1000,
      act: async (p) => {
        await typeInto(p, "Name", "demo-buttons");
        await typeInto(p, "Title", "Demo controls");
        await tick(p, "moons-status");
      },
    },
  ],
  ["integrations", "/integrations"],
  ["dashboard", "/dashboards/d-7ka2m1", { wait: 1600 }],
  ["usage", "/usage", { wait: 1200 }],
  ["nodes", "/nodes"],
  ["images", "/images"],
  ["secrets", "/secrets", { wait: 1500 }],
  ["volumes", "/volumes", { wait: 1500 }],
  ["people", "/admin/users"],
  ["person", "/admin/users/tomas"],
  [
    "email",
    "/admin/settings",
    {
      wait: 800,
      act: async (p) => {
        await p.waitForSelector('section[aria-label="Email"] .setting', { timeout: 8000 });
        await p.evaluate(() => document.querySelector('section[aria-label="Email"]')?.scrollIntoView({ block: "center" }));
      },
    },
  ],
];

try {
  if (want("hero")) {
    hero();
  }
  const shots = SHOTS.filter(([name]) => want(name));
  const signin = want("signin");
  const unknown = [...only].filter((n) => n !== "hero" && n !== "signin" && !SHOTS.some(([s]) => s === n));
  if (unknown.length) {
    throw new Error(`no such docs image: ${unknown.join(", ")}`);
  }
  if (shots.length || signin) {
    server = await createServer({ configFile: fileURLToPath(new URL("../vite.config.ts", import.meta.url)), server: { port: PORT, strictPort: true }, logLevel: "warn" });
    await server.listen();
    browser = await puppeteer.launch({ executablePath: CHROME, headless: true, args: ["--no-sandbox", "--font-render-hinting=none", "--hide-scrollbars"] });
    await fetch(`${BASE}/__mock/scenario?name=default`);
    for (const theme of ["light", "dark"]) {
      if (signin) {
        const page = await open(theme);
        await shot(page, "signin", theme, "/signin", { wait: 600, act: async (p) => {
          await typeInto(p, "Username or email", "ada");
          await typeInto(p, "Password", "correct-horse-battery");
        } });
        await page.browserContext().close();
      }
      if (shots.length) {
        const page = await open(theme);
        await signIn(page, "ada");
        const id = await ids(page);
        for (const [name, path, opts] of shots) {
          await shot(page, name, theme, typeof path === "function" ? path(id) : path, opts);
        }
        await page.browserContext().close();
      }
    }
  }
} finally {
  await browser?.close();
  await server?.close();
  rmSync(tmp, { recursive: true, force: true });
}

let total = 0;
for (const f of written) {
  const size = statSync(f).size;
  total += size;
  console.log(`${(size / 1024).toFixed(0).padStart(5)} KB  ${f.slice(ROOT.length)}`);
}
console.log(`${(total / 1024).toFixed(0).padStart(5)} KB  in ${written.length} files`);
if (problems.length) {
  console.error(`\nProblems:\n${[...new Set(problems)].join("\n")}`);
  process.exit(1);
}
