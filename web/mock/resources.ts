// The mock's services, pipelines, images, secrets, volumes, controls and integrations: fixtures
// for every state those pages can show, and handlers that follow docs/api.md and the server's
// rules closely enough that forms meet the same violations they would against a real Quark.
// Development only, like the rest of mock/: vite.config.ts never loads it for a build.
//
// State lives per World (a WeakMap), so switching scenarios starts it over. The `parts-off`
// scenario answers every route of the registry, integrations and control pages with
// `not_configured`, as a server run without those parts does.
import type { IncomingMessage, ServerResponse } from "node:http";
import { randomBytes } from "node:crypto";
import type { ApiErrorBody, Dashboard, DashboardSpec, ErrorCode, Estimate, Expose, Job, JobSpec, Resources, Service, ServiceSpec, User, Violation, WorkloadEvent } from "../src/api/types.ts";
import type {
  CloudflareSetup,
  Control,
  ControlSpec,
  DomainSetup,
  ImageTag,
  Integration,
  Manifest,
  Pipeline,
  Plan,
  RegistryUsage,
  Repository,
  Retention,
  Secret,
  ServicePatch,
  Volume,
} from "../src/api/resource-types.ts";
import { addDashboards, removeDashboards } from "./part2.ts";
import { iso, rateOf, reserving, type World } from "./world.ts";

const MIN = 60_000;
const HOUR = 60 * MIN;
const DAY = 24 * HOUR;
const GB = 1_000_000_000;
const MB = 1_000_000;

type FailCtor = new (code: ErrorCode, message: string, extra?: Partial<ApiErrorBody>) => Error;

export interface ResourceCtx {
  world: World;
  method: string;
  path: string;
  query: URLSearchParams;
  body: unknown;
  req: IncomingMessage;
  res: ServerResponse;
  me: () => User;
  send: (res: ServerResponse, status: number, body?: unknown) => void;
  Fail: FailCtor;
}

const round = (n: number, places = 4) => Math.round(n * 10 ** places) / 10 ** places;
const NAME = /^[a-z]([a-z0-9-]{0,38}[a-z0-9])?$/;
const nameOk = (s: unknown) => typeof s === "string" && NAME.test(s) && !s.includes("--");

/** What the server says when a part is off (ext/mod.rs and middleware.rs). */
const PARTS: [RegExp, string][] = [
  [/^\/(images|registry)(\/|$)/, "the image registry"],
  [/^\/integrations(\/|$)/, "integrations"],
  [/^\/controls(\/|$)/, "control pages"],
];
const PART_OFF_HINT = "quark version lists what this server offers. Whoever runs the server switches its parts on in its configuration.";

// ------------------------------------------------------------------------------------- State

interface Store {
  serviceEvents: Map<string, WorkloadEvent[]>;
  secrets: Secret[];
  volumes: Volume[];
  repos: Repository[];
  tags: Map<string, ImageTag[]>;
  lastGc: RegistryUsage["last_gc"];
  controls: Control[];
  controlPipelines: WeakMap<Control, string>;
  integrations: Integration[];
  dashboards: Dashboard[];
  pipelines: Map<string, { name: string; owner: string; created_at: string }>;
  idempotent: Map<string, unknown>;
}

const stores = new WeakMap<World, Store>();

/** Seeds this file's fixtures for a world, so the dashboards its pipelines made exist for part2.ts too. */
export function seedResources(world: World): void {
  store(world);
}

type MountSpec = NonNullable<JobSpec["volumes"]>;

/** What the server says about a spec's volumes (job.rs `validate_common`, submit.rs `check_volumes`). */
export function volumeViolations(world: World, owner: string, mounts: MountSpec = []): Violation[] {
  const st = store(world);
  const out: Violation[] = [];
  const names = new Set<string>();
  const paths = new Set<string>();
  mounts.forEach((m, i) => {
    if (!/^[a-z][a-z0-9-]{0,39}$/.test(m.name ?? "") || m.name.endsWith("-") || m.name.includes("--")) {
      out.push({ field: `volumes[${i}].name`, code: "invalid_name", message: `invalid volume name "${m.name}": may only contain lowercase letters, digits and hyphens` });
    }
    const path = m.path ?? "";
    if (!path.startsWith("/") || /^\/+$/.test(path) || path.split("/").includes("..")) {
      out.push({ field: `volumes[${i}].path`, code: "invalid_path", message: 'A volume path must be absolute, not the root, and without "..".' });
    }
    if (paths.has(path.replace(/\/+$/, ""))) {
      out.push({ field: `volumes[${i}].path`, code: "duplicate_path", message: `${path} is mounted more than once.` });
    }
    paths.add(path.replace(/\/+$/, ""));
    if (names.has(m.name)) {
      out.push({ field: `volumes[${i}].name`, code: "duplicate_volume", message: `The volume "${m.name}" is mounted more than once.` });
    }
    names.add(m.name);
    if (!st.volumes.some((v) => v.owner === owner && v.name === m.name)) {
      if (!m.size) {
        out.push({ field: `volumes[${i}].size`, code: "required", message: `The volume ${m.name} does not exist yet. Give a size to create it.` });
      } else if (/^(0+(\.0*)?|\.0+)[A-Za-z]*$/.test(m.size)) {
        out.push({ field: `volumes[${i}].size`, code: "invalid_size", message: `The volume ${m.name} does not exist yet. Give a size above zero to create it.` });
      }
    }
  });
  return out;
}

/** Makes the volumes a new job names that do not exist yet, and marks each one it mounts as used by it. */
export function mountVolumes(world: World, owner: string, id: string, mounts: MountSpec = []): void {
  const st = store(world);
  for (const m of mounts) {
    let v = st.volumes.find((x) => x.owner === owner && x.name === m.name);
    if (!v) {
      v = { name: m.name, owner, size: m.size ?? "1Gi", created_at: iso(Date.now()) };
      st.volumes.push(v);
    }
    if (!v.used_by?.includes(id)) {
      v.used_by = [...(v.used_by ?? []), id];
    }
  }
}

function store(world: World): Store {
  let s = stores.get(world);
  if (!s) {
    s = seed(world);
    stores.set(world, s);
  }
  return s;
}

const host = (name: string, owner: string) => `${name}-${owner}`;
const privateUrl = (name: string, owner: string) => `https://${host(name, owner)}.internal.example.com`;

function urlsOf(spec: ServiceSpec | ControlSpec, owner: string): Service["urls"] {
  const urls = [{ url: privateUrl(spec.name, owner), public: false }];
  if (spec.expose?.public) {
    urls.push({ url: `https://${spec.expose.hostname ?? `${host(spec.name, owner)}.example.com`}`, public: true });
  }
  return urls;
}

type SeedJob = (owner: string, pipeline: string, name: string, state: Job["state"], o: Omit<Partial<Job>, "spec"> & { spec?: Partial<JobSpec>; sub: number; start?: number; end?: number }) => Job;

/**
 * The `timelines` scenario: pipelines that stretch a timeline every way it can be stretched. Each
 * is a page of its own, so the default world's lists and figures stay as they are. `storefront`,
 * the one of services only, is seeded with the services.
 */
function seedTimelines(s: Store, t: number, job: SeedJob) {
  const applied = (name: string, minutes: number) => s.pipelines.set(`ada/${name}`, { name, owner: "ada", created_at: iso(t - minutes * MIN) });

  // reindex: nothing has started. The first job is over its owner's limit and the rest wait on it.
  const snapshot = job("ada", "reindex", "snapshot", "queued", {
    sub: 6,
    reason: "quota",
    message: "It would take you past your limit for the week.",
    queue: { position: 6 },
    spec: { image: "ada/search:5.2", resources: { cpu: "8", memory: "32Gi", gpu: 0 }, priority: "normal" },
  });
  const rebuild = job("ada", "reindex", "rebuild-index", "queued", {
    sub: 6,
    reason: "dependency",
    message: "Waiting for snapshot to finish.",
    queue: { position: 7, waiting_on: [snapshot.id] },
    spec: { image: "ada/search:5.2", after: [snapshot.id], priority: "normal" },
  });
  job("ada", "reindex", "verify", "queued", {
    sub: 6,
    reason: "dependency",
    message: "Waiting for rebuild-index to finish.",
    queue: { position: 8, waiting_on: [rebuild.id] },
    spec: { image: "ada/search:5.2", after: [rebuild.id], priority: "normal" },
  });
  applied("reindex", 6);

  // tokenize: one job, running.
  job("ada", "tokenize", "tokenize-corpus", "running", {
    sub: 13,
    start: 12.4,
    nodes: ["cpu-3"],
    spec: { image: "ada/tokenizer:2", resources: { cpu: "8", memory: "16Gi", gpu: 0 }, max_runtime: 3600, priority: "normal" },
  });
  applied("tokenize", 13);

  // grid-search: twenty jobs, four at a time, so each trial waits longer than the last.
  const prepare = job("ada", "grid-search", "prepare-dataset", "succeeded", {
    sub: 190,
    start: 189,
    end: 181,
    exit_code: 0,
    nodes: ["cpu-1"],
    spec: { image: "ada/trainer:1.4", priority: "normal" },
  });
  const trials: [string, Job["state"], number?, number?][] = [
    ["trial-01-lr-0.0003-batch-64", "succeeded", 180, 118],
    ["trial-02-lr-0.0003-batch-128", "succeeded", 180, 96],
    ["trial-03-lr-0.0003-batch-256", "succeeded", 179, 131],
    ["trial-04-lr-0.001-batch-64", "succeeded", 179, 74],
    ["trial-05-lr-0.001-batch-128", "failed", 131, 122],
    ["trial-06-lr-0.001-batch-256", "succeeded", 118, 52],
    ["trial-07-lr-0.003-batch-64-warmup-cosine-label-smoothing", "succeeded", 122, 41],
    ["trial-08-lr-0.003-batch-128", "succeeded", 96, 33],
    ["trial-09-lr-0.003-batch-256", "timed_out", 74, 14],
    ["trial-10-lr-0.01-batch-64", "succeeded", 52, 9],
    ["trial-11-lr-0.01-batch-128", "running", 41],
    ["trial-12-lr-0.01-batch-256-warmup-cosine-label-smoothing", "running", 33],
    ["trial-13-lr-0.03-batch-64", "running", 14],
    ["trial-14-lr-0.03-batch-128", "running", 9],
    ["trial-15-lr-0.03-batch-256", "queued"],
    ["trial-16-lr-0.1-batch-64", "queued"],
  ];
  const ran = trials.map(([name, state, start, end], i) =>
    job("ada", "grid-search", name, state, {
      sub: 181,
      start,
      end,
      exit_code: state === "succeeded" ? 0 : state === "failed" ? 137 : undefined,
      reason: state === "failed" ? "out_of_memory" : state === "timed_out" ? "deadline" : state === "queued" ? "concurrency" : undefined,
      message:
        state === "failed"
          ? "The main container ran out of memory at 32Gi."
          : state === "timed_out"
            ? "It ran past its limit of 1h."
            : state === "queued"
              ? "You are running as many jobs as you may at once."
              : undefined,
      queue: state === "queued" ? { position: 9 + i } : undefined,
      nodes: start !== undefined ? [i % 2 ? "gpu-a" : "gpu-b"] : undefined,
      spec: { image: "ada/trainer:1.4", after: [prepare.id], resources: { cpu: "8", memory: "32Gi", gpu: 1 }, max_runtime: 3600, priority: "normal" },
    }),
  );
  let last = ran.map((j) => j.id);
  for (const name of ["select-best-checkpoint-by-validation-loss", "evaluate-holdout-set-with-calibration", "publish-report"]) {
    const j = job("ada", "grid-search", name, "queued", {
      sub: 181,
      reason: "dependency",
      message: "Waiting for the jobs before it to finish.",
      queue: { position: 30, waiting_on: last },
      spec: { image: "ada/trainer:1.4", after: last, priority: "normal" },
    });
    last = [j.id];
  }
  applied("grid-search", 190);

  // calibrate: jobs of two seconds on either side of one that ran for five hours.
  const second = 1 / 60;
  const config = job("ada", "calibrate", "fetch-config", "succeeded", { sub: 318, start: 317.95, end: 317.95 - 2 * second, exit_code: 0, nodes: ["cpu-2"], spec: { image: "ada/calibrate:3", priority: "normal" } });
  const ensemble = job("ada", "calibrate", "train-ensemble", "succeeded", {
    sub: 318,
    start: 317.5,
    end: 6.2,
    exit_code: 0,
    nodes: ["gpu-a"],
    spec: { image: "ada/calibrate:3", after: [config.id], resources: { cpu: "8", memory: "32Gi", gpu: 1 }, max_runtime: 21600, priority: "normal" },
  });
  const checksum = job("ada", "calibrate", "checksum-weights", "succeeded", { sub: 318, start: 6.1, end: 6.1 - 2 * second, exit_code: 0, nodes: ["cpu-2"], spec: { image: "ada/calibrate:3", after: [ensemble.id], priority: "normal" } });
  job("ada", "calibrate", "notify", "succeeded", { sub: 318, start: 6, end: 6 - 2 * second, exit_code: 0, nodes: ["cpu-2"], spec: { image: "ada/calibrate:3", after: [checksum.id], priority: "normal" } });
  applied("calibrate", 318);

  // storefront has no jobs: its services are seeded above.
  applied("storefront", 95);
}

