// Screenshots the services, pipelines, images, secrets, volumes, controls and integrations pages in
// light and dark, at desktop and phone width, against the dev server and its mock API, in every
// state the mock can put them in. Starts its own dev server and stops it when done.
//
//   node scripts/shots-resources.mjs <output-dir> [name-filter]
//
// Before each shot it lists anything that runs outside the window or out of its card; set
// SHOTS_CHECK_ONLY=1 to run only that check, without writing images.
//
// Needs Google Chrome; set CHROME to its binary if it is not at the macOS default path.
import { mkdirSync } from "node:fs";
import { join } from "node:path";
import puppeteer from "puppeteer-core";
import { createServer } from "vite";

const out = process.argv[2];
const only = process.argv[3] ?? "";
if (!out) {
  console.error("Usage: node scripts/shots-resources.mjs <output-dir> [name-filter]");
  process.exit(2);
}
mkdirSync(out, { recursive: true });

const CHROME = process.env.CHROME ?? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
const PORT = Number(process.env.SHOTS_PORT ?? 5299);
const BASE = `http://localhost:${PORT}`;
const SIZES = (process.env.SHOTS_SIZES ?? "desktop,phone").split(",");
const THEMES = (process.env.SHOTS_THEMES ?? "light,dark").split(",");

const server = await createServer({ configFile: new URL("../vite.config.ts", import.meta.url).pathname, server: { port: PORT, strictPort: true }, logLevel: "warn" });
await server.listen();
const browser = await puppeteer.launch({ executablePath: CHROME, headless: true, args: ["--no-sandbox", "--font-render-hinting=none"] });

const sizes = [
  { name: "desktop", width: 1440, height: 900, mobile: false },
  { name: "phone", width: 390, height: 844, mobile: true },
].filter((s) => SIZES.includes(s.name));
const problems = [];
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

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

async function load(page, url, waitBones = true) {
  for (let i = 0; i < 2; i++) {
    await page.goto(url, { waitUntil: "load" }).catch(() => undefined);
    if (page.url() === url) {
      break;
    }
  }
  if (waitBones) {
    await page.waitForFunction(() => document.querySelector("#root > *") && !document.querySelector(".bone"), { timeout: 8000 }).catch(() => undefined);
  }
}

async function signIn(page, user = "ada") {
  await page.goto(`${BASE}/brand/favicon.svg`);
  await page.evaluate(async (u) => {
    const r = await fetch("/api/v1/auth/login", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ login: u, password: "correct-horse-battery" }) });
    if (!r.ok) {
      throw new Error(`sign-in failed: ${r.status}`);
    }
  }, user);
}

/** Ids by name, from the mock's lists. */
async function ids(page) {
  return page.evaluate(async () => {
    const get = async (p) => (await fetch(`/api/v1${p}`)).json();
    const svcs = (await get("/services?all=true&limit=500")).items;
    const ints = await get("/integrations");
    const svc = (name) => svcs.find((s) => s.spec.name === name && s.owner === "ada")?.id;
    return {
      modelApi: svc("model-api"),
      labeling: svc("labeling-ui"),
      deploying: svc("search-ui"),
      expired: svc("old-preview"),
      failed: svc("broken-api"),
      stopped: svc("demo-site"),
      notebook: svc("notebook"),
      intError: ints.find((i) => i.status === "error" && i.scope === "user")?.id,
      intReady: ints.find((i) => i.status === "ready")?.id,
    };
  });
}

/**
 * Elements that run outside the window or out of their card, unless something between them
 * scrolls or clips on purpose. Each comes back as a short description for the problems list.
 */
function findOverflow() {
  const vw = document.documentElement.clientWidth;
  const clipped = (el, stop) => {
    for (let p = el.parentElement; p && p !== stop; p = p.parentElement) {
      if (/(auto|scroll|hidden|clip)/.test(getComputedStyle(p).overflowX)) {
        return true;
      }
    }
    return false;
  };
  const name = (el) => `${el.tagName.toLowerCase()}${el.className && typeof el.className === "string" ? "." + el.className.trim().split(/\s+/).join(".") : ""} "${(el.textContent ?? "").trim().slice(0, 40)}"`;
  const out = [];
  for (const el of document.querySelectorAll("#root *, .modal *")) {
    const r = el.getBoundingClientRect();
    if (!r.width || !r.height) {
      continue;
    }
    if ((r.right > vw + 1 || r.left < -1) && !clipped(el, null)) {
      out.push(`past the window by ${Math.round(Math.max(r.right - vw, -r.left))}px: ${name(el)}`);
      continue;
    }
    const card = el.parentElement?.closest(".card, .modal");
    if (card) {
      const c = card.getBoundingClientRect();
      if ((r.right > c.right + 1 || r.left < c.left - 1) && !clipped(el, card)) {
        out.push(`out of its card by ${Math.round(Math.max(r.right - c.right, c.left - r.left))}px: ${name(el)}`);
      }
    }
  }
  return out.slice(0, 6);
}

