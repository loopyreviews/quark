// Screenshots every page and the kit, in light and dark, at desktop and phone width, against the
// dev server and its mock API. Starts its own dev server and stops it when done.
//
//   node scripts/shots.mjs <output-dir> [only]
//
// Needs Google Chrome; set CHROME to its binary if it is not at the macOS default path.
import { mkdirSync } from "node:fs";
import { join } from "node:path";
import puppeteer from "puppeteer-core";
import { createServer } from "vite";
import { part2 } from "./shots-part2.mjs";

const out = process.argv[2];
const only = process.argv[3] ?? "";
if (!out) {
  console.error("Usage: node scripts/shots.mjs <output-dir> [name-filter]");
  process.exit(2);
}
mkdirSync(out, { recursive: true });

const CHROME = process.env.CHROME ?? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
const PORT = Number(process.env.SHOTS_PORT ?? 5199);
const BASE = `http://localhost:${PORT}`;

const server = await createServer({ configFile: new URL("../vite.config.ts", import.meta.url).pathname, server: { port: PORT, strictPort: true }, logLevel: "warn" });
await server.listen();
const browser = await puppeteer.launch({ executablePath: CHROME, headless: true, args: ["--no-sandbox", "--font-render-hinting=none"] });

const sizes = [
  { name: "desktop", width: 1440, height: 900, mobile: false },
  { name: "phone", width: 390, height: 844, mobile: true },
];
const themes = ["light", "dark"];
const problems = [];

async function scenario(name) {
  await fetch(`${BASE}/__mock/scenario?name=${name}`);
}

async function open(theme, size) {
  const page = await browser.newPage();
  await page.setViewport({ width: size.width, height: size.height, deviceScaleFactor: 2, isMobile: size.mobile, hasTouch: size.mobile });
  await page.emulateMediaFeatures([{ name: "prefers-color-scheme", value: theme }]);
  await page.evaluateOnNewDocument((t) => localStorage.setItem("quark-theme", t), theme);
  page.on("pageerror", (e) => problems.push(`${page.url()}: ${e.message}`));
  page.on("console", (m) => {
    if (m.type() === "error" && !/Failed to load resource/.test(m.text())) {
      problems.push(`${page.url()}: console: ${m.text()}`);
    }
  });
  return page;
}

/**
 * Loads a page and waits until it has drawn its content. Not `networkidle`: the event stream,
 * log streams and Vite's reload socket stay open for as long as the page does, so the network
 * never goes quiet. Instead, wait for the load and then for every skeleton to give way.
 */
async function load(page, url) {
  // Leaving a page that holds a stream open can abort the navigation; try once more rather than
  // photograph the page we meant to leave.
  for (let i = 0; i < 2; i++) {
    await page.goto(url, { waitUntil: "load" }).catch(() => undefined);
    if (page.url() === url) {
      break;
    }
  }
  await page.waitForFunction(() => document.querySelector("#root > *") && !document.querySelector(".bone"), { timeout: 8000 }).catch(() => undefined);
}

async function signIn(page, user = "ada") {
  // Sign in from a static file on the same origin: the app itself may redirect while the request
  // is in flight (a page with a session leaves /signin), which would destroy the call.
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
    const get = async (q) => (await (await fetch(`/api/v1/jobs?${q}`)).json()).items;
    const all = await get("all=true&limit=500");
    const find = (f) => all.find(f)?.id;
    return {
      running: find((j) => j.state === "running" && (j.spec.workers ?? 1) > 1),
      failed: find((j) => j.state === "failed" && j.reason === "exit_code" && j.owner === "ada"),
      queued: find((j) => j.state === "queued" && j.reason === "preempted"),
    };
  });
}

async function shot(page, file, opts = {}) {
  if (only && !file.includes(only)) {
    return;
  }
  await new Promise((r) => setTimeout(r, opts.wait ?? 700));
  await page.screenshot({ path: join(out, `${file}.png`), fullPage: opts.full ?? true });
}

async function visit(page, path, file, opts = {}) {
  if (only && !file.includes(only)) {
    return;
  }
  // Vite reloads the page when it first meets a dependency it hasn't optimised yet, which can
  // land in the middle of a step; start that step again on the reloaded page, once.
  for (let attempt = 0; ; attempt++) {
    await load(page, `${BASE}${path}`);
    try {
      if (opts.act) {
        await opts.act(page);
      }
      await shot(page, file, opts);
      return;
    } catch (e) {
      if (attempt > 0 || !/context was destroyed|detached|No element found/i.test(String(e?.message))) {
        throw e;
      }
    }
  }
}