function seed(world: World): Store {
  const t = world.t0;
  const s: Store = {
    serviceEvents: new Map(),
    secrets: [],
    volumes: [],
    repos: [],
    tags: new Map(),
    lastGc: undefined,
    controls: [],
    controlPipelines: new WeakMap(),
    integrations: [],
    dashboards: [],
    pipelines: new Map(),
    idempotent: new Map(),
  };
  if (world.scenario === "setup" || world.scenario === "empty") {
    world.services = [];
    if (world.scenario === "empty") {
      s.integrations = [integration("platform", undefined, "cloudflare", "example-zone", "example.com", "ready", 0, t - 60 * DAY)];
    }
    return s;
  }

  // ------------------------------------------------------------------------------- Services
  type SvcSeed = {
    owner: string;
    name: string;
    state: Service["state"];
    r: Resources;
    replicas?: number;
    ready?: number;
    /** Minutes since it was created. */
    age: number;
    persistent?: boolean;
    /** Minutes left before a temporary service expires; negative for one that has. */
    left?: number;
    ttl?: number;
    expose?: Expose;
    pipeline?: string;
    reason?: string;
    message?: string;
    /** Minutes since it last changed state; by default a few minutes ago. */
    changed?: number;
    image?: string;
    port?: number;
    nodes?: string[];
    env?: Record<string, string>;
    secrets?: { name: string; env?: string }[];
    health?: string;
    volumes?: { name: string; path: string; read_only?: boolean }[];
  };
  const R = (cpu: string, memory: string, gpu = 0): Resources => ({ cpu, memory, gpu });
  const seeds: SvcSeed[] = [
    {
      owner: "ada",
      name: "model-api",
      state: "running",
      r: R("4", "16Gi", 1),
      replicas: 2,
      ready: 2,
      age: 9 * 24 * 60,
      persistent: true,
      expose: { public: true, access: { mode: "quark", users: ["grace", "linus"] } },
      image: "ada/model-api:3.2",
      port: 8000,
      nodes: ["gpu-a", "gpu-b"],
      env: { MODEL: "resnet-152", BATCH: "32" },
      secrets: [{ name: "hf-token", env: "HF_TOKEN" }],
      health: "/healthz",
    },
    {
      owner: "ada",
      name: "labeling-ui",
      state: "degraded",
      r: R("1", "2Gi"),
      replicas: 2,
      ready: 1,
      age: 6 * 60,
      left: 3 * 60 + 12,
      ttl: 12 * 3600,
      expose: { public: true, access: { mode: "password", secret: "labeling-password" } },
      image: "ada/labeling:0.8",
      port: 3000,
      nodes: ["cpu-1", "cpu-2"],
      reason: "unhealthy",
      message: "One of two replicas fails its health check at /healthz.",
      health: "/healthz",
    },
    {
      owner: "ada",
      name: "notebook",
      state: "running",
      r: R("2", "8Gi"),
      age: 3 * 60 + 42,
      left: 18,
      ttl: 4 * 3600,
      image: "docker.io/jupyter/base-notebook:2026-11-30",
      port: 8888,
      nodes: ["cpu-3"],
      volumes: [{ name: "scratch", path: "/home/jovyan/work" }],
    },
    {
      owner: "ada",
      name: "moons-status",
      state: "running",
      r: R("250m", "256Mi"),
      age: 42,
      left: 4 * 60 - 42,
      ttl: 4 * 3600,
      pipeline: "moons",
      image: "ada/moons:1",
      port: 8080,
      nodes: ["cpu-2"],
      health: "/healthz",
      volumes: [{ name: "moons", path: "/data", read_only: true }],
    },
    {
      owner: "ada",
      name: "search-ui",
      state: "deploying",
      r: R("1", "1Gi"),
      age: 1,
      left: 24 * 60 - 1,
      ttl: 24 * 3600,
      image: "ada/search:5.2",
      port: 8080,
      reason: "pulling",
      message: "Pulling ada/search:5.2 on cpu-3.",
    },
    {
      owner: "ada",
      name: "demo-site",
      state: "stopped",
      r: R("500m", "512Mi"),
      age: 3 * 24 * 60,
      persistent: true,
      expose: { public: true, access: { mode: "open" } },
      image: "ada/demo-site:2",
      port: 8080,
      message: "Stopped by ada. The hostname answers with a stopped page until it starts again.",
    },
    {
      owner: "ada",
      name: "broken-api",
      state: "failed",
      r: R("2", "4Gi"),
      age: 50,
      left: 60 * 5,
      ttl: 6 * 3600,
      image: "ada/broken-api:0.1",
      port: 8000,
      reason: "image_pull",
      message: "ada/broken-api:0.1 does not exist in the registry. Push it, or fix the tag.",
    },
    {
      owner: "ada",
      name: "old-preview",
      state: "expired",
      r: R("1", "2Gi"),
      age: 2 * 24 * 60,
      left: -26 * 60,
      ttl: 22 * 3600,
      image: "ada/preview:pr-412",
      port: 8080,
      message: "Its time ran out 1 day ago. Start it again to give it a new lifetime.",
    },
    { owner: "grace", name: "eval-board", state: "running", r: R("1", "4Gi"), age: 30 * 60, persistent: true, image: "grace/eval-board:1.1", port: 8080, nodes: ["cpu-1"] },
    {
      owner: "grace",
      name: "gradio-demo",
      state: "running",
      r: R("2", "8Gi", 1),
      age: 75,
      left: 5 * 60,
      ttl: 8 * 3600,
      expose: { public: false, access: { mode: "quark", users: [] } },
      image: "grace/gradio-demo:0.3",
      port: 7860,
      nodes: ["gpu-a"],
    },
    { owner: "linus", name: "metrics-proxy", state: "deploying", r: R("500m", "1Gi"), age: 2, left: 24 * 60, ttl: 24 * 3600, image: "linus/metrics-proxy:1.0", port: 9090 },
    { owner: "linus", name: "grafana-dev", state: "running", r: R("1", "2Gi"), age: 400, left: 600, ttl: 18 * 3600, image: "docker.io/grafana/grafana:11.3.0", port: 3000, nodes: ["cpu-2"] },
    { owner: "linus", name: "pg-admin", state: "running", r: R("500m", "1Gi"), age: 300, left: 700, ttl: 18 * 3600, image: "docker.io/dpage/pgadmin4:8.12", port: 80, nodes: ["cpu-3"] },
    { owner: "linus", name: "docs-preview", state: "running", r: R("250m", "512Mi"), age: 200, left: 800, ttl: 18 * 3600, image: "linus/docs:pr-88", port: 8080, nodes: ["cpu-1"] },
    { owner: "linus", name: "redis-cache", state: "running", r: R("1", "4Gi"), age: 100, left: 900, ttl: 18 * 3600, image: "docker.io/library/redis:7.4", port: 6379, nodes: ["cpu-2"] },
  ];
  if (world.scenario === "timelines") {
    // storefront: a pipeline of services only, each ended differently or not at all.
    seeds.push(
      { owner: "ada", name: "storefront", state: "running", r: R("1", "1Gi"), age: 95, left: 12 * 60, ttl: 14 * 3600, pipeline: "storefront", image: "ada/storefront:4", nodes: ["cpu-1"] },
      {
        owner: "ada",
        name: "storefront-search",
        state: "degraded",
        r: R("1", "2Gi"),
        replicas: 2,
        ready: 1,
        age: 94,
        left: 12 * 60,
        ttl: 14 * 3600,
        pipeline: "storefront",
        image: "ada/storefront-search:4",
        nodes: ["cpu-2"],
        reason: "unhealthy",
        message: "One of two replicas fails its health check.",
      },
      { owner: "ada", name: "storefront-admin", state: "stopped", r: R("500m", "512Mi"), age: 94, changed: 52, persistent: true, pipeline: "storefront", image: "ada/storefront-admin:4", message: "Stopped by ada." },
      { owner: "ada", name: "storefront-preview", state: "expired", r: R("500m", "512Mi"), age: 93, left: -33, ttl: 3600, pipeline: "storefront", image: "ada/storefront:pr-7", message: "Its time ran out 33 minutes ago." },
    );
  }
  world.services = seeds.map((x) => {
    const replicas = x.replicas ?? 1;
    const spec: ServiceSpec = {
      name: x.name,
      image: x.image ?? `${x.owner}/${x.name}:1`,
      port: x.port ?? 8080,
      replicas,
      resources: x.r,
      persistent: x.persistent || undefined,
      ttl: x.persistent ? undefined : x.ttl,
      expose: x.expose ?? { access: { mode: "quark" } },
      env: x.env,
      secrets: x.secrets,
      health: x.health ? { path: x.health } : undefined,
      volumes: x.volumes,
      pipeline: x.pipeline,
    };
    const rate = rateOf(x.r, replicas);
    const live = x.state === "running" || x.state === "degraded" || x.state === "deploying";
    const svc: Service = {
      id: `s-${randomBytes(5).toString("hex").slice(0, 10)}`,
      owner: x.owner,
      spec,
      state: x.state,
      reason: x.reason,
      message: x.message,
      ready_replicas: live ? (x.ready ?? (x.state === "deploying" ? 0 : replicas)) : 0,
      urls: urlsOf(spec, x.owner),
      internal_address: `${x.name}.quark-${x.owner}.svc.cluster.local:${spec.port}`,
      image: spec.image.includes(".") && spec.image.split("/")[0].includes(".") ? spec.image : `registry.example.com/${spec.image}`,
      expires_at: x.persistent ? undefined : iso(t + (x.left ?? 60) * MIN),
      cu: { rate: round(rate), used: round((rate * Math.min(x.age, 60 * 24 * 30)) / 60, 2), reserved: live && !x.persistent ? round((rate * Math.max(0, x.left ?? 0)) / 60, 2) : 0 },
      nodes: live ? x.nodes : undefined,
      created_at: iso(t - x.age * MIN),
      updated_at: iso(t - (x.changed ?? Math.min(x.age, 5)) * MIN),
      url: `/services/${x.name}`,
    };
    s.serviceEvents.set(svc.id, seedServiceEvents(svc));
    return svc;
  });
  const byName = (owner: string, name: string) => world.services.find((x) => x.owner === owner && x.spec.name === name)!;

  // ------------------------------------------------------------------------------- Pipelines
  // moons: prepare done, train running, evaluate waiting on it; a service, a dashboard, a control.
  const job = (owner: string, pipeline: string, name: string, state: Job["state"], o: Omit<Partial<Job>, "spec"> & { spec?: Partial<JobSpec>; sub: number; start?: number; end?: number }): Job => {
    const spec: JobSpec = { name, image: `${owner}/moons:1`, resources: { cpu: "1", memory: "512Mi", gpu: 0 }, max_runtime: 600, priority: "high", pipeline, ...o.spec };
    const rate = rateOf({ ...spec.resources, gpu: spec.resources.gpu ?? 0 }, spec.workers ?? 1);
    const ran = o.start !== undefined ? o.start - (o.end ?? 0) : 0;
    const j: Job = {
      id: `j-${randomBytes(4).toString("hex").slice(0, 6)}${name.length}`,
      owner,
      spec,
      state,
      reason: o.reason,
      message: o.message,
      queue: o.queue,
      cu: { rate: round(rate), used: round((rate * ran) / 60), reserved: state === "running" || state === "starting" ? round(Math.max(0, (rate * 600) / 3600 - (rate * ran) / 60)) : 0 },
      max_runtime: typeof spec.max_runtime === "number" ? spec.max_runtime : 600,
      image: `registry.example.com/${spec.image}`,
      attempt: 1,
      exit_code: o.exit_code,
      nodes: o.nodes,
      submitted_at: iso(t - o.sub * MIN),
      admitted_at: o.start !== undefined ? iso(t - o.start * MIN) : undefined,
      started_at: o.start !== undefined ? iso(t - o.start * MIN) : undefined,
      finished_at: o.end !== undefined ? iso(t - o.end * MIN) : undefined,
    };
    world.jobs.push(j);
    const ev: WorkloadEvent[] = [{ at: j.submitted_at, kind: "submitted", message: `Submitted by ${owner} as part of the pipeline ${pipeline}.` }];
    if (j.started_at) {
      ev.push({ at: j.started_at, kind: "started", message: "The worker started." });
    }
    if (j.finished_at) {
      ev.push({ at: j.finished_at, kind: state, message: j.message ?? (state === "succeeded" ? "Every worker exited with code 0." : "It ended.") });
    }
    world.events.set(j.id, ev);
    return j;
  };
  const prepare = job("ada", "moons", "prepare", "succeeded", {
    sub: 44,
    start: 43,
    end: 41,
    exit_code: 0,
    nodes: ["cpu-2"],
    spec: { args: ["prepare"], volumes: [{ name: "moons", path: "/data", size: "1Gi" }] },
  });
  const train = job("ada", "moons", "train", "running", {
    sub: 44,
    start: 40,
    nodes: ["cpu-2"],
    spec: { args: ["train"], after: [prepare.id], resources: { cpu: "4", memory: "2Gi", gpu: 0 }, retries: 2, env: { STEPS: "3000", BATCH: "512", LR: "0.3" } },
  });
  job("ada", "moons", "evaluate", "queued", {
    sub: 44,
    reason: "dependency",
    message: "Waiting for train to finish.",
    queue: { position: 3, waiting_on: [train.id] },
    spec: { args: ["evaluate"], after: [train.id], env: { MIN_ACCURACY: "0.85" } },
  });
  byName("ada", "moons-status");
  s.pipelines.set("ada/moons", { name: "moons", owner: "ada", created_at: iso(t - 44 * MIN) });

  // nightly-etl: extract done, transform failed, load never ran.
  const extract = job("ada", "nightly-etl", "extract", "succeeded", {
    sub: 600,
    start: 599,
    end: 560,
    exit_code: 0,
    nodes: ["cpu-1"],
    spec: { image: "ada/etl:2.1", resources: { cpu: "4", memory: "8Gi", gpu: 0 }, priority: "normal" },
  });
  const transform = job("ada", "nightly-etl", "transform", "failed", {
    sub: 600,
    start: 559,
    end: 540,
    exit_code: 1,
    reason: "exit_code",
    message: "The main container exited with code 1: column user_id is missing from shard 14.",
    nodes: ["cpu-1"],
    spec: { image: "ada/etl:2.1", after: [extract.id], resources: { cpu: "8", memory: "16Gi", gpu: 0 }, priority: "normal" },
  });
  job("ada", "nightly-etl", "load", "cancelled", {
    sub: 600,
    end: 540,
    reason: "dependency_failed",
    message: "transform failed, so it never started.",
    spec: { image: "ada/etl:2.1", after: [transform.id], priority: "normal" },
  });
  s.pipelines.set("ada/nightly-etl", { name: "nightly-etl", owner: "ada", created_at: iso(t - 600 * MIN) });

  // lr-sweep: four runs side by side, then one summary.
  const runs = ["0.001", "0.003", "0.01", "0.03"].map((lr, i) =>
    job("ada", "lr-sweep", `run-lr-${lr.replace("0.", "")}`, "succeeded", {
      sub: 1500,
      start: 1499 - i,
      end: 1430 - i * 3,
      exit_code: 0,
      nodes: [i % 2 ? "gpu-a" : "gpu-b"],
      spec: { image: "ada/trainer:1.4", env: { LR: lr }, resources: { cpu: "8", memory: "32Gi", gpu: 1 }, max_runtime: 7200, priority: "normal" },
    }),
  );
  job("ada", "lr-sweep", "summarize", "succeeded", {
    sub: 1500,
    start: 1420,
    end: 1418,
    exit_code: 0,
    nodes: ["cpu-3"],
    spec: { image: "ada/trainer:1.4", after: runs.map((r) => r.id), priority: "normal" },
  });
  s.pipelines.set("ada/lr-sweep", { name: "lr-sweep", owner: "ada", created_at: iso(t - 1500 * MIN) });

  if (world.scenario === "timelines") {
    seedTimelines(s, t, job);
  }

  const moons: Dashboard = {
    id: "d-moons",
    owner: "ada",
    spec: { name: "moons", title: "Moons training", target: { job: train.id, pipeline: "moons" }, charts: [{ title: "Training loss", query: 'train_loss{quark_id="$job"}' }] },
    builtin: false,
    url: `${world.info().base_url}/dashboards/d-moons`,
    embed_path: world.info().features.grafana ? "/grafana/d/d-moons/moons?kiosk" : "",
    created_at: iso(t - 44 * MIN),
    updated_at: iso(t - 44 * MIN),
  };
  s.dashboards.push(moons);
  addDashboards(world, moons);

  // ------------------------------------------------------------------------------- Secrets and volumes
  const sec = (owner: string, name: string, created: number, updated: number, used: string[] = []): Secret => ({
    name,
    owner,
    created_at: iso(t - created),
    updated_at: iso(t - updated),
    used_by: used.length ? used : undefined,
  });
  s.secrets = [
    sec("ada", "hf-token", 60 * DAY, 12 * DAY, [byName("ada", "model-api").id]),
    sec("ada", "labeling-password", 6 * HOUR, 6 * HOUR, [byName("ada", "labeling-ui").id]),
    sec("ada", "moons-control-password", 44 * MIN, 44 * MIN, ["c-moons"]),
    sec("ada", "wandb-api-key", 90 * DAY, 90 * DAY),
    sec("ada", "warehouse-url", 30 * DAY, 2 * DAY),
    sec("grace", "openai-compatible-key", 20 * DAY, 20 * DAY),
  ];
  const vol = (owner: string, name: string, size: string, node: string | undefined, created: number, used: string[] = []): Volume => ({
    name,
    owner,
    size,
    node,
    created_at: iso(t - created),
    used_by: used.length ? used : undefined,
  });
  s.volumes = [
    vol("ada", "moons", "1Gi", "cpu-2", 44 * MIN, [train.id, byName("ada", "moons-status").id]),
    vol("ada", "datasets-imagenet-2026-full-resolution", "500Gi", "gpu-a", 80 * DAY),
    vol("ada", "scratch", "20Gi", "cpu-3", 4 * HOUR, [byName("ada", "notebook").id]),
    vol("ada", "checkpoints", "200Gi", undefined, 2 * DAY),
    vol("ada", "tokenizer-cache", "60Gi", "gpu-a", 21 * DAY),
    vol("ada", "run-logs", "8Gi", "cpu-3", 9 * DAY),
    vol("grace", "eval-cache", "50Gi", "gpu-a", 15 * DAY),
  ];

  // ------------------------------------------------------------------------------- Images
  const digest = (seedText: string) => `sha256:${Buffer.from(seedText.padEnd(32, "x")).toString("hex").slice(0, 64).padEnd(64, "0")}`;
  const repo = (owner: string, name: string, tags: { tag: string; size: number; pushed: number; pulled?: number; in_use?: number; arm?: boolean }[], retention?: Retention) => {
    const full = `${owner}/${name}`;
    const list: ImageTag[] = tags.map((x) => ({
      repository: full,
      tag: x.tag,
      digest: digest(`${full}:${x.tag}`),
      size_bytes: x.size,
      platforms: x.arm ? ["linux/amd64", "linux/arm64"] : ["linux/amd64"],
      pushed_at: iso(t - x.pushed),
      pulled_at: x.pulled !== undefined ? iso(t - x.pulled) : undefined,
      reference: `${full}:${x.tag}`,
      in_use: x.in_use ?? 0,
    }));
    s.tags.set(full, list);
    s.repos.push({
      name: full,
      owner,
      tags: list.length,
      size_bytes: Math.round(list.reduce((a, b) => a + b.size_bytes, 0) * 0.62),
      pushed_at: list.length ? list.reduce((a, b) => (a > b.pushed_at ? a : b.pushed_at), list[0].pushed_at) : undefined,
      pulled_at: list.some((x) => x.pulled_at) ? list.filter((x) => x.pulled_at).reduce((a, b) => (a > b.pulled_at! ? a : b.pulled_at!), "") : undefined,
      retention,
    });
  };
  repo(
    "ada",
    "trainer",
    [
      { tag: "1.4", size: 6.2 * GB, pushed: 3 * DAY, pulled: 20 * MIN, in_use: 2, arm: true },
      { tag: "latest", size: 6.2 * GB, pushed: 3 * DAY, pulled: 2 * HOUR, arm: true },
      { tag: "1.3", size: 6.1 * GB, pushed: 12 * DAY, pulled: 9 * DAY },
      { tag: "1.2", size: 5.9 * GB, pushed: 26 * DAY },
      { tag: "exp-mixed-precision-bf16-long-context-ablation", size: 6.3 * GB, pushed: 4 * DAY, pulled: 4 * DAY },
    ],
    { keep_last: 5, keep_within: 30 * 86_400, keep_tags: ["latest", "release-*"], untagged_after: 86_400 },
  );
  repo("ada", "model-api", [
    { tag: "3.2", size: 2.4 * GB, pushed: 9 * DAY, pulled: 9 * DAY, in_use: 1 },
    { tag: "3.1", size: 2.4 * GB, pushed: 20 * DAY },
  ]);
  repo("ada", "moons", [{ tag: "1", size: 310 * MB, pushed: 50 * MIN, pulled: 40 * MIN, in_use: 3, arm: true }]);
  repo("ada", "search", [
    { tag: "5.2", size: 880 * MB, pushed: 5 * MIN, pulled: 1 * MIN, in_use: 2 },
    { tag: "5.1", size: 870 * MB, pushed: 8 * DAY },
  ]);
  repo("ada", "labeling", [{ tag: "0.8", size: 420 * MB, pushed: 7 * HOUR, pulled: 6 * HOUR, in_use: 1 }]);
  repo("grace", "evals", [
    { tag: "0.9", size: 3.1 * GB, pushed: 2 * DAY, pulled: 61 * MIN, in_use: 2 },
    { tag: "0.8", size: 3.0 * GB, pushed: 25 * DAY, pulled: 1 * DAY },
  ]);
  repo("grace", "eval-board", [{ tag: "1.1", size: 190 * MB, pushed: 31 * DAY, pulled: 30 * DAY, in_use: 1 }]);
  repo("grace", "hpo", [{ tag: "0.3", size: 12.4 * GB, pushed: 40 * DAY, pulled: 50 * MIN, in_use: 1 }]);
  repo("linus", "etl", [
    { tag: "2.1", size: 1.1 * GB, pushed: 10 * DAY, pulled: 21 * MIN, in_use: 1 },
    { tag: "2.0", size: 1.0 * GB, pushed: 40 * DAY },
  ]);
  repo("tomas", "tok", [{ tag: "3", size: 640 * MB, pushed: 3 * DAY, pulled: 9 * MIN, in_use: 2 }]);
  s.lastGc = { started_at: iso(t - 9 * HOUR), finished_at: iso(t - 9 * HOUR + 41_000), tags_removed: 6, manifests_removed: 9, blobs_removed: 31, bytes_freed: 14.2 * GB };

  // ------------------------------------------------------------------------------- Controls
  s.controls = [
    {
      id: "c-moons",
      owner: "ada",
      spec: {
        name: "moons-control",
        title: "Moons training",
        jobs: [train.id],
        services: [byName("ada", "moons-status").id],
        actions: ["start", "stop", "restart", "logs"],
        expose: { public: true, access: { mode: "password", secret: "moons-control-password" } },
      },
      urls: [
        { url: privateUrl("moons-control", "ada"), public: false },
        { url: "https://moons-control-ada.example.com", public: true },
      ],
      expires_at: iso(t + 4 * HOUR - 44 * MIN),
      created_at: iso(t - 44 * MIN),
    },
    {
      id: "c-demo",
      owner: "ada",
      spec: {
        name: "demo-switch",
        jobs: [],
        services: [byName("ada", "demo-site").id, byName("ada", "labeling-ui").id],
        actions: ["start", "stop"],
        expose: { access: { mode: "quark", users: ["grace"] } },
      },
      urls: [{ url: privateUrl("demo-switch", "ada"), public: false }],
      created_at: iso(t - 3 * DAY),
    },
  ];
  s.controlPipelines.set(s.controls[0], "moons");

  // ------------------------------------------------------------------------------- Integrations
  s.integrations = [
    integration("platform", undefined, "cloudflare", "example-zone", "example.com", "ready", 4, t - 60 * DAY, {
      account_id: "4f1c0e9a7b2d4c6e8a0b1c2d3e4f5a6b",
      zone: "example.com",
      tunnel_id: "8d2f-4b1a-tunnel",
      connector: true,
    }),
    integration("platform", undefined, "domain", "lab-proxy", "lab.example.org", "error", 0, t - 20 * DAY, {
      connector: true,
      message: "No name under lab.example.org reached this Quark: check-7f2a.lab.example.org answered from somewhere else. Point a wildcard record for the domain at the tunnel, then check again.",
    }),
    integration("user", "ada", "cloudflare", "side-projects", "ada.example.net", "error", 0, t - 2 * DAY, {
      account_id: "9a8b7c6d5e4f3a2b1c0d9e8f7a6b5c4d",
      zone: "example.net",
      message: "The API token cannot edit DNS records in example.net. Give it the Zone, DNS, Edit permission for the zone, then check again.",
    }),
  ];
  return s;
}