async function shot(page, file, opts = {}) {
  await sleep(opts.wait ?? 700);
  for (const o of await page.evaluate(findOverflow).catch(() => [])) {
    problems.push(`${file}: ${o}`);
  }
  if (process.env.SHOTS_CHECK_ONLY) {
    return;
  }
  if (opts.full ?? true) {
    // A page scrolled by the steps before would draw its sticky header mid-way down the shot.
    await page.evaluate(() => window.scrollTo(0, 0));
    await sleep(150);
  }
  await page.screenshot({ path: join(out, `${file}.png`), fullPage: opts.full ?? true });
}

async function visit(page, path, file, opts = {}) {
  if (only && !file.includes(only)) {
    return;
  }
  for (let attempt = 0; ; attempt++) {
    await load(page, `${BASE}${path}`, opts.bones !== false);
    try {
      if (opts.act) {
        await opts.act(page);
      }
      await shot(page, file, opts);
      return;
    } catch (e) {
      if (attempt > 0 || !/context was destroyed|detached/i.test(String(e?.message))) {
        // Keep going: note it, and photograph what is there so the reason can be seen.
        problems.push(`${file}: ${String(e?.message).split("\n")[0]}`);
        await shot(page, `${file}-FAILED`, opts).catch(() => undefined);
        return;
      }
    }
  }
}

async function clickText(page, selector, text) {
  const ok = await page.evaluate(
    (sel, t) => {
      const el = [...document.querySelectorAll(sel)].find((e) => e.textContent?.trim().startsWith(t));
      el?.scrollIntoView({ block: "center" });
      el?.click();
      return !!el;
    },
    selector,
    text,
  );
  if (!ok) {
    throw new Error(`No element found: ${selector} "${text}"`);
  }
  await sleep(250);
}

async function menuItem(page, text) {
  await page.click("button[aria-label='More actions']");
  await sleep(250);
  await clickText(page, "[role=menuitem]", text);
}

const MANIFEST_BAD = `pipeline: moons-v2
jobs:
  - name: prepare
    image: ada/moons:1
    resources: { cpu: "2", memory: 4Gi }
  - name: train
    image: ada/moons:1
    after: [prepare]
    resources:
      cpu: "512"
      memory: 2Gi
services:
  - name: Status Page
    image: ada/moons-status:1
    port: 8080
    resources: { cpu: 500m, memory: 256Mi }
`;
const MANIFEST_OK = `pipeline: moons-v2
jobs:
  - name: prepare
    image: ada/moons:1
    resources: { cpu: "2", memory: 4Gi }
  - name: train
    image: ada/moons:1
    after: [prepare]
    resources: { cpu: "4", memory: 8Gi, gpu: 1 }
    max_runtime: 2h
services:
  - name: moons-board
    image: ada/moons-status:1
    port: 8080
    resources: { cpu: 500m, memory: 256Mi }
    ttl: 8h
`;

async function paste(page, text) {
  await page.waitForSelector("textarea");
  await page.$eval("textarea", (el, t) => {
    const set = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value").set;
    set.call(el, t);
    el.dispatchEvent(new Event("input", { bubbles: true }));
  }, text);
}