try {
  for (const size of sizes) {
    for (const theme of themes) {
      const tag = `${size.name}-${theme}`;
      await scenario("default");
      let page = await open(theme, size);
      await visit(page, "/signin", `signin-${tag}`, { wait: 400 });
      await visit(page, "/signin", `signin-error-${tag}`, {
        act: async (p) => {
          await p.type("input[autocomplete=username]", "ada");
          await p.type("input[autocomplete=current-password]", "not-the-password");
          await p.click("button[type=submit]");
        },
      });
      await visit(page, "/invite/welcome-mira", `invite-${tag}`);
      await visit(page, "/nowhere", `notfound-${tag}`);
      await signIn(page, "ada");
      const id = await ids(page);
      await visit(page, "/", `overview-${tag}`, { wait: 1200 });
      await visit(page, "/jobs", `jobs-${tag}`);
      await visit(page, "/jobs?view=finished&all=1", `jobs-finished-all-${tag}`);
      await visit(page, "/jobs?q=zzz", `jobs-empty-${tag}`);
      await visit(page, `/jobs/${id.running}`, `job-running-${tag}`, { wait: 1500 });
      await visit(page, `/jobs/${id.failed}`, `job-failed-${tag}`, { wait: 1200 });
      await visit(page, `/jobs/${id.queued}`, `job-queued-${tag}`, {
        act: async (p) => {
          const tabs = await p.$$("[role=tab]");
          await tabs[1]?.click();
        },
      });
      await visit(page, `/jobs/${id.failed}`, `job-spec-${tag}`, {
        act: async (p) => {
          const tabs = await p.$$("[role=tab]");
          await tabs[2]?.click();
        },
      });
      await visit(page, "/jobs/new", `newjob-${tag}`, {
        wait: 1200,
        act: async (p) => {
          await p.type("input[aria-label=Name]", "train-resnet");
          await p.type("input[aria-label=Image]", "registry.example.com/ada/trainer:1.4");
          await p.click("input[aria-label=Memory]", { clickCount: 3 });
          await p.type("input[aria-label=Memory]", "64Gi");
          await p.type("input[aria-label='Time limit']", "12h");
        },
      });
      await visit(page, "/jobs/new", `newjob-errors-${tag}`, {
        wait: 900,
        act: async (p) => {
          await p.type("input[aria-label=Name]", "Train ResNet");
          await p.type("input[aria-label=Image]", "ada trainer");
          await p.click("input[aria-label=CPU]", { clickCount: 3 });
          await p.type("input[aria-label=CPU]", "lots");
          await p.click("input[aria-label=Memory]", { clickCount: 3 });
          await p.type("input[aria-label=Memory]", "16");
        },
      });
      await visit(page, "/queue", `queue-${tag}`);
      await visit(page, "/account", `account-${tag}`);
      await visit(page, "/account", `account-token-${tag}`, {
        full: false,
        act: async (p) => {
          const btn = await p.$("#tokens button.btn-primary");
          await btn?.click();
          await new Promise((r) => setTimeout(r, 300));
          await p.type(".modal input", "ci-runner");
          const create = (await p.$$(".modal-foot button"))[1];
          await create?.click();
        },
      });
      await visit(page, "/device?code=WXYZ-2345", `device-${tag}`);
      await visit(page, "/services", `later-${tag}`);
      await visit(page, "/kit", `kit-${tag}`, { wait: 1500 });
      await visit(page, "/jobs/new", `menu-${tag}`, {
        full: false,
        act: async (p) => {
          // Fill the name first, so leaving it for the picker doesn't (rightly) flag it as missing.
          await p.waitForSelector('input[aria-label="Name"]', { timeout: 8000 });
          await p.type('input[aria-label="Name"]', "train-resnet");
          const picker = await p.$(".picker");
          await picker?.evaluate((el) => el.scrollIntoView({ block: "center" }));
          await picker?.click();
        },
      });
      await visit(page, "/", `palette-${tag}`, {
        full: false,
        act: async (p) => {
          await p.keyboard.down("Meta");
          await p.keyboard.press("k");
          await p.keyboard.up("Meta");
          await p.keyboard.type("tra");
        },
        wait: 900,
      });
      await page.close();

      // A member near and over limits.
      page = await open(theme, size);
      await signIn(page, "grace");
      await visit(page, "/", `overview-grace-${tag}`, { wait: 1200 });
      await page.close();

      // Nodes, usage, dashboards and the admin pages.
      await part2({ open, signIn, visit, scenario }, theme, size, tag);

      // First run and an unreachable server.
      await scenario("setup");
      page = await open(theme, size);
      await visit(page, "/", `setup-${tag}`);
      await page.close();
      await scenario("down");
      page = await open(theme, size);
      await visit(page, "/", `down-${tag}`);
      await page.close();
      await scenario("empty");
      page = await open(theme, size);
      await signIn(page, "grace");
      await visit(page, "/", `overview-empty-${tag}`, { wait: 1000 });
      await page.close();
      await scenario("default");
    }
  }
} finally {
  await browser.close();
  await server.close();
}
if (problems.length) {
  console.log(`Problems seen:\n${[...new Set(problems)].join("\n")}`);
}
console.log(`Screenshots in ${out}`);