function integration(
  scope: Integration["scope"],
  owner: string | undefined,
  kind: "cloudflare" | "domain",
  name: string,
  domain: string,
  status: Integration["status"],
  hostnames: number,
  created: number,
  extra: Partial<Integration> = {},
): Integration {
  return { id: `i-${randomBytes(4).toString("hex")}`, kind, scope, owner, name, domain, connector: false, status, hostnames, created_at: iso(created), ...extra };
}

function seedServiceEvents(s: Service): WorkloadEvent[] {
  const at = (ms: number) => iso(Date.parse(s.created_at) + ms);
  const out: WorkloadEvent[] = [{ at: s.created_at, kind: "created", message: `Created by ${s.owner} with ${s.spec.replicas ?? 1} ${(s.spec.replicas ?? 1) === 1 ? "replica" : "replicas"}.` }];
  if (s.state === "failed") {
    out.push({ at: at(30_000), kind: "image_pull", message: s.message ?? "The image could not be pulled." });
    return out;
  }
  out.push({ at: at(8_000), kind: "scheduled", message: `Placed on ${s.nodes?.join(" and ") ?? "the cluster"}.` });
  out.push({ at: at(20_000), kind: "pulled", message: `Pulled ${s.image}.` });
  if (s.state !== "deploying") {
    out.push({ at: at(31_000), kind: "ready", message: "Every replica passed its health check." });
  }
  if (s.spec.expose?.public) {
    out.push({ at: at(33_000), kind: "published", message: `Published on ${s.urls.find((u) => u.public)?.url.replace("https://", "")}.` });
  }
  if (s.state === "degraded") {
    out.push({ at: iso(Date.now() - 12 * MIN), kind: "unhealthy", message: s.message ?? "A replica fails its health check." });
  }
  if (s.state === "stopped") {
    out.push({ at: iso(Date.parse(s.updated_at)), kind: "stopped", message: "Stopped by ada; replicas went to zero." });
  }
  if (s.state === "expired") {
    out.push({ at: s.expires_at ?? s.updated_at, kind: "expired", message: "Its time ran out, so its replicas were stopped." });
  }
  return out;
}