try {
  for (const size of sizes) {
    for (const theme of THEMES) {
      const tag = `${size.name}-${theme}`;
      await scenario("default");
      let page = await open(theme, size);
      await signIn(page, "ada");
      const id = await ids(page);

      // Services
      await visit(page, "/services", `services-${tag}`);
      await visit(page, "/services?view=stopped", `services-stopped-${tag}`);
      await visit(page, "/services?all=1", `services-all-${tag}`);
      await visit(page, "/services?q=zzz", `services-nomatch-${tag}`);
      await visit(page, `/services/${id.modelApi}`, `service-running-${tag}`, { wait: 1500 });
      await visit(page, `/services/${id.labeling}`, `service-degraded-${tag}`, { wait: 1500 });
      await visit(page, `/services/${id.deploying}`, `service-deploying-${tag}`, { wait: 1200 });
      await visit(page, `/services/${id.expired}`, `service-expired-${tag}`);
      await visit(page, `/services/${id.failed}`, `service-failed-${tag}`);
      await visit(page, `/services/${id.notebook}`, `service-events-${tag}`, { act: async (p) => (await p.$$("[role=tab]"))[1]?.click() });
      await visit(page, `/services/${id.notebook}`, `service-spec-${tag}`, { act: async (p) => (await p.$$("[role=tab]"))[2]?.click() });
      await visit(page, `/services/${id.notebook}`, `service-addtime-${tag}`, { full: false, wait: 1200, act: async (p) => clickText(p, ".card button", "Add time") });
      await visit(page, `/services/${id.modelApi}`, `service-scale-${tag}`, {
        full: false,
        wait: 1200,
        act: async (p) => {
          await menuItem(p, "Scale");
          await p.waitForSelector(".modal input");
          await p.click(".modal input", { clickCount: 3 });
          await p.type(".modal input", "3");
        },
      });
      await visit(page, `/services/${id.modelApi}`, `service-scale-over-${tag}`, {
        full: false,
        wait: 900,
        act: async (p) => {
          await menuItem(p, "Scale");
          await p.waitForSelector(".modal input");
          await p.click(".modal input", { clickCount: 3 });
          await p.type(".modal input", "40");
        },
      });
      await visit(page, `/services/${id.stopped}`, `service-delete-${tag}`, { full: false, act: async (p) => menuItem(p, "Delete") });
      await visit(page, `/services/${id.modelApi}`, `service-menu-${tag}`, {
        full: false,
        act: async (p) => {
          await p.click("button[aria-label='More actions']");
        },
      });
      await visit(page, "/services/s-nothere", `service-missing-${tag}`);
      await visit(page, "/services/new", `newservice-${tag}`, { wait: 900 });
      await visit(page, "/services/new", `newservice-password-${tag}`, {
        wait: 1400,
        act: async (p) => {
          await p.type("input[aria-label=Name]", "label-tool");
          await p.type("input[aria-label=Image]", "ada/label-tool:2");
          await clickText(p, ".choice-head", "Public, behind a password");
          await p.waitForSelector(".choice-body .picker");
          await p.click(".choice-body .picker");
          await sleep(300);
          await clickText(p, "[role=option], [role=menuitemradio], .menu-option", "New secret");
          await p.waitForSelector("input[placeholder=demo-password]");
          await p.type("input[placeholder=demo-password]", "label-tool-password");
          await p.type(".choice-body input[type=password]", "correct-horse");
        },
      });
      await visit(page, "/services/new", `newservice-quark-${tag}`, {
        wait: 1400,
        act: async (p) => {
          await p.type("input[aria-label=Name]", "model-demo");
          await p.type("input[aria-label=Image]", "ada/model-demo:1");
          await clickText(p, ".choice-head", "Public, behind Quark sign-in");
          await p.waitForSelector(".choice-body .picker");
          await p.click(".choice-body .picker");
          await sleep(300);
          await clickText(p, "[role=option], [role=menuitemradio], .menu-option", "Grace");
        },
      });
      await visit(page, "/services/new", `newservice-errors-${tag}`, {
        wait: 1200,
        act: async (p) => {
          await p.type("input[aria-label=Name]", "Model API");
          await p.type("input[aria-label=Image]", "ada model");
          await p.click("input[aria-label=Replicas]", { clickCount: 3 });
          await p.type("input[aria-label=Replicas]", "99");
          await p.click("input[aria-label=CPU]", { clickCount: 3 });
          await p.type("input[aria-label=CPU]", "lots");
        },
      });

      // Pipelines
      await visit(page, "/pipelines", `pipelines-${tag}`);
      await visit(page, "/pipelines/moons", `pipeline-moons-${tag}`, { wait: 1000 });
      await visit(page, "/pipelines/lr-sweep", `pipeline-sweep-${tag}`);
      await visit(page, "/pipelines/nightly-etl", `pipeline-failed-${tag}`);
      await visit(page, "/pipelines/moons", `pipeline-cancel-${tag}`, {
        full: false,
        act: async (p) => {
          await menuItem(p, "Cancel");
        },
      });
      await visit(page, "/pipelines/apply", `apply-${tag}`);
      await visit(page, "/pipelines/apply", `apply-syntax-${tag}`, {
        act: async (p) => {
          await paste(p, "pipeline: moons\njobs:\n  - name: a\n   image: b\n");
          await clickText(p, "button", "Check plan");
        },
      });
      await visit(page, "/pipelines/apply", `apply-problems-${tag}`, {
        wait: 1200,
        act: async (p) => {
          await paste(p, MANIFEST_BAD);
          await clickText(p, "button", "Check plan");
          await p.waitForSelector(".annotated", { timeout: 6000 });
        },
      });
      await visit(page, "/pipelines/apply", `apply-ok-${tag}`, {
        wait: 1200,
        act: async (p) => {
          await paste(p, MANIFEST_OK);
          await clickText(p, "button", "Check plan");
          await p.waitForSelector(".annotated", { timeout: 6000 });
        },
      });

      // Images
      await visit(page, "/images", `images-${tag}`);
      await visit(page, "/images", `images-everyone-${tag}`, { act: async (p) => clickText(p, "[role=tab]", "Everyone") });
      await visit(page, "/images", `images-push-${tag}`, { full: false, act: async (p) => clickText(p, ".page-actions button", "How to push") });
      await visit(page, "/images/ada/trainer", `repository-${tag}`);
      await visit(page, "/images/ada/trainer", `repository-delete-${tag}`, { full: false, act: async (p) => menuItem(p, "Delete repository") });
      await visit(page, "/images/grace/evals", `repository-other-${tag}`);

      // Secrets and volumes
      await visit(page, "/secrets", `secrets-${tag}`, { wait: 2500 });
      await visit(page, "/secrets", `secrets-new-${tag}`, {
        full: false,
        act: async (p) => {
          await clickText(p, ".page-actions button", "New secret");
          await p.waitForSelector(".modal input");
          await p.type(".modal input", "Bad Name");
          await clickText(p, ".modal-foot button", "Save secret");
        },
      });
      await visit(page, "/secrets", `secrets-inuse-${tag}`, {
        full: false,
        wait: 1000,
        act: async (p) => {
          await p.click("button[aria-label='Actions for hf-token']");
          await sleep(250);
          await clickText(p, "[role=menuitem]", "Delete");
        },
      });
      await visit(page, "/volumes", `volumes-${tag}`, { wait: 2500 });
      await visit(page, "/volumes", `volumes-delete-${tag}`, {
        full: false,
        act: async (p) => {
          await p.click("button[aria-label='Actions for checkpoints']");
          await sleep(250);
          await clickText(p, "[role=menuitem]", "Delete");
        },
      });

      // Controls and integrations
      await visit(page, "/controls", `controls-${tag}`);
      await visit(page, "/controls/new", `newcontrol-${tag}`, { wait: 1000 });
      await visit(page, "/integrations", `integrations-${tag}`);
      await visit(page, `/integrations/${id.intError}`, `integration-error-${tag}`, { wait: 900 });
      await visit(page, `/integrations/${id.intReady}`, `integration-ready-${tag}`, { wait: 900 });
      await visit(page, `/integrations/${id.intReady}`, `integration-remove-${tag}`, { full: false, act: async (p) => menuItem(p, "Remove") });
      await visit(page, "/integrations/new", `newintegration-${tag}`);
      await visit(page, "/integrations/new", `newintegration-domain-${tag}`, { act: async (p) => clickText(p, ".choice-head", "The domain already reaches Quark") });
      await visit(page, "/integrations/new", `newintegration-errors-${tag}`, {
        act: async (p) => {
          await p.type("input[placeholder='Main zone']", "main");
          await p.type("input[placeholder='example.com']", "example");
          await p.type("input[placeholder='32 characters, 0-9 and a-f']", "abc");
          await clickText(p, "button[type=submit]", "Connect");
        },
      });
      await visit(page, "/kit", `kit-${tag}`, { wait: 1500 });
      await page.close();

      // A member, and a member at the most services their role allows.
      page = await open(theme, size);
      await signIn(page, "grace");
      await visit(page, "/services", `services-grace-${tag}`);
      await visit(page, "/integrations", `integrations-grace-${tag}`);
      await visit(page, "/images", `images-grace-${tag}`);
      await page.close();
      page = await open(theme, size);
      await signIn(page, "linus");
      await visit(page, "/services", `services-limit-${tag}`);
      await visit(page, "/services/new", `newservice-limit-${tag}`, { wait: 1000 });
      await page.close();
      page = await open(theme, size);
      await signIn(page, "noor");
      await visit(page, "/services", `services-viewer-${tag}`);
      await visit(page, "/secrets", `secrets-viewer-${tag}`);
      await visit(page, "/integrations/new", `newintegration-viewer-${tag}`);
      await page.close();

      // Nothing yet, the server down, slow, and parts switched off.
      await scenario("empty");
      page = await open(theme, size);
      await signIn(page, "grace");
      for (const p of ["services", "pipelines", "images", "secrets", "volumes", "controls", "integrations"]) {
        await visit(page, `/${p}`, `${p}-empty-${tag}`);
      }
      await page.close();
      await scenario("parts-off");
      page = await open(theme, size);
      await signIn(page, "ada");
      for (const p of ["images", "controls", "controls/new", "integrations", "integrations/new", "services/new"]) {
        await visit(page, `/${p}`, `${p.replace("/", "-")}-off-${tag}`, { wait: 900 });
      }
      await page.close();
      await scenario("slow");
      page = await open(theme, size);
      await signIn(page, "ada");
      await visit(page, "/services", `services-loading-${tag}`, { bones: false, wait: 500 });
      await visit(page, "/images", `images-loading-${tag}`, { bones: false, wait: 500 });
      await page.close();
      await scenario("default");
      page = await open(theme, size);
      await signIn(page, "ada");
      await scenario("down");
      await visit(page, "/secrets", `secrets-down-${tag}`, { wait: 900 });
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