// ------------------------------------------------------------------------------------- Rules

function ttlSeconds(v: unknown): number | null {
  if (typeof v === "number") {
    return v;
  }
  if (typeof v !== "string" || !v.trim()) {
    return null;
  }
  const parts = [...v.matchAll(/(\d+)([smhdw])/g)];
  if (!parts.length || parts.map((p) => p[0]).join("") !== v.replace(/\s/g, "")) {
    return Number.NaN;
  }
  return parts.reduce((a, p) => a + Number(p[1]) * { s: 1, m: 60, h: 3600, d: 86_400, w: 604_800 }[p[2] as "s"], 0);
}

const cores = (q: string) => (q.endsWith("m") ? Number(q.slice(0, -1)) / 1000 : Number(q));
function gibOf(q: string): number {
  const m = /^(\d+(?:\.\d+)?)(Gi|Mi|Ti|G|M)?$/.exec(q ?? "");
  if (!m) {
    return Number.NaN;
  }
  const n = Number(m[1]);
  return m[2] === "Mi" ? n / 1024 : m[2] === "Ti" ? n * 1024 : m[2] === "M" ? n / 1074 : n;
}

/** Validation (service.rs) and policy (policy.rs) for a service spec, as the server checks them. */
function serviceViolations(world: World, st: Store, spec: ServiceSpec, owner: User, existing?: Service): { validation: Violation[]; policy: Violation[] } {
  const v: Violation[] = [];
  const p: Violation[] = [];
  const pol = owner.policy;
  if (!nameOk(spec.name)) {
    v.push({ field: "name", code: "invalid_name", message: "A service name is lowercase letters, digits and hyphens, starts with a letter and is at most 40 characters." });
  } else if (!existing && world.services.some((s) => s.owner === owner.username && s.spec.name === spec.name && s.state !== "expired")) {
    v.push({ field: "name", code: "conflict", message: `There is already a service called ${spec.name}. Choose another name.` });
  }
  if (!spec.image?.trim()) {
    v.push({ field: "image", code: "image_required", message: "A service needs an image." });
  } else if (/\s/.test(spec.image) || spec.image.includes("..")) {
    v.push({ field: "image", code: "invalid_image", message: `"${spec.image}" is not an image reference like ada/app:1.` });
  }
  if (!spec.port || spec.port < 1 || spec.port > 65535) {
    v.push({ field: "port", code: "invalid_port", message: "port must be between 1 and 65535." });
  }
  const replicas = spec.replicas ?? 1;
  if (replicas < 1) {
    v.push({ field: "replicas", code: "invalid_replicas", message: "A service needs at least one replica. Stop it instead of scaling to zero." });
  }
  const ttl = ttlSeconds(spec.ttl);
  if (spec.persistent && spec.ttl !== undefined && spec.ttl !== null) {
    v.push({ field: "ttl", code: "ttl_on_persistent", message: "A persistent service has no ttl. Remove one of the two." });
  }
  if (ttl !== null && (Number.isNaN(ttl) || ttl < 60)) {
    v.push({ field: "ttl", code: "invalid_ttl", message: "ttl must be at least one minute, like 30m or 1h." });
  }
  const access = spec.expose?.access ?? { mode: "quark" as const };
  if (spec.expose?.hostname && !spec.expose.public) {
    v.push({ field: "expose.hostname", code: "hostname_needs_public", message: "A custom hostname is only used when expose.public is true." });
  }
  if (spec.expose?.hostname && spec.expose.public && !/\.example\.com$/.test(spec.expose.hostname)) {
    v.push({ field: "expose.hostname", code: "domain_not_available", message: `The hostname ${spec.expose.hostname} is not under a domain this account can publish on: example.com.` });
  }
  if (access.mode === "password") {
    if (!st.secrets.some((x) => x.owner === owner.username && x.name === access.secret)) {
      v.push({ field: "expose.access.secret", code: "secret_not_found", message: `You have no secret called ${access.secret}. Set it first, then try again.` });
    }
  }
  if (access.mode === "quark") {
    (access.users ?? []).forEach((u, i) => {
      if (!world.user(u)) {
        v.push({ field: `expose.access.users[${i}]`, code: "invalid_name", message: `"${u}" is not a username.` });
      }
    });
  }
  if (!pol.create_services) {
    p.push({ field: "", code: "services_not_allowed", message: "You are not allowed to create services. Ask an admin for access." });
    return { validation: v, policy: p };
  }
  if (spec.persistent && !pol.persistent_services) {
    p.push({ field: "persistent", code: "persistent_not_allowed", message: "You are not allowed to create persistent services. Create a temporary one, or ask an admin for access." });
  }
  if (!spec.persistent && (ttl ?? 86_400) > pol.max_temporary_ttl) {
    p.push({ field: "ttl", code: "ttl_over_limit", message: `A lifetime of ${Math.round((ttl ?? 86_400) / 3600)}h is above your limit of ${Math.round(pol.max_temporary_ttl / 3600)}h.` });
  }
  if ((spec.expose?.public || access.mode === "open") && !pol.public_services) {
    p.push({ field: "expose.public", code: "public_not_allowed", message: "You are not allowed to expose services publicly. Ask an admin for access." });
  }
  if (cores(spec.resources?.cpu ?? "0") > cores(pol.max_cpu)) {
    p.push({ field: "resources.cpu", code: "cpu_over_limit", message: `${spec.resources.cpu} CPU per replica is above your limit of ${pol.max_cpu}.` });
  }
  if (gibOf(spec.resources?.memory ?? "0") > gibOf(pol.max_memory)) {
    p.push({ field: "resources.memory", code: "memory_over_limit", message: `${spec.resources.memory} memory per replica is above your limit of ${pol.max_memory}.` });
  }
  if ((spec.resources?.gpu ?? 0) > pol.max_gpu) {
    p.push({ field: "resources.gpu", code: "gpu_over_limit", message: `${spec.resources.gpu} GPUs per replica is above your limit of ${pol.max_gpu}.` });
  }
  if (replicas > pol.max_replicas) {
    p.push({ field: "replicas", code: "replicas_over_limit", message: `${replicas} replicas is above your limit of ${pol.max_replicas}.` });
  }
  const count = world.services.filter((s) => s.owner === owner.username && s.state !== "expired").length;
  if (!existing && count >= pol.max_services) {
    p.push({ field: "", code: "service_limit", message: `The owner already has ${count} services, the most their policy allows. Delete one first.` });
  }
  return { validation: v, policy: p };
}

function serviceEstimate(world: World, spec: ServiceSpec, owner: User, violations: Violation[]): Estimate {
  const rate = round(rateOf({ ...spec.resources, gpu: spec.resources.gpu ?? 0 }, spec.replicas ?? 1), 2);
  const now = Date.now();
  const monthEnd = Date.UTC(new Date(now).getUTCFullYear(), new Date(now).getUTCMonth() + 1, 1);
  const runtime = spec.persistent ? Math.ceil((monthEnd - now) / 1000) : (ttlSeconds(spec.ttl) ?? 86_400);
  const max = round((rate * runtime) / 3600, 2);
  const me = world.me(owner.username).usage;
  const fits = (w: typeof me.week) => w.limit == null || w.used + w.reserved + max <= w.limit;
  const warnings: string[] = [];
  if (spec.persistent) {
    warnings.push("Persistent services have no lifetime cap. The cost shown covers the remainder of this month.");
  }
  if (!fits(me.week) || !fits(me.month)) {
    warnings.push("It would pass your limit of units, so it can't start until the window resets.");
  }
  return {
    rate,
    max_cost: max,
    max_runtime: runtime,
    schedulable: true,
    fits_now: true,
    estimated_start: iso(now),
    queue_ahead: 0,
    week: reserving(me.week, max),
    month: reserving(me.month, max),
    within_limits: fits(me.week) && fits(me.month),
    violations,
    warnings,
    suggestions: (spec.replicas ?? 1) > 1 && !spec.health ? ["Several replicas share traffic only once they pass a health check; set one with health.path."] : [],
  };
}

function addEvent(st: Store, id: string, kind: string, message: string) {
  st.serviceEvents.set(id, [...(st.serviceEvents.get(id) ?? []), { at: iso(Date.now()), kind, message }]);
}

// ------------------------------------------------------------------------------------- Logs

const ESC = "\x1b";
function serviceLine(s: Service, i: number, replica: number): string {
  const paths = ["/v1/predict", "/healthz", "/v1/models", "/", "/static/app.js", "/api/items?page=2"];
  const path = paths[(i * 7 + replica) % paths.length];
  const status = i % 37 === 0 ? 500 : i % 13 === 0 ? 404 : 200;
  const tone = status >= 500 ? `${ESC}[31m${status}${ESC}[0m` : status >= 400 ? `${ESC}[33m${status}${ESC}[0m` : `${ESC}[32m${status}${ESC}[0m`;
  if (i === 0) {
    return `[quark] Replica ${replica} of ${s.spec.name} started on ${s.nodes?.[replica % (s.nodes?.length || 1)] ?? "the cluster"}.`;
  }
  if (i === 1) {
    return `Listening on 0.0.0.0:${s.spec.port}`;
  }
  if (s.state === "degraded" && replica === 1 && i % 5 === 0) {
    return `${ESC}[31mERROR${ESC}[0m health check failed: upstream database timed out after 5s`;
  }
  return `${replica ? "198.51.100" : "192.0.2"}.${((i * 13) % 250) + 1} - "GET ${path} HTTP/1.1" ${tone} ${(i * 97) % 4000} ${((i * 7) % 90) + 3}ms`;
}

function streamServiceLogs(ctx: ResourceCtx, s: Service) {
  const { query, res, req } = ctx;
  const replicaQ = query.get("replica");
  const stamps = query.get("timestamps") === "true";
  const follow = query.get("follow") === "true";
  const tail = Number(query.get("tail") ?? 0);
  const live = s.state === "running" || s.state === "degraded" || s.state === "deploying";
  const replicas = live ? Math.max(1, s.ready_replicas || (s.state === "deploying" ? 1 : 0)) : 0;
  if (replicaQ !== null && (!live || Number(replicaQ) >= (s.spec.replicas ?? 1))) {
    throw new ctx.Fail("invalid_request", `The service has no running replica ${replicaQ}.`, {
      violations: [{ field: "replica", code: "not_found", message: `The service has no running replica ${replicaQ}.` }],
    });
  }
  res.statusCode = 200;
  res.setHeader("Content-Type", "text/plain; charset=utf-8");
  res.setHeader("Cache-Control", "no-store");
  const start = Date.parse(s.created_at);
  const which = replicaQ !== null ? [Number(replicaQ)] : Array.from({ length: replicas }, (_, i) => i);
  const prefix = replicaQ === null && which.length > 1;
  const line = (i: number, r: number) => `${prefix ? `[r${r}] ` : ""}${stamps ? `${new Date(start + i * 9000).toISOString()} ` : ""}${serviceLine(s, i, r)}`;
  const n = live ? Math.min(600, 20 + Math.floor((Date.now() - start) / 60_000)) : 0;
  let lines: string[] = [];
  for (let i = 0; i < n; i++) {
    for (const r of which) {
      lines.push(line(i, r));
    }
  }
  if (tail > 0) {
    lines = lines.slice(-tail);
  }
  if (lines.length) {
    res.write(lines.join("\n") + "\n");
  }
  if (!follow || !live) {
    res.end();
    return;
  }
  let next = n;
  const timer = setInterval(() => {
    res.write(which.map((r) => line(next, r)).join("\n") + "\n");
    next += 1;
  }, 1500);
  req.on("close", () => clearInterval(timer));
}

// ------------------------------------------------------------------------------------- Manifests

function plan(world: World, st: Store, m: Manifest, owner: User, replace: boolean): Plan {
  const violations: Violation[] = [];
  const warnings: string[] = [];
  if (!m || typeof m !== "object" || (!m.jobs?.length && !m.services?.length && !m.dashboards?.length && !m.controls?.length)) {
    violations.push({ field: "", code: "empty_manifest", message: "The manifest has no jobs, services, dashboards or controls." });
  }
  if (m.pipeline !== undefined && !nameOk(m.pipeline)) {
    violations.push({ field: "pipeline", code: "invalid_name", message: "A pipeline name is lowercase letters, digits and hyphens, starting with a letter." });
  }
  const names = new Set<string>();
  const jobs = (m.jobs ?? []).map((j, i) => {
    for (const v of world.validate(j as JobSpec, owner.username)) {
      violations.push({ ...v, field: `jobs[${i}].${v.field}` });
    }
    if (names.has(j.name)) {
      violations.push({ field: `jobs[${i}].name`, code: "duplicate_name", message: `Two jobs in the manifest are named "${j.name}".` });
    }
    names.add(j.name);
    return j;
  });
  jobs.forEach((j, i) => {
    (j.after ?? []).forEach((a, k) => {
      if (!names.has(a) && !world.jobs.some((x) => x.id === a)) {
        violations.push({ field: `jobs[${i}].after[${k}]`, code: "not_found", message: `No job in the manifest or of yours is called ${a}.` });
      }
    });
  });
  const previous = replace && m.pipeline ? pipelineOf(world, st, owner.username, m.pipeline) : null;
  const missing = new Set<string>();
  const checkSecret = (name: string, field: string) => {
    if (!st.secrets.some((x) => x.owner === owner.username && x.name === name)) {
      missing.add(name);
      if (!violations.some((v) => v.field === field)) {
        violations.push({ field, code: "secret_not_found", message: `You have no secret called ${name}.` });
      }
    }
  };
  jobs.forEach((j, i) => j.secrets?.forEach((s, k) => checkSecret(s.name, `jobs[${i}].secrets[${k}].name`)));
  const svcNames = new Set<string>();
  (m.services ?? []).forEach((s, i) => {
    const r = serviceViolations(world, st, { ...s, replicas: s.replicas ?? 1, expose: s.expose ?? {} }, owner, previous?.services.find((x) => x.spec.name === s.name));
    for (const v of [...r.validation, ...r.policy]) {
      violations.push({ ...v, field: v.field ? `services[${i}].${v.field}` : `services[${i}]` });
    }
    s.secrets?.forEach((ref, k) => checkSecret(ref.name, `services[${i}].secrets[${k}].name`));
    if (s.expose?.access?.mode === "password") checkSecret(s.expose.access.secret, `services[${i}].expose.access.secret`);
    if (svcNames.has(s.name)) {
      violations.push({ field: `services[${i}].name`, code: "duplicate_name", message: `Two services in the manifest are named "${s.name}".` });
    }
    svcNames.add(s.name);
  });
  (m.dashboards ?? []).forEach((d, i) => {
    if (st.dashboards.some((x) => x.owner === owner.username && x.spec.name === d.name && !previous?.dashboards.includes(x))) {
      violations.push({ field: `dashboards[${i}].name`, code: "name_taken", message: `A dashboard named ${d.name} already exists.` });
    }
    if (!d.charts?.length) {
      violations.push({ field: `dashboards[${i}].charts`, code: "no_charts", message: "A dashboard needs at least one chart." });
    }
  });
  (m.controls ?? []).forEach((c, i) => {
    if (st.controls.some((x) => x.owner === owner.username && x.spec.name === c.name && !previous?.controls.includes(x))) {
      violations.push({ field: `controls[${i}].name`, code: "name_taken", message: `A control named ${c.name} already exists.` });
    }
    if (c.expose?.access?.mode === "password") checkSecret(c.expose.access.secret, `controls[${i}].expose.access.secret`);
    if (!(c.jobs?.length || c.services?.length)) {
      violations.push({ field: `controls[${i}]`, code: "no_targets", message: "A control needs at least one job or service to act on." });
    }
    if (c.expose?.access?.mode === "open") {
      violations.push({ field: `controls[${i}].expose.access`, code: "open_control", message: "A control cannot be open to everyone. Protect it with a password or Quark sign-in." });
    }
  });
  if (!replace && m.pipeline && world.jobs.some((j) => j.owner === owner.username && j.spec.pipeline === m.pipeline && !["succeeded", "failed", "cancelled", "timed_out"].includes(j.state))) {
    warnings.push(`The pipeline ${m.pipeline} still has unfinished work from an earlier apply. Applying again is refused unless you replace it.`);
  }
  // The server fills in gpu: 0 when a spec leaves it out; the estimate needs it.
  const gpu0 = <T extends { resources: ServiceSpec["resources"] }>(x: T): T => ({ ...x, resources: { ...x.resources, gpu: x.resources.gpu ?? 0 } });
  const plannedJobs = jobs.filter((j) => j?.resources).map((j) => ({ name: j.name, estimate: world.estimate(gpu0(j as JobSpec), owner.username) }));
  const plannedSvcs = (m.services ?? []).filter((s) => s?.resources).map((s) => ({ name: s.name, urls: urlsOf(s, owner.username), estimate: serviceEstimate(world, gpu0({ ...s, replicas: s.replicas ?? 1 }), owner, []) }));
  return {
    jobs: plannedJobs,
    services: plannedSvcs,
    dashboards: (m.dashboards ?? []).map(({ name }) => ({ name, action: previous?.dashboards.some((d) => d.spec.name === name) ? "replace" : "create" })),
    controls: (m.controls ?? []).map((c) => ({ name: c.name, action: previous?.controls.some((x) => x.spec.name === c.name) ? "replace" : "create", urls: urlsOf(c, owner.username) })),
    missing_secrets: [...missing].sort(),
    max_cost: round(
      plannedJobs.reduce((a, j) => a + j.estimate.max_cost, 0),
      2,
    ),
    service_rate: round(
      plannedSvcs.reduce((a, s) => a + s.estimate.rate, 0),
      2,
    ),
    violations,
    warnings,
    ok: violations.length === 0,
  };
}

function pipelineOf(world: World, st: Store, owner: string, name: string): Pipeline | null {
  // As the server reads it: a pipeline is its newest work, one job per stage. A job whose name
  // was submitted again is not the pipeline's any more.
  const newest = new Map<string, Job>();
  for (const j of world.jobs) {
    if (j.owner !== owner || j.spec.pipeline !== name) {
      continue;
    }
    const seen = newest.get(j.spec.name);
    if (!seen || Date.parse(j.submitted_at) >= Date.parse(seen.submitted_at)) {
      newest.set(j.spec.name, j);
    }
  }
  const jobs = [...newest.values()];
  const services = world.services.filter((s) => s.owner === owner && s.spec.pipeline === name);
  const meta = st.pipelines.get(`${owner}/${name}`);
  if (!meta && !jobs.length && !services.length) {
    return null;
  }
  const unfinished = jobs.some((j) => ["queued", "starting", "running"].includes(j.state));
  const state = unfinished
    ? "running"
    : jobs.some((j) => j.state === "failed" || j.state === "timed_out")
      ? "failed"
      : jobs.some((j) => j.state === "cancelled") && !jobs.some((j) => j.state === "succeeded")
        ? "cancelled"
        : jobs.some((j) => j.state === "cancelled")
          ? "failed"
          : "succeeded";
  const sum = (k: "rate" | "used" | "reserved") =>
    round(
      [...jobs, ...services].reduce((a, w) => a + w.cu[k], 0),
      2,
    );
  return {
    name,
    owner,
    state,
    jobs: [...jobs].sort((a, b) => Date.parse(a.submitted_at) - Date.parse(b.submitted_at)),
    services,
    dashboards: st.dashboards.filter((d) => d.owner === owner && d.spec.target?.pipeline === name),
    controls: st.controls.filter((c) => c.owner === owner && st.controlPipelines.get(c) === name),
    cu: { rate: sum("rate"), used: sum("used"), reserved: sum("reserved") },
    created_at: meta?.created_at ?? jobs[0]?.submitted_at ?? services[0]?.created_at,
  };
}

// ------------------------------------------------------------------------------------- Routes

/** Answers the routes this file owns; returns false for anything else. */
export async function resourceRoutes(ctx: ResourceCtx): Promise<boolean> {
  const { world, method, path, query, body, res, send, Fail } = ctx;
  // Seed on the first request of any kind, so the overview and capacity count these services too.
  if (world.users.length) {
    store(world);
  }
  if (!/^\/(services|apply|pipelines|images|registry|secrets|volumes|controls|integrations)(\/|$)/.test(path)) {
    return false;
  }
  if (world.scenario === "parts-off") {
    const off = PARTS.find(([re]) => re.test(path));
    if (off) {
      throw new Fail("not_configured", `This server does not offer ${off[1]}.`, { hint: PART_OFF_HINT });
    }
  }
  const u = ctx.me();
  const st = store(world);
  const admin = u.role === "admin";
  const idem = <T>(make: () => T): T => {
    const key = ctx.req.headers["idempotency-key"] as string | undefined;
    const k = key ? `${u.username}:${path}:${key}` : null;
    if (k && st.idempotent.has(k)) {
      return st.idempotent.get(k) as T;
    }
    const v = make();
    if (k) {
      st.idempotent.set(k, v);
    }
    return v;
  };
  const changed = (topic: string, id?: string) => world.changed({ topic, id, owner: u.username }, u.username);
  const writer = () => {
    if (u.role === "viewer") {
      throw new Fail("forbidden", "Viewers can look but not change anything.", { hint: "Ask an admin for the member role." });
    }
  };
  const svcFor = (seg: string) => {
    const s = world.services.find((x) => (x.id === seg || (x.spec.name === seg && x.owner === u.username)) && (x.owner === u.username || admin));
    if (!s) {
      throw new Fail("not_found", `No service is called ${seg}.`, { hint: "It may have been deleted, or belong to someone else." });
    }
    return s;
  };
  let m: RegExpExecArray | null;

  // ----------------------------------------------------------------------------------- Services

  if (path === "/services" && method === "GET") {
    const all = query.get("all") === "true";
    if (all && !admin) {
      throw new Fail("forbidden", "Only an admin can list everyone's services.");
    }
    const states = query.getAll("state");
    const pipeline = query.get("pipeline");
    const user = query.get("user");
    const items = world.services
      .filter((s) => (all || user ? true : s.owner === u.username))
      .filter((s) => !user || s.owner === user)
      .filter((s) => !states.length || states.includes(s.state))
      .filter((s) => !pipeline || s.spec.pipeline === pipeline)
      .sort((a, b) => Date.parse(b.created_at) - Date.parse(a.created_at));
    send(res, 200, { items, next_cursor: null });
    return true;
  }
  if (path === "/services" && method === "POST") {
    writer();
    const spec = { ...(body as ServiceSpec) };
    spec.replicas = spec.replicas ?? 1;
    spec.expose = spec.expose ?? { access: { mode: "quark" } };
    const r = serviceViolations(world, st, spec, u);
    if (query.get("dry_run") === "true") {
      if (r.validation.length) {
        throw new Fail("validation_failed", "The service spec needs fixing.", { violations: r.validation });
      }
      send(res, 200, serviceEstimate(world, spec, u, r.policy));
      return true;
    }
    if (r.validation.length || r.policy.length) {
      const policy = !r.validation.length;
      throw new Fail(policy ? "policy_denied" : "validation_failed", policy ? "Your policy doesn't allow this service." : "The service spec needs fixing.", {
        violations: [...r.validation, ...r.policy],
      });
    }
    const created = idem(() => {
      const ttl = spec.persistent ? null : (ttlSeconds(spec.ttl) ?? 86_400);
      const rate = round(rateOf({ ...spec.resources, gpu: spec.resources.gpu ?? 0 }, spec.replicas ?? 1));
      const svc: Service = {
        id: `s-${randomBytes(5).toString("hex")}`,
        owner: u.username,
        spec: { ...spec, ttl: ttl ?? undefined },
        state: "deploying",
        reason: "pulling",
        message: `Pulling ${spec.image}.`,
        ready_replicas: 0,
        urls: urlsOf(spec, u.username),
        internal_address: `${spec.name}.quark-${u.username}.svc.cluster.local:${spec.port}`,
        image: spec.image,
        expires_at: ttl ? iso(Date.now() + ttl * 1000) : undefined,
        cu: { rate, used: 0, reserved: ttl ? round((rate * ttl) / 3600, 2) : 0 },
        created_at: iso(Date.now()),
        updated_at: iso(Date.now()),
        url: `/services/${spec.name}`,
      };
      world.services.unshift(svc);
      st.serviceEvents.set(svc.id, [{ at: svc.created_at, kind: "created", message: `Created by ${u.username} with ${spec.replicas} ${spec.replicas === 1 ? "replica" : "replicas"}.` }]);
      // It comes up a few seconds later, as a real one does once its image is pulled.
      setTimeout(() => {
        if (svc.state !== "deploying") {
          return;
        }
        svc.state = "running";
        svc.reason = undefined;
        svc.message = undefined;
        svc.ready_replicas = spec.replicas ?? 1;
        svc.nodes = ["cpu-1"];
        addEvent(st, svc.id, "ready", "Every replica passed its health check.");
        changed("service", svc.id);
      }, 6000);
      return svc;
    });
    changed("service", created.id);
    send(res, 201, created);
    return true;
  }
  if ((m = /^\/services\/([\w.-]+)$/.exec(path))) {
    const s = svcFor(m[1]);
    if (method === "GET") {
      send(res, 200, s);
      return true;
    }
    if (method === "DELETE") {
      writer();
      world.services = world.services.filter((x) => x !== s);
      changed("service", s.id);
      send(res, 204);
      return true;
    }
    if (method === "PATCH") {
      writer();
      const p = body as ServicePatch;
      const next: ServiceSpec = {
        ...s.spec,
        image: p.image ?? s.spec.image,
        replicas: p.replicas ?? s.spec.replicas,
        resources: p.resources ?? s.spec.resources,
        env: p.env ?? s.spec.env,
        expose: p.expose ?? s.spec.expose,
        persistent: p.persistent ?? s.spec.persistent,
      };
      const r = serviceViolations(world, st, next, world.user(s.owner)!, s);
      const violations = [...r.validation, ...r.policy].filter((v) => v.field !== "ttl");
      let extend = 0;
      if (p.extend !== undefined) {
        const secs = ttlSeconds(p.extend);
        if (secs === null || Number.isNaN(secs) || secs < 60) {
          violations.push({ field: "extend", code: "invalid_duration", message: "extend is a duration of at least a minute, like 30m or 2h." });
        } else {
          extend = secs;
          const from = Math.max(Date.now(), Date.parse(s.expires_at ?? iso(Date.now())));
          const limit = Date.now() + world.user(s.owner)!.policy.max_temporary_ttl * 1000;
          if (from + secs * 1000 > limit) {
            violations.push({
              field: "extend",
              code: "ttl_over_limit",
              message: `That would keep it past your limit of ${Math.round(world.user(s.owner)!.policy.max_temporary_ttl / 3600)}h from now. Add less time.`,
            });
          }
        }
        if (s.spec.persistent) {
          violations.push({ field: "extend", code: "persistent", message: "A persistent service has no lifetime to extend." });
        }
      }
      if (query.get("dry_run") === "true") {
        send(res, 200, serviceEstimate(world, next, u, violations));
        return true;
      }
      if (violations.length) {
        throw new Fail(r.validation.length ? "validation_failed" : "policy_denied", "That change can't be made.", { violations });
      }
      const rolled = (p.image && p.image !== s.spec.image) || p.resources || p.env;
      s.spec = next;
      s.image = next.image;
      s.urls = urlsOf(next, s.owner);
      s.cu.rate = round(rateOf({ ...next.resources, gpu: next.resources.gpu ?? 0 }, next.replicas ?? 1));
      if (extend) {
        s.expires_at = iso(Math.max(Date.now(), Date.parse(s.expires_at ?? iso(Date.now()))) + extend * 1000);
        addEvent(st, s.id, "extended", `${u.username} added ${Math.round(extend / 60)} minutes; it now runs until ${new Date(s.expires_at).toUTCString().slice(17, 22)} UTC.`);
      }
      if (p.persistent !== undefined) {
        s.expires_at = p.persistent ? undefined : iso(Date.now() + 86_400_000);
        s.spec.ttl = p.persistent ? undefined : 86_400;
      }
      if (p.replicas !== undefined) {
        addEvent(st, s.id, "scaled", `${u.username} scaled it to ${p.replicas} ${p.replicas === 1 ? "replica" : "replicas"}.`);
        if (s.state === "running" || s.state === "degraded") {
          s.ready_replicas = Math.min(s.ready_replicas, p.replicas);
        }
      }
      if (rolled && (s.state === "running" || s.state === "degraded")) {
        s.state = "deploying";
        s.message = p.image ? `Rolling to ${p.image}.` : "Rolling the replicas.";
        addEvent(st, s.id, "rolling", s.message);
        setTimeout(() => {
          s.state = "running";
          s.message = undefined;
          s.ready_replicas = s.spec.replicas ?? 1;
          addEvent(st, s.id, "ready", "Every replica passed its health check.");
          changed("service", s.id);
        }, 5000);
      } else if (p.replicas !== undefined && (s.state === "running" || s.state === "degraded")) {
        setTimeout(() => {
          s.ready_replicas = s.spec.replicas ?? 1;
          s.state = "running";
          changed("service", s.id);
        }, 3000);
      }
      s.updated_at = iso(Date.now());
      changed("service", s.id);
      send(res, 200, s);
      return true;
    }
  }
  if ((m = /^\/services\/([\w.-]+)\/(stop|start|restart)$/.exec(path)) && method === "POST") {
    writer();
    const s = svcFor(m[1]);
    const act = m[2];
    if (act === "stop") {
      if (s.state !== "stopped") {
        s.state = "stopped";
        s.ready_replicas = 0;
        s.nodes = undefined;
        s.reason = undefined;
        s.message = `Stopped by ${u.username}. The hostname answers with a stopped page until it starts again.`;
        addEvent(st, s.id, "stopped", `Stopped by ${u.username}; replicas went to zero.`);
      }
    } else {
      if (act === "start" && s.state === "expired") {
        s.expires_at = iso(Date.now() + (typeof s.spec.ttl === "number" ? s.spec.ttl : 86_400) * 1000);
      }
      s.state = "deploying";
      s.reason = undefined;
      s.message = act === "restart" ? "Restarting its replicas one at a time." : "Starting its replicas.";
      addEvent(st, s.id, act === "restart" ? "restarting" : "starting", `${act === "restart" ? "Restarted" : "Started"} by ${u.username}.`);
      setTimeout(() => {
        s.state = "running";
        s.message = undefined;
        s.ready_replicas = s.spec.replicas ?? 1;
        s.nodes = s.nodes ?? ["cpu-1"];
        addEvent(st, s.id, "ready", "Every replica passed its health check.");
        changed("service", s.id);
      }, 4000);
    }
    s.updated_at = iso(Date.now());
    changed("service", s.id);
    send(res, 200, s);
    return true;
  }
  if ((m = /^\/services\/([\w.-]+)\/events$/.exec(path)) && method === "GET") {
    const s = svcFor(m[1]);
    send(res, 200, st.serviceEvents.get(s.id) ?? []);
    return true;
  }
  if ((m = /^\/services\/([\w.-]+)\/logs$/.exec(path)) && method === "GET") {
    streamServiceLogs(ctx, svcFor(m[1]));
    return true;
  }

  // ----------------------------------------------------------------------------------- Pipelines

  if (path === "/apply" && method === "POST") {
    writer();
    const manifest = (body ?? {}) as Manifest;
    // Like the server's Manifest (serde, deny_unknown_fields): a key it doesn't take refuses the body.
    const MANIFEST_KEYS = ["pipeline", "jobs", "services", "dashboards", "controls"];
    const unknown = Object.keys(manifest).find((k) => !MANIFEST_KEYS.includes(k));
    if (unknown) {
      throw new Fail("invalid_request", `The request body does not match what this route takes: unknown field \`${unknown}\`, expected one of ${MANIFEST_KEYS.map((k) => `\`${k}\``).join(", ")}.`);
    }
    const replace = query.get("replace") === "true";
    const p = plan(world, st, manifest, u, replace);
    if (query.get("dry_run") === "true") {
      send(res, 200, p);
      return true;
    }
    if (!p.ok) {
      throw new Fail("validation_failed", "The manifest needs fixing; nothing was created.", { violations: p.violations });
    }
    if (manifest.pipeline && !replace && world.jobs.some((j) => j.owner === u.username && j.spec.pipeline === manifest.pipeline && ["queued", "starting", "running"].includes(j.state))) {
      throw new Fail("conflict", `The pipeline ${manifest.pipeline} still has unfinished work from an earlier apply.`, { hint: "Wait for it, cancel it, or apply again with Replace on." });
    }
    const applied = idem(() => {
      const name = manifest.pipeline;
      const ids = new Map<string, string>();
      if (name && replace) {
        const old = pipelineOf(world, st, u.username, name);
        if (old) {
          st.controls = st.controls.filter((c) => !old.controls.includes(c));
          st.dashboards = st.dashboards.filter((d) => !old.dashboards.includes(d));
          removeDashboards(world, old.dashboards);
          world.services = world.services.filter((s) => !old.services.includes(s));
        }
        for (const j of world.jobs.filter((x) => x.owner === u.username && x.spec.pipeline === name)) {
          world.cancel(j, u.username);
        }
      }
      const jobs = (manifest.jobs ?? []).map((spec) => {
        const j = world.submit({ ...spec, resources: { ...spec.resources, gpu: spec.resources.gpu ?? 0 }, pipeline: name, after: spec.after?.map((a) => ids.get(a) ?? a) }, u.username, null);
        ids.set(spec.name, j.id);
        if (j.spec.after?.length) {
          j.reason = "dependency";
          j.message = `Waiting for ${spec.after?.join(", ")} to finish.`;
        }
        return j;
      });
      const services = (manifest.services ?? []).map((spec) => {
        const rate = round(rateOf({ ...spec.resources, gpu: spec.resources.gpu ?? 0 }, spec.replicas ?? 1));
        const ttl = spec.persistent ? null : (ttlSeconds(spec.ttl) ?? 86_400);
        const svc: Service = {
          id: `s-${randomBytes(5).toString("hex")}`,
          owner: u.username,
          spec: { ...spec, replicas: spec.replicas ?? 1, pipeline: name, expose: spec.expose ?? { access: { mode: "quark" } } },
          state: "deploying",
          ready_replicas: 0,
          urls: urlsOf(spec, u.username),
          internal_address: `${spec.name}.quark-${u.username}.svc.cluster.local:${spec.port}`,
          image: spec.image,
          expires_at: ttl ? iso(Date.now() + ttl * 1000) : undefined,
          cu: { rate, used: 0, reserved: ttl ? round((rate * ttl) / 3600, 2) : 0 },
          created_at: iso(Date.now()),
          updated_at: iso(Date.now()),
        };
        world.services.unshift(svc);
        st.serviceEvents.set(svc.id, [{ at: svc.created_at, kind: "created", message: `Created by ${u.username} as part of ${name ?? "a manifest"}.` }]);
        ids.set(spec.name, svc.id);
        return svc;
      });
      const dashboards = (manifest.dashboards ?? []).map((d: DashboardSpec) => {
        const dash: Dashboard = {
          id: `d-${randomBytes(4).toString("hex")}`,
          owner: u.username,
          spec: { ...d, target: { ...d.target, job: d.target?.job ? (ids.get(d.target.job) ?? d.target.job) : undefined, pipeline: name } },
          builtin: false,
          url: "",
          embed_path: "",
          created_at: iso(Date.now()),
          updated_at: iso(Date.now()),
        };
        dash.url = `${world.info().base_url}/dashboards/${dash.id}`;
        st.dashboards.push(dash);
        addDashboards(world, dash);
        return dash;
      });
      const controls = (manifest.controls ?? []).map((c: ControlSpec) => {
        const ctl: Control = {
          id: `c-${randomBytes(4).toString("hex")}`,
          owner: u.username,
          spec: { ...c, jobs: c.jobs?.map((x) => ids.get(x) ?? x), services: c.services?.map((x) => ids.get(x) ?? x) },
          urls: urlsOf(c, u.username),
          created_at: iso(Date.now()),
        };
        if (name) st.controlPipelines.set(ctl, name);
        st.controls.push(ctl);
        return ctl;
      });
      if (name) {
        st.pipelines.set(`${u.username}/${name}`, { name, owner: u.username, created_at: iso(Date.now()) });
      }
      return { pipeline: name, jobs, services, dashboards, controls, plan: p };
    });
    changed("job");
    changed("service");
    send(res, 201, applied);
    return true;
  }
  if (path === "/pipelines" && method === "GET") {
    const names = new Set<string>();
    for (const j of world.jobs.filter((x) => x.owner === u.username && x.spec.pipeline)) {
      names.add(j.spec.pipeline!);
    }
    for (const s of world.services.filter((x) => x.owner === u.username && x.spec.pipeline)) {
      names.add(s.spec.pipeline!);
    }
    const items = [...names]
      .map((n) => pipelineOf(world, st, u.username, n)!)
      .filter(Boolean)
      .sort((a, b) => Date.parse(b.created_at) - Date.parse(a.created_at));
    send(res, 200, { items, next_cursor: null });
    return true;
  }
  if ((m = /^\/pipelines\/([\w.-]+)$/.exec(path))) {
    const p = pipelineOf(world, st, u.username, m[1]);
    if (!p) {
      throw new Fail("not_found", `No pipeline is called ${m[1]}.`);
    }
    if (method === "GET") {
      send(res, 200, p);
      return true;
    }
    if (method === "DELETE") {
      writer();
      if (p.state === "running") {
        throw new Fail("conflict", `The pipeline ${p.name} still has unfinished work.`, { hint: "Cancel it first, then delete it." });
      }
      world.jobs = world.jobs.filter((j) => !(j.owner === u.username && j.spec.pipeline === p.name));
      world.services = world.services.filter((s) => !(s.owner === u.username && s.spec.pipeline === p.name));
      st.pipelines.delete(`${u.username}/${p.name}`);
      changed("job");
      changed("service");
      send(res, 204);
      return true;
    }
  }
  if ((m = /^\/pipelines\/([\w.-]+)\/cancel$/.exec(path)) && method === "POST") {
    writer();
    const p = pipelineOf(world, st, u.username, m[1]);
    if (!p) {
      throw new Fail("not_found", `No pipeline is called ${m[1]}.`);
    }
    for (const j of p.jobs) {
      world.cancel(j, u.username);
    }
    for (const s of p.services) {
      s.state = "stopped";
      s.ready_replicas = 0;
      addEvent(st, s.id, "stopped", `Stopped when ${u.username} cancelled the pipeline.`);
    }
    changed("job");
    changed("service");
    send(res, 200, pipelineOf(world, st, u.username, m[1]));
    return true;
  }

  // ----------------------------------------------------------------------------------- Images

  const repoFor = (owner: string, name: string) => {
    const r = st.repos.find((x) => x.name === `${owner}/${name}`);
    if (!r) {
      throw new Fail("not_found", `No repository is called ${owner}/${name}.`);
    }
    return r;
  };
  const canWriteRepo = (r: Repository) => {
    if (r.owner !== u.username && !admin) {
      throw new Fail("forbidden", `Only ${r.owner} or an admin can change ${r.name}.`);
    }
  };
  if (path === "/images" && method === "GET") {
    const user = query.get("user");
    const items = st.repos.filter((r) => !user || r.owner === user).sort((a, b) => Date.parse(b.pushed_at ?? "0") - Date.parse(a.pushed_at ?? "0"));
    send(res, 200, { items, next_cursor: null });
    return true;
  }
  if (path === "/registry" && method === "GET") {
    const tags = [...st.tags.values()].reduce((a, b) => a + b.length, 0);
    const usage: RegistryUsage = { repositories: st.repos.length, tags, stored_bytes: st.repos.reduce((a, r) => a + r.size_bytes, 0), free_bytes: 412 * GB, last_gc: st.lastGc };
    send(res, 200, usage);
    return true;
  }
  if ((m = /^\/images\/([\w.-]+)\/([\w.-]+)$/.exec(path))) {
    const r = repoFor(m[1], m[2]);
    if (method === "GET") {
      send(res, 200, r);
      return true;
    }
    if (method === "DELETE") {
      writer();
      canWriteRepo(r);
      const used = (st.tags.get(r.name) ?? []).filter((x) => x.in_use > 0);
      if (used.length) {
        throw new Fail("conflict", `${r.name} has tags in use: ${used.map((x) => x.tag).join(", ")}.`, { hint: "Wait for the work that runs them to finish, or delete the tags that are not in use." });
      }
      st.repos = st.repos.filter((x) => x !== r);
      st.tags.delete(r.name);
      changed("image");
      send(res, 204);
      return true;
    }
  }
  if ((m = /^\/images\/([\w.-]+)\/([\w.-]+)\/tags$/.exec(path)) && method === "GET") {
    const r = repoFor(m[1], m[2]);
    send(
      res,
      200,
      [...(st.tags.get(r.name) ?? [])].sort((a, b) => Date.parse(b.pushed_at) - Date.parse(a.pushed_at)),
    );
    return true;
  }
  if ((m = /^\/images\/([\w.-]+)\/([\w.-]+)\/tags\/([\w.-]+)$/.exec(path)) && method === "DELETE") {
    writer();
    const r = repoFor(m[1], m[2]);
    canWriteRepo(r);
    const list = st.tags.get(r.name) ?? [];
    const tag = list.find((x) => x.tag === m![3]);
    if (!tag) {
      throw new Fail("not_found", `${r.name} has no tag ${m[3]}.`);
    }
    if (tag.in_use > 0) {
      throw new Fail("conflict", `${tag.reference} is used by ${tag.in_use} unfinished ${tag.in_use === 1 ? "workload" : "workloads"}.`, { hint: "Wait for them to finish, then delete it." });
    }
    st.tags.set(
      r.name,
      list.filter((x) => x !== tag),
    );
    r.tags -= 1;
    r.size_bytes = Math.max(0, r.size_bytes - Math.round(tag.size_bytes * 0.4));
    changed("image");
    send(res, 204);
    return true;
  }
  if ((m = /^\/images\/([\w.-]+)\/([\w.-]+)\/retention$/.exec(path)) && method === "PUT") {
    writer();
    const r = repoFor(m[1], m[2]);
    canWriteRepo(r);
    const b = body as Retention | null;
    const violations: Violation[] = [];
    if (b) {
      if (b.keep_last != null && (!Number.isInteger(b.keep_last) || b.keep_last < 1 || b.keep_last > 1000)) {
        violations.push({ field: "keep_last", code: "invalid", message: "keep_last is a whole number from 1 to 1000." });
      }
      const within = ttlSeconds(b.keep_within ?? null);
      if (b.keep_within != null && (within === null || Number.isNaN(within) || within < 3600)) {
        violations.push({ field: "keep_within", code: "invalid", message: "keep_within is a duration of at least an hour, like 14d." });
      }
      (b.keep_tags ?? []).forEach((pat, i) => {
        if (!/^[A-Za-z0-9_.*-]{1,128}$/.test(pat)) {
          violations.push({ field: `keep_tags[${i}]`, code: "invalid", message: `"${pat}" is not a tag pattern. Use letters, digits, dots, dashes, underscores and *.` });
        }
      });
      const untagged = ttlSeconds(b.untagged_after ?? "24h");
      if (untagged === null || Number.isNaN(untagged) || untagged < 3600) {
        violations.push({ field: "untagged_after", code: "invalid", message: "untagged_after is a duration of at least an hour, like 24h." });
      }
      if (violations.length) {
        throw new Fail("validation_failed", "The retention rule needs fixing.", { violations });
      }
      r.retention = { keep_last: b.keep_last ?? undefined, keep_within: within ?? undefined, keep_tags: b.keep_tags ?? [], untagged_after: untagged ?? 86_400 };
    } else {
      r.retention = undefined;
    }
    changed("image");
    send(res, 200, r);
    return true;
  }

  // ----------------------------------------------------------------------------------- Secrets and volumes

  if (path === "/secrets" && method === "GET") {
    send(
      res,
      200,
      st.secrets.filter((x) => x.owner === u.username),
    );
    return true;
  }
  if ((m = /^\/secrets\/([^/]+)$/.exec(path))) {
    const name = decodeURIComponent(m[1]);
    if (method === "PUT") {
      writer();
      if (!nameOk(name)) {
        throw new Fail("validation_failed", "That secret name can't be used.", {
          violations: [{ field: "name", code: "invalid_name", message: "A secret name is lowercase letters, digits and hyphens, starts with a letter and is at most 40 characters." }],
        });
      }
      const value = (body as { value?: unknown })?.value;
      if (typeof value !== "string") {
        throw new Fail("invalid_request", "The body needs a value.");
      }
      if (Buffer.byteLength(value) > 64 * 1024) {
        throw new Fail("validation_failed", "That value is too large.", { violations: [{ field: "value", code: "too_large", message: "A secret can hold at most 64 KiB." }] });
      }
      let sec = st.secrets.find((x) => x.owner === u.username && x.name === name);
      if (sec) {
        sec.updated_at = iso(Date.now());
      } else {
        sec = { name, owner: u.username, created_at: iso(Date.now()), updated_at: iso(Date.now()) };
        st.secrets.unshift(sec);
      }
      changed("secret", name);
      send(res, 200, sec);
      return true;
    }
    if (method === "DELETE") {
      writer();
      const sec = st.secrets.find((x) => x.owner === u.username && x.name === name);
      if (!sec) {
        throw new Fail("not_found", `No secret is called ${name}.`);
      }
      if (sec.used_by?.length) {
        throw new Fail("conflict", `The secret ${name} is used by unfinished work: ${sec.used_by.join(", ")}.`, { hint: "Wait for it to finish, or cancel or delete it, then delete the secret." });
      }
      st.secrets = st.secrets.filter((x) => x !== sec);
      changed("secret", name);
      send(res, 204);
      return true;
    }
  }
  if (path === "/volumes" && method === "GET") {
    send(
      res,
      200,
      st.volumes.filter((x) => x.owner === u.username),
    );
    return true;
  }
  if ((m = /^\/volumes\/([^/]+)$/.exec(path)) && method === "DELETE") {
    writer();
    const name = decodeURIComponent(m[1]);
    const vol = st.volumes.find((x) => x.owner === u.username && x.name === name);
    if (!vol) {
      throw new Fail("not_found", `No volume is called ${name}.`);
    }
    if (vol.used_by?.length) {
      throw new Fail("conflict", `The volume ${name} is mounted by unfinished work: ${vol.used_by.join(", ")}.`, { hint: "Wait for it to finish, or cancel or delete it, then delete the volume." });
    }
    st.volumes = st.volumes.filter((x) => x !== vol);
    changed("volume", name);
    send(res, 204);
    return true;
  }

  // ----------------------------------------------------------------------------------- Controls

  if (path === "/controls" && method === "GET") {
    send(
      res,
      200,
      st.controls.filter((c) => c.owner === u.username),
    );
    return true;
  }
  if (path === "/controls" && method === "POST") {
    writer();
    const spec = body as ControlSpec;
    const violations: Violation[] = [];
    if (!nameOk(spec.name)) {
      violations.push({ field: "name", code: "invalid_name", message: "A control name is lowercase letters, digits and hyphens, starts with a letter and is at most 40 characters." });
    } else if (st.controls.some((c) => c.owner === u.username && c.spec.name === spec.name)) {
      violations.push({ field: "name", code: "conflict", message: `There is already a control called ${spec.name}.` });
    }
    if (!(spec.jobs?.length || spec.services?.length)) {
      violations.push({ field: "", code: "no_targets", message: "A control needs at least one job or service to act on." });
    }
    if (spec.expose?.access?.mode === "open") {
      violations.push({ field: "expose.access", code: "open_control", message: "A control cannot be open to everyone. Protect it with a password or Quark sign-in." });
    }
    const access = spec.expose?.access;
    if (access?.mode === "password" && !st.secrets.some((x) => x.owner === u.username && x.name === access.secret)) {
      violations.push({ field: "expose.access.secret", code: "secret_not_found", message: `You have no secret called ${access.secret}. Set it first, then try again.` });
    }
    if (spec.expose?.public && !u.policy.public_services) {
      violations.push({ field: "expose.public", code: "public_not_allowed", message: "You are not allowed to publish pages publicly. Ask an admin for access." });
    }
    if (violations.length) {
      throw new Fail("validation_failed", "The control needs fixing.", { violations });
    }
    const ctl = idem(() => {
      const c: Control = {
        id: `c-${randomBytes(4).toString("hex")}`,
        owner: u.username,
        spec: { ...spec, actions: spec.actions?.length ? spec.actions : ["start", "stop", "restart", "logs"] },
        urls: [{ url: privateUrl(spec.name, u.username), public: false }, ...(spec.expose?.public ? [{ url: `https://${host(spec.name, u.username)}.example.com`, public: true }] : [])],
        expires_at: spec.ttl ? iso(Date.now() + (ttlSeconds(spec.ttl) ?? 0) * 1000) : undefined,
        created_at: iso(Date.now()),
      };
      st.controls.unshift(c);
      return c;
    });
    send(res, 201, ctl);
    return true;
  }
  if ((m = /^\/controls\/([\w.-]+)$/.exec(path))) {
    const c = st.controls.find((x) => (x.id === m![1] || x.spec.name === m![1]) && x.owner === u.username);
    if (!c) {
      throw new Fail("not_found", `No control is called ${m[1]}.`);
    }
    if (method === "GET") {
      send(res, 200, c);
      return true;
    }
    if (method === "DELETE") {
      writer();
      st.controls = st.controls.filter((x) => x !== c);
      send(res, 204);
      return true;
    }
  }

  // ----------------------------------------------------------------------------------- Integrations

  const visible = (i: Integration) => i.scope === "platform" || i.owner === u.username || admin;
  if (path === "/integrations" && method === "GET") {
    send(res, 200, st.integrations.filter(visible));
    return true;
  }
  if ((m = /^\/integrations\/(cloudflare|domain)$/.exec(path)) && method === "POST") {
    writer();
    const platform = query.get("scope") === "platform";
    if (platform && !admin) {
      throw new Fail("forbidden", "Only an admin can connect a domain for the whole platform.");
    }
    if (!platform && !u.policy.own_integrations) {
      throw new Fail("policy_denied", "Your policy doesn't allow integrations of your own.", { hint: "Ask an admin to connect a domain for the platform, or to allow you your own." });
    }
    const violations: Violation[] = [];
    const b = (body ?? {}) as Partial<CloudflareSetup & DomainSetup>;
    const domainRe = /^([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,}$/;
    if (!b.name?.trim()) {
      violations.push({ field: "name", code: "required", message: "Give the integration a name." });
    } else if (st.integrations.some((i) => i.name === b.name && (platform ? i.scope === "platform" : i.owner === u.username))) {
      violations.push({ field: "name", code: "conflict", message: `There is already an integration called ${b.name}.` });
    }
    const kind = m[1] as "cloudflare" | "domain";
    if (kind === "cloudflare") {
      if (!/^[0-9a-f]{32}$/.test(b.account_id ?? "")) {
        violations.push({ field: "account_id", code: "invalid", message: "An account ID is 32 hexadecimal characters, from the Cloudflare dashboard's overview page." });
      }
      if (!domainRe.test(b.zone ?? "")) {
        violations.push({ field: "zone", code: "invalid", message: "A zone is a domain like example.com." });
      }
      if (b.domain && b.zone && b.domain !== b.zone && !b.domain.endsWith(`.${b.zone}`)) {
        violations.push({ field: "domain", code: "not_in_zone", message: `${b.domain} is not ${b.zone} or a name under it.` });
      }
      if (!b.api_token?.trim()) {
        violations.push({ field: "api_token", code: "required", message: "Paste the API token." });
      } else if (b.api_token.trim().length < 20) {
        violations.push({ field: "api_token", code: "invalid", message: "That is shorter than a Cloudflare API token. Copy it again from the token's page." });
      }
    } else {
      if (!domainRe.test(b.domain ?? "")) {
        violations.push({ field: "domain", code: "invalid", message: "A domain is a name like apps.example.com." });
      }
    }
    const domain = (kind === "cloudflare" ? b.domain || b.zone : b.domain) ?? "";
    const overlap = st.integrations.find((i) => domain && (i.domain === domain || domain.endsWith(`.${i.domain}`) || i.domain.endsWith(`.${domain}`)));
    if (overlap && domainRe.test(domain)) {
      violations.push({
        field: kind === "cloudflare" ? (b.domain ? "domain" : "zone") : "domain",
        code: "overlap",
        message: `${domain} overlaps ${overlap.domain}, which ${overlap.name} already uses.`,
      });
    }
    if (violations.length) {
      throw new Fail("validation_failed", "The integration needs fixing.", { violations });
    }
    const created = idem(() => {
      // A token that mentions "readonly" stands in for one missing a permission, to show that failure.
      const weak = kind === "cloudflare" && /readonly/i.test(b.api_token ?? "");
      const i = integration(platform ? "platform" : "user", platform ? undefined : u.username, kind, b.name!.trim(), domain, weak ? "error" : "pending", 0, Date.now(), {
        account_id: kind === "cloudflare" ? b.account_id : undefined,
        zone: kind === "cloudflare" ? b.zone : undefined,
        connector: kind === "cloudflare" || !!b.tunnel_token,
        message: weak
          ? `The API token cannot edit Cloudflare Tunnel for the account. Give it the Account, Cloudflare Tunnel, Edit permission, then check again.`
          : "Creating the tunnel and starting its connector.",
      });
      st.integrations.push(i);
      if (!weak) {
        setTimeout(() => {
          i.status = kind === "domain" && !b.tunnel_token ? "ready" : "ready";
          i.message = undefined;
          i.tunnel_id = kind === "cloudflare" ? `${randomBytes(4).toString("hex")}-tunnel` : i.tunnel_id;
          changed("integration", i.id);
        }, 5000);
      }
      return i;
    });
    changed("integration", created.id);
    send(res, 201, created);
    return true;
  }
  if ((m = /^\/integrations\/([\w.-]+)(\/check)?$/.exec(path))) {
    const i = st.integrations.find((x) => x.id === m![1] && visible(x));
    if (!i) {
      throw new Fail("not_found", `No integration has the ID ${m[1]}.`);
    }
    const mine = i.scope === "platform" ? admin : i.owner === u.username || admin;
    if (m[2] && method === "POST") {
      if (!mine) {
        throw new Fail("forbidden", i.scope === "platform" ? "Only an admin can check a platform integration." : `Only ${i.owner} can check this integration.`);
      }
      // Checking again: the lab domain keeps failing; anything pending settles.
      if (i.status === "pending") {
        i.status = "ready";
        i.message = undefined;
      }
      changed("integration", i.id);
      send(res, 200, i);
      return true;
    }
    if (!m[2] && method === "GET") {
      send(res, 200, i);
      return true;
    }
    if (!m[2] && method === "DELETE") {
      if (!mine) {
        throw new Fail("forbidden", i.scope === "platform" ? "Only an admin can remove a platform integration." : `Only ${i.owner} can remove this integration.`);
      }
      const published = world.services.filter((s) => s.spec.expose?.public && s.urls.some((x) => x.public && x.url.endsWith(`.${i.domain}`)));
      if (published.length || i.hostnames > 0) {
        const names = published.map((s) => `${s.spec.name} (${s.owner})`);
        throw new Fail("conflict", `${i.domain} still publishes ${names.length ? names.join(", ") : `${i.hostnames} hostnames`}.`, {
          hint: "Make those services private or delete them, then remove the integration.",
        });
      }
      st.integrations = st.integrations.filter((x) => x !== i);
      changed("integration", i.id);
      send(res, 204);
      return true;
    }
  }
  return false;
}
