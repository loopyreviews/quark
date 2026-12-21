// The mock's world: invented people, nodes, jobs in every state, services and tokens, and a small
// simulation that moves them along (running jobs burn units, finish, and let the next queued job
// start) so the dashboard's live updates have something to show. Development only: vite.config.ts
// loads this for `vite` (serve) and never for a build.
import type {
  Capacity,
  Change,
  Estimate,
  Job,
  JobSpec,
  JobState,
  MailSettings,
  Me,
  Node,
  Policy,
  Priority,
  Queue,
  Resources,
  ServerInfo,
  Service,
  Token,
  User,
  UserRef,
  UsageSeries,
  Violation,
  WindowUsage,
  WorkloadEvent,
} from "../src/api/types.ts";

// ------------------------------------------------------------------------------------- Helpers

const MIN = 60_000;
const HOUR = 60 * MIN;
const DAY = 24 * HOUR;

export const iso = (ms: number) => new Date(ms).toISOString();

export function cores(q: string): number {
  return q.endsWith("m") ? Number(q.slice(0, -1)) / 1000 : Number(q);
}

export function gib(q: string): number {
  const m = /^(\d+(?:\.\d+)?)(Gi|Mi|Ti|G|M)?$/.exec(q);
  if (!m) {
    return Number.NaN;
  }
  const n = Number(m[1]);
  switch (m[2]) {
    case "Ti":
      return n * 1024;
    case "Mi":
      return n / 1024;
    case "M":
      return n / 1073.741824;
    case "G":
      return n / 1.073741824;
    default:
      return n;
  }
}

/** The default weights (cu.rs): the largest of cores, half the GiB, and ten per GPU. */
export function rateOf(r: Resources, workers = 1): number {
  return Math.max(cores(r.cpu) * 1, gib(r.memory) * 0.5, r.gpu * 10) * workers;
}

/** A window after reserving `cost` more: what an estimate carries, as the server's does. */
export function reserving(w: WindowUsage, cost: number): WindowUsage {
  const reserved = round(w.reserved + cost);
  return { ...w, reserved, remaining: w.limit == null ? null : round(Math.max(0, w.limit - w.used - reserved)) };
}

function round(n: number, places = 4): number {
  const f = 10 ** places;
  return Math.round(n * f) / f;
}

const fmtCores = (n: number) => (Number.isInteger(n) ? String(n) : `${Math.round(n * 1000)}m`);
const fmtGi = (n: number) => (Number.isInteger(n) ? `${n}Gi` : `${Math.round(n * 1024)}Mi`);

/** The start of this week (Monday, UTC) and of this month, as the server's windows use. */
function windows(now: number) {
  const d = new Date(now);
  const day = (d.getUTCDay() + 6) % 7;
  const week = Date.UTC(d.getUTCFullYear(), d.getUTCMonth(), d.getUTCDate() - day);
  const month = Date.UTC(d.getUTCFullYear(), d.getUTCMonth(), 1);
  const monthEnd = Date.UTC(d.getUTCFullYear(), d.getUTCMonth() + 1, 1);
  return { week, weekEnd: week + 7 * DAY, month, monthEnd };
}

// -------------------------------------------------------------------------------------- Policies

const ADMIN: Policy = {
  submit_jobs: true,
  max_priority: "urgent",
  preempt: true,
  native_runtime: true,
  create_services: true,
  persistent_services: true,
  public_services: true,
  push_images: true,
  manage_dashboards: true,
  own_integrations: true,
  max_cpu: "256",
  max_memory: "1024Gi",
  max_gpu: 64,
  max_workers: 64,
  max_replicas: 32,
  max_runtime: 30 * 86_400,
  max_temporary_ttl: 7 * 86_400,
  max_running_jobs: 64,
  max_queued_jobs: 1000,
  max_services: 100,
  pools: null,
  cu_weekly: null,
  cu_monthly: null,
  registry_quota: null,
};

const MEMBER: Policy = {
  ...ADMIN,
  max_priority: "high",
  preempt: false,
  native_runtime: false,
  public_services: false,
  own_integrations: false,
  max_cpu: "8",
  max_memory: "16Gi",
  max_gpu: 1,
  max_workers: 8,
  max_replicas: 4,
  max_runtime: 24 * 3600,
  max_temporary_ttl: 24 * 3600,
  max_running_jobs: 4,
  max_queued_jobs: 50,
  max_services: 5,
  cu_weekly: 500,
  cu_monthly: 1500,
  registry_quota: "20Gi",
};

const VIEWER: Policy = {
  ...MEMBER,
  submit_jobs: false,
  max_priority: "low",
  create_services: false,
  persistent_services: false,
  push_images: false,
  manage_dashboards: false,
  max_cpu: "0",
  max_memory: "0Mi",
  max_gpu: 0,
  max_workers: 0,
  max_replicas: 0,
  max_runtime: 0,
  max_temporary_ttl: 0,
  max_running_jobs: 0,
  max_queued_jobs: 0,
  max_services: 0,
  cu_weekly: 0,
  cu_monthly: 0,
  registry_quota: "0Mi",
};

// ------------------------------------------------------------------------------------- The world

export const PASSWORD = "correct-horse-battery";
export const SETUP_TOKEN = "dev-setup-token";
export const INVITE_TOKEN = "welcome-mira";
export const DEVICE_CODE = "WXYZ-2345";

/** How the mock sends email: saved settings (SES), the server's environment, off, or failing.
 * Switch with `/__mock/mail?mode=settings|environment|off|failing`; `MOCK_MAIL` sets the first. */
export type MailMode = "settings" | "environment" | "off" | "failing";

export function mailFor(mode: MailMode): MailSettings & { failing?: boolean } {
  switch (mode) {
    case "off":
      return { source: "off", has_secret: false };
    case "environment":
      return {
        source: "environment",
        provider: "smtp",
        from: "Quark <noreply@example.com>",
        via: "SMTP (smtp.example.com:587)",
        smtp: { host: "smtp.example.com", port: 587, security: "starttls", username: "quark" },
        has_secret: false,
      };
    default:
      return {
        source: "settings",
        provider: "ses",
        from: "Quark <noreply@example.com>",
        via: "Amazon SES (eu-west-1)",
        ses: { region: "eu-west-1", access_key_id: "AKIAIOSFODNN7EXAMPLE", port: 465 },
        has_secret: true,
        updated_by: "ada",
        updated_at: iso(Date.now() - 6 * 86_400_000),
        failing: mode === "failing",
      };
  }
}

/** What the people in the world have used before the jobs below: earlier, finished work. */
const BASELINE: Record<string, { week: number; month: number }> = {
  ada: { week: 1180, month: 3920 },
  grace: { week: 412, month: 1104 },
  linus: { week: 308, month: 1538 },
  tomas: { week: 61, month: 240 },
  noor: { week: 0, month: 0 },
};

interface Account extends User {
  password: string;
}

/** `parts-off`: the default world on a server run without the registry, integrations and control pages.
 * `off` runs without metrics, Grafana and dashboards (see part2.ts). `timelines` adds pipelines
 * that stretch a timeline: all queued, one running, twenty jobs, seconds beside hours, services only. */
export type Scenario = "default" | "setup" | "empty" | "down" | "slow" | "parts-off" | "off" | "timelines";

export class World {
  readonly t0 = Date.now();
  scenario: Scenario;
  users: Account[] = [];
  nodes: Node[] = [];
  jobs: Job[] = [];
  events = new Map<string, WorkloadEvent[]>();
  services: Service[] = [];
  tokens = new Map<string, Token[]>();
  sessions = new Map<string, { username: string; csrf: string }>();
  /** Email: the settings, changes of address waiting for their link, and reset links. */
  mail: MailSettings & { failing?: boolean; secret?: string } = mailFor((process.env.MOCK_MAIL as MailMode) || "settings");
  pendingEmail = new Map<string, { email: string; expires_at: string; token: string }>();
  resetTokens = new Map<string, { username: string; expires_at: string }>();
  listeners = new Set<(c: Change, owner: string | null) => void>();
  private seq = 0;
  private timer: ReturnType<typeof setInterval> | null = null;
  private lastTick = Date.now();
  private idempotent = new Map<string, Job>();

  constructor(scenario: Scenario = "default") {
    this.scenario = scenario;
    this.seed();
  }

  // ----------------------------------------------------------------------------------- Seeding

  private seed() {
    const t = this.t0;
    const person = (username: string, display: string, role: User["role"], policy: Policy, created: number): Account => ({
      id: `u-${username}`,
      username,
      display_name: display,
      email: `${username}@example.com`,
      email_confirmed: true,
      role,
      status: "active",
      policy,
      created_at: iso(t - created),
      last_seen_at: iso(t - 3 * MIN),
      password: PASSWORD,
    });
    if (this.scenario === "setup") {
      return;
    }
    this.users = [
      person("ada", "Ada", "admin", ADMIN, 140 * DAY),
      person("grace", "Grace", "member", MEMBER, 120 * DAY),
      person("linus", "Linus", "member", MEMBER, 96 * DAY),
      person("tomas", "Tomás", "member", MEMBER, 40 * DAY),
      person("noor", "Noor", "viewer", VIEWER, 12 * DAY),
    ];

    const node = (name: string, pool: string, cpu: number, mem: number, gpu: number, ready = true): Node => ({
      name,
      ready,
      schedulable: ready,
      pool,
      runtimes: ["container"],
      capacity: { cpu: String(cpu), memory: `${mem}Gi`, gpu },
      allocatable: { cpu: String(cpu - 2), memory: `${mem - 8}Gi`, gpu },
      reserve: { cpu: "2", memory: "8Gi", gpu: 0 },
      other: { cpu: "0", memory: "0Mi", gpu: 0 },
      allocated: { cpu: "0", memory: "0Mi", gpu: 0 },
      free: { cpu: String(cpu - 2), memory: `${mem - 8}Gi`, gpu },
      capacity_rate: rateOf({ cpu: String(cpu - 2), memory: `${mem - 8}Gi`, gpu }),
      rate: 0,
      workloads: 0,
      info: { os: "linux", arch: "amd64", kubelet: "v1.31.2" },
      first_seen_at: iso(t - 200 * DAY),
      last_seen_at: iso(ready ? t : t - 2 * HOUR),
    });
    this.nodes = [
      node("gpu-a", "gpu", 64, 512, 8),
      node("gpu-b", "gpu", 64, 512, 8),
      node("cpu-1", "cpu", 32, 128, 0),
      node("cpu-2", "cpu", 32, 128, 0),
      node("cpu-3", "cpu", 32, 128, 0),
      node("cpu-4", "cpu", 32, 128, 0, false),
    ];

    if (this.scenario === "empty") {
      return;
    }

    const R = (cpu: string, memory: string, gpu = 0): Resources => ({ cpu, memory, gpu });
    type Seed = {
      owner: string;
      name: string;
      image: string;
      command?: string[];
      r: Resources;
      workers?: number;
      priority?: Priority;
      state: JobState;
      reason?: string;
      message?: string;
      held?: boolean;
      /** Minutes ago it was submitted, started and finished. */
      sub: number;
      start?: number;
      end?: number;
      runtime?: number;
      exit?: number;
      nodes?: string[];
      after?: string[];
      attempt?: number;
      retries?: number;
    };
    const seeds: Seed[] = [
      // Running
      { owner: "ada", name: "train-resnet", image: "registry.example.com/ada/trainer:1.4", command: ["python", "train.py", "--epochs", "40"], r: R("16", "128Gi", 4), workers: 2, priority: "high", state: "running", sub: 190, start: 182, nodes: ["gpu-a", "gpu-b"], runtime: 12 * 3600, retries: 1 },
      { owner: "grace", name: "eval-shards", image: "registry.example.com/grace/evals:0.9", command: ["evals", "run", "--shard", "all"], r: R("8", "16Gi", 1), state: "running", sub: 64, start: 61, nodes: ["gpu-a"], runtime: 6 * 3600 },
      { owner: "linus", name: "feature-cache", image: "registry.example.com/linus/etl:2.1", command: ["etl", "warm", "--rows", "1200000"], r: R("8", "16Gi"), state: "running", sub: 22, start: 21, nodes: ["cpu-1"], runtime: 2 * 3600 },
      { owner: "tomas", name: "tokenize-corpus", image: "registry.example.com/tomas/tok:3", r: R("4", "8Gi"), workers: 4, state: "running", sub: 15, start: 9, nodes: ["cpu-2", "cpu-3"], runtime: 3 * 3600 },
      { owner: "ada", name: "index-rebuild", image: "registry.example.com/ada/search:5.2", r: R("6", "24Gi"), state: "starting", sub: 2, start: 0.5, nodes: ["cpu-3"], runtime: 3600, message: "Pulling registry.example.com/ada/search:5.2 on cpu-3." },
      // Queued, in start order
      { owner: "ada", name: "sweep-lr-0.003", image: "registry.example.com/ada/trainer:1.4", r: R("16", "128Gi", 8), priority: "urgent", state: "queued", reason: "capacity", message: "No node has 8 free GPUs right now; gpu-a frees up when train-resnet ends.", sub: 30 },
      { owner: "grace", name: "eval-long-context", image: "registry.example.com/grace/evals:0.9", r: R("8", "16Gi", 1), priority: "high", state: "queued", reason: "quota", message: "Starting it would pass Grace's weekly limit of 500 CU: 463 are used or reserved and it may cost 60.", sub: 41 },
      { owner: "linus", name: "nightly-report", image: "registry.example.com/linus/reports:1.0", r: R("2", "4Gi"), state: "queued", reason: "dependency", message: "Waiting for feature-cache to finish.", sub: 20, after: ["feature-cache"] },
      { owner: "grace", name: "grid-search-a", image: "registry.example.com/grace/hpo:0.3", r: R("4", "8Gi"), state: "queued", reason: "behind", message: "Two jobs ahead of it go first.", sub: 12 },
      { owner: "tomas", name: "dedupe-shards", image: "registry.example.com/tomas/tok:3", r: R("8", "16Gi"), state: "queued", reason: "concurrency", message: "Tomás already has 4 jobs running, the most their role allows.", sub: 8 },
      { owner: "ada", name: "backfill-embeddings", image: "registry.example.com/ada/embed:2.0", r: R("4", "16Gi", 1), priority: "low", state: "queued", reason: "preempted", message: "Stopped for sweep-lr-0.003 after 18 minutes; it waits to run again.", sub: 95, attempt: 2, retries: 2 },
      { owner: "grace", name: "profile-tokenizer", image: "registry.example.com/grace/hpo:0.3", r: R("2", "4Gi"), state: "queued", reason: "held", message: "Grace put it on hold.", held: true, sub: 50 },
      { owner: "linus", name: "vacuum-db", image: "registry.example.com/linus/ops:1.2", r: R("1", "2Gi"), priority: "low", state: "queued", reason: "pending", message: "Just submitted.", sub: 0.2 },
      // Finished
      { owner: "ada", name: "train-resnet-smoke", image: "registry.example.com/ada/trainer:1.4", command: ["python", "train.py", "--epochs", "1"], r: R("8", "32Gi", 1), state: "succeeded", sub: 420, start: 418, end: 392, exit: 0, nodes: ["gpu-b"] },
      { owner: "ada", name: "export-onnx", image: "registry.example.com/ada/trainer:1.4", r: R("4", "16Gi"), state: "failed", reason: "exit_code", message: "The main container exited with code 2: export.py could not find checkpoint epoch-40.pt.", sub: 300, start: 298, end: 296, exit: 2, nodes: ["cpu-1"] },
      { owner: "grace", name: "eval-shards-v1", image: "registry.example.com/grace/evals:0.8", r: R("8", "16Gi", 1), state: "failed", reason: "out_of_memory", message: "Worker 0 used more than its 16Gi of memory and was stopped.", sub: 1500, start: 1490, end: 1430, exit: 137, nodes: ["gpu-b"] },
      { owner: "linus", name: "etl-backfill", image: "registry.example.com/linus/etl:2.2-rc", r: R("8", "16Gi"), state: "failed", reason: "image_pull", message: "registry.example.com/linus/etl:2.2-rc does not exist. Push it, or fix the tag.", sub: 260, start: 259, end: 255, nodes: ["cpu-2"] },
      { owner: "tomas", name: "crawl-dedupe", image: "registry.example.com/tomas/tok:3", r: R("4", "8Gi"), state: "timed_out", reason: "deadline", message: "It ran for its whole time limit of 2h and was stopped.", sub: 400, start: 398, end: 278, runtime: 7200, nodes: ["cpu-3"] },
      { owner: "grace", name: "scratch-notebook", image: "registry.example.com/grace/hpo:0.3", r: R("2", "4Gi"), state: "cancelled", reason: "cancelled", message: "Cancelled by grace.", sub: 600, start: 598, end: 570, nodes: ["cpu-1"] },
      { owner: "ada", name: "nightly-checkpoint", image: "registry.example.com/ada/trainer:1.4", r: R("4", "16Gi"), state: "succeeded", sub: 1600, start: 1598, end: 1540, exit: 0, nodes: ["cpu-2"] },
      { owner: "linus", name: "report-weekly", image: "registry.example.com/linus/reports:1.0", r: R("2", "4Gi"), state: "succeeded", sub: 2900, start: 2899, end: 2880, exit: 0, nodes: ["cpu-3"] },
      { owner: "ada", name: "warm-cache", image: "registry.example.com/ada/search:5.1", r: R("2", "8Gi"), state: "cancelled", reason: "cancelled", message: "Cancelled while queued.", sub: 3100, end: 3080 },
    ];
    // Fifty-two more finished jobs of Ada's, so the list has a second page to load.
    for (let i = 0; i < 52; i++) {
      seeds.push({
        owner: "ada",
        name: `ablation-${String(i + 1).padStart(2, "0")}`,
        image: "registry.example.com/ada/trainer:1.4",
        r: R("4", "16Gi", i % 3 === 0 ? 1 : 0),
        state: i % 7 === 3 ? "failed" : "succeeded",
        reason: i % 7 === 3 ? "exit_code" : undefined,
        message: i % 7 === 3 ? "The main container exited with code 1." : undefined,
        exit: i % 7 === 3 ? 1 : 0,
        sub: 3200 + i * 140,
        start: 3199 + i * 140,
        end: 3150 + i * 140,
        nodes: [i % 2 ? "gpu-a" : "cpu-2"],
      });
    }
    for (const s of seeds) {
      const workers = s.workers ?? 1;
      const runtime = s.runtime ?? 4 * 3600;
      const r = rateOf(s.r, workers);
      const ran = s.start !== undefined ? ((s.end ?? 0) > 0 ? s.start - (s.end ?? 0) : s.start) : 0;
      const used = round((r * ran) / 60);
      const job: Job = {
        id: this.nextId(),
        owner: s.owner,
        spec: {
          name: s.name,
          image: s.image,
          command: s.command,
          resources: s.r,
          workers,
          max_runtime: runtime,
          priority: s.priority ?? "normal",
          after: s.after,
          retries: s.retries,
        },
        state: s.state,
        reason: s.reason,
        message: s.message,
        held: s.held,
        cu: { rate: round(r), used, reserved: s.state === "succeeded" || s.state === "failed" || s.state === "cancelled" || s.state === "timed_out" ? 0 : round(Math.max(0, (r * runtime) / 3600 - used)) },
        max_runtime: runtime,
        image: s.image,
        attempt: s.attempt ?? 1,
        exit_code: s.exit,
        nodes: s.nodes,
        submitted_at: iso(t - s.sub * MIN),
        admitted_at: s.start !== undefined ? iso(t - s.start * MIN) : undefined,
        started_at: s.start !== undefined && s.state !== "starting" ? iso(t - s.start * MIN) : undefined,
        finished_at: s.end !== undefined ? iso(t - s.end * MIN) : undefined,
      };
      this.jobs.push(job);
      this.events.set(job.id, this.seedEvents(job));
    }
    this.requeue();
    this.allocate();

    const svc = (owner: string, name: string, state: Service["state"], r: Resources, replicas: number, ready: number, mins: number, message?: string): Service => ({
      id: `s-${name}`,
      owner,
      spec: { name, image: `registry.example.com/${owner}/${name}:latest`, port: 8080, replicas, resources: r },
      state,
      message,
      ready_replicas: ready,
      urls: [{ url: `https://${name}.apps.example.com`, public: false }],
      internal_address: `${name}.${owner}.svc:8080`,
      image: `registry.example.com/${owner}/${name}:latest`,
      cu: { rate: rateOf(r, replicas), used: round((rateOf(r, replicas) * mins) / 60), reserved: 0 },
      created_at: iso(t - mins * MIN),
      updated_at: iso(t - 5 * MIN),
    });
    this.services = [
      svc("ada", "model-api", "running", { cpu: "4", memory: "16Gi", gpu: 1 }, 2, 2, 2 * 24 * 60),
      svc("ada", "labeling-ui", "degraded", { cpu: "1", memory: "2Gi", gpu: 0 }, 2, 1, 6 * 60, "One of two replicas fails its health check at /healthz."),
      svc("grace", "eval-board", "running", { cpu: "1", memory: "4Gi", gpu: 0 }, 1, 1, 30 * 60),
      svc("linus", "metrics-proxy", "deploying", { cpu: "500m", memory: "1Gi", gpu: 0 }, 1, 0, 2),
    ];

    const tok = (owner: string, name: string, scopes: Token["scopes"], created: number, used?: number, expires?: number): Token => ({
      id: `t-${owner}-${name}`,
      name,
      prefix: `qk_${owner.slice(0, 2)}${name.length}x7`,
      scopes,
      created_at: iso(t - created),
      last_used_at: used !== undefined ? iso(t - used) : undefined,
      expires_at: expires !== undefined ? iso(t + expires) : undefined,
    });
    this.tokens.set("ada", [
      tok("ada", "laptop-cli", ["read", "write"], 30 * DAY, 2 * HOUR, 60 * DAY),
      tok("ada", "ci-deploy", ["read", "write", "registry"], 80 * DAY, 20 * MIN),
      tok("ada", "docker-push", ["registry"], 5 * DAY, undefined, 6 * DAY),
    ]);
    this.tokens.set("grace", [tok("grace", "notebook", ["read"], 12 * DAY, 3 * DAY, 18 * DAY)]);
  }

  private seedEvents(j: Job): WorkloadEvent[] {
    const out: WorkloadEvent[] = [{ at: j.submitted_at, kind: "submitted", message: `Submitted by ${j.owner} at ${j.spec.priority ?? "normal"} priority.` }];
    if (j.state === "queued" && j.message) {
      out.push({ at: iso(Date.parse(j.submitted_at) + 4000), kind: "queued", message: j.message });
    }
    if (j.admitted_at) {
      out.push({ at: j.admitted_at, kind: "admitted", message: `Admitted onto ${j.nodes?.join(" and ") ?? "the cluster"}.` });
      out.push({ at: iso(Date.parse(j.admitted_at) + 9000), kind: "pulled", message: `Pulled ${j.image}.` });
    }
    if (j.started_at) {
      out.push({ at: j.started_at, kind: "started", message: `${(j.spec.workers ?? 1) > 1 ? `All ${j.spec.workers} workers` : "The worker"} started.` });
    }
    if (j.finished_at) {
      const kind = j.state === "succeeded" ? "succeeded" : j.state === "cancelled" ? "cancelled" : j.state === "timed_out" ? "timed_out" : "failed";
      out.push({ at: j.finished_at, kind, message: j.message ?? (j.state === "succeeded" ? "Every worker exited with code 0." : "It ended.") });
    }
    return out;
  }

  private nextId(): string {
    this.seq += 1;
    const n = (this.t0 / 1000 + this.seq * 7919) % 36 ** 6;
    return `j-${Math.floor(n).toString(36).padStart(6, "0")}`;
  }

  // ------------------------------------------------------------------------------------ Queries

  user(username: string): Account | undefined {
    return this.users.find((u) => u.username === username);
  }

  publicUser(u: Account): User {
    const { password: _password, ...rest } = u;
    return rest;
  }

  directory(): UserRef[] {
    return this.users.map((u) => ({ username: u.username, display_name: u.display_name, role: u.role }));
  }

  info(): ServerInfo {
    return {
      name: "Quark",
      version: "0.1.0-dev",
      setup_required: this.users.length === 0,
      base_url: "http://localhost:5180",
      registry: { architectures: ["amd64", "arm64"], push_host: "registry.example.com", pull_host: "registry.example.com", insecure: false },
      // The server sends the private address as a pattern; `{label}` stands for `<service>-<owner>`.
      gateway: { private_url: "https://{label}.internal.example.com", public_domains: this.scenario === "parts-off" ? [] : ["example.com"] },
      features: {
        registry: this.scenario !== "parts-off",
        metrics: true,
        grafana: true,
        public_services: this.scenario !== "parts-off",
        native_runtime: false,
        email: this.mail.source !== "off",
      },
    };
  }

  private window(username: string, kind: "week" | "month", now = Date.now()): WindowUsage {
    const w = windows(now);
    const u = this.user(username);
    const base = BASELINE[username]?.[kind] ?? 0;
    const mine = this.jobs.filter((j) => j.owner === username);
    const used = base + mine.reduce((s, j) => s + j.cu.used, 0);
    const reserved = mine.filter((j) => j.state === "running" || j.state === "starting").reduce((s, j) => s + j.cu.reserved, 0);
    const limit = kind === "week" ? (u?.policy.cu_weekly ?? null) : (u?.policy.cu_monthly ?? null);
    return {
      kind,
      start: iso(kind === "week" ? w.week : w.month),
      end: iso(kind === "week" ? w.weekEnd : w.monthEnd),
      used: round(used, 2),
      reserved: round(reserved, 2),
      limit,
      remaining: limit == null ? null : round(Math.max(0, limit - used - reserved), 2),
    };
  }

  me(username: string): Me {
    const u = this.user(username)!;
    const rate = this.jobs.filter((j) => j.owner === username && (j.state === "running" || j.state === "starting")).reduce((s, j) => s + j.cu.rate, 0);
    const svc = this.services.filter((s) => s.owner === username && (s.state === "running" || s.state === "degraded" || s.state === "deploying")).reduce((s, x) => s + x.cu.rate, 0);
    const pending = this.pendingEmail.get(username);
    const live = pending && Date.parse(pending.expires_at) > Date.now() ? { email: pending.email, expires_at: pending.expires_at } : undefined;
    return {
      user: this.publicUser(u),
      usage: { week: this.window(username, "week"), month: this.window(username, "month"), rate: round(rate + svc, 2) },
      pending_email: live,
    };
  }

  usage(username: string) {
    return this.me(username).usage;
  }

  /** Daily units for the last days: the baseline spread over the days, plus the seeded jobs. */
  series(username: string, from: number, to: number, step: number): UsageSeries {
    const n = Math.max(1, Math.round((to - from) / (step * 1000)));
    const values: number[] = [];
    let seed = username.length * 13;
    for (let i = 0; i < n; i++) {
      seed = (seed * 9301 + 49297) % 233280;
      const weekday = new Date(from + i * step * 1000).getUTCDay();
      const quiet = weekday === 0 || weekday === 6 ? 0.35 : 1;
      const base = this.scenario === "empty" ? 0 : (BASELINE[username]?.month ?? 0) / 24;
      values.push(round(base * quiet * (0.45 + (seed / 233280) * 1.1), 1));
    }
    return { from: iso(from), to: iso(to), step, group: "total", series: [{ key: "total", values, total: round(values.reduce((a, b) => a + b, 0), 1) }] };
  }

  queue(pool: string | null): Queue {
    const inPool = (j: Job) => !pool || (j.spec.pool ?? this.poolOf(j)) === pool;
    return {
      running: this.jobs.filter((j) => (j.state === "running" || j.state === "starting") && inPool(j)),
      waiting: this.jobs
        .filter((j) => j.state === "queued" && inPool(j))
        .sort((a, b) => (a.queue?.position ?? 0) - (b.queue?.position ?? 0))
        .map((job, i) => ({ position: i + 1, job })),
    };
  }

  private poolOf(j: Job): string {
    return j.spec.resources.gpu > 0 ? "gpu" : "cpu";
  }

  capacity(): Capacity {
    const sum = (pick: (n: Node) => Resources) => {
      let cpu = 0;
      let mem = 0;
      let gpu = 0;
      for (const n of this.nodes.filter((x) => x.ready)) {
        const r = pick(n);
        cpu += cores(r.cpu);
        mem += gib(r.memory);
        gpu += r.gpu;
      }
      return { cpu: fmtCores(round(cpu, 3)), memory: fmtGi(round(mem, 3)), gpu };
    };
    const ready = this.nodes.filter((n) => n.ready);
    return {
      nodes: this.nodes.length,
      nodes_ready: ready.length,
      schedulable: sum((n) => n.allocatable),
      allocated: sum((n) => n.allocated),
      free: sum((n) => n.free),
      largest_free: ready.reduce((best, n) => (cores(n.free.cpu) > cores(best.cpu) ? n.free : best), { cpu: "0", memory: "0Mi", gpu: 0 } as Resources),
      capacity_rate: round(ready.reduce((s, n) => s + n.capacity_rate, 0), 2),
      rate: round(ready.reduce((s, n) => s + n.rate, 0), 2),
      running_jobs: this.jobs.filter((j) => j.state === "running" || j.state === "starting").length,
      queued_jobs: this.jobs.filter((j) => j.state === "queued").length,
      services: this.services.length,
      week_used: round(Object.values(BASELINE).reduce((s, b) => s + b.week, 0), 2),
      month_used: round(Object.values(BASELINE).reduce((s, b) => s + b.month, 0), 2),
    };
  }

  // --------------------------------------------------------------------------- Rules and estimates

  validate(spec: JobSpec, owner: string): Violation[] {
    const out: Violation[] = [];
    const p = this.user(owner)!.policy;
    if (!/^[a-z0-9]([a-z0-9-]{0,38}[a-z0-9])?$/.test(spec.name ?? "")) {
      out.push({ field: "name", code: "invalid_name", message: "A job name is lowercase letters, numbers and hyphens, starting and ending with a letter or number." });
    }
    if (!spec.image?.trim()) {
      out.push({ field: "image", code: "image_required", message: "A container job needs an image." });
    }
    const c = cores(spec.resources?.cpu ?? "0");
    const m = gib(spec.resources?.memory ?? "0");
    if (!(c > 0)) {
      out.push({ field: "resources.cpu", code: "cpu_required", message: "Say how much CPU each worker needs, like 2 or 500m." });
    } else if (c > cores(p.max_cpu)) {
      out.push({ field: "resources.cpu", code: "cpu_over_limit", message: `${spec.resources.cpu} CPU per worker is above your limit of ${p.max_cpu}.` });
    }
    if (!(m > 0)) {
      out.push({ field: "resources.memory", code: "memory_required", message: "Say how much memory each worker needs, like 4Gi." });
    } else if (m > gib(p.max_memory)) {
      out.push({ field: "resources.memory", code: "memory_over_limit", message: `${spec.resources.memory} memory per worker is above your limit of ${p.max_memory}.` });
    }
    if ((spec.resources?.gpu ?? 0) > p.max_gpu) {
      out.push({ field: "resources.gpu", code: "gpu_over_limit", message: `${spec.resources.gpu} GPUs per worker is above your limit of ${p.max_gpu}.` });
    }
    if ((spec.workers ?? 1) > p.max_workers) {
      out.push({ field: "workers", code: "workers_over_limit", message: `${spec.workers} workers is above your limit of ${p.max_workers}.` });
    }
    const runtime = this.runtimeOf(spec);
    if (runtime > p.max_runtime) {
      out.push({ field: "max_runtime", code: "runtime_over_limit", message: `A runtime of ${Math.round(runtime / 3600)}h is above your limit of ${Math.round(p.max_runtime / 3600)}h.` });
    }
    const rank: Record<Priority, number> = { low: 0, normal: 1, high: 2, urgent: 3 };
    if (rank[spec.priority ?? "normal"] > rank[p.max_priority]) {
      out.push({ field: "priority", code: "priority_over_limit", message: `Your role can submit up to ${p.max_priority} priority.` });
    }
    for (const dep of spec.after ?? []) {
      if (!this.jobs.some((j) => j.id === dep || (j.spec.name === dep && j.owner === owner))) {
        out.push({ field: "after", code: "not_found", message: `No job called ${dep} is yours to wait on.` });
      }
    }
    return out;
  }

  private runtimeOf(spec: JobSpec): number {
    const v = spec.max_runtime;
    if (typeof v === "number") {
      return v;
    }
    if (typeof v === "string") {
      const m = /^(\d+)([smhdw])$/.exec(v.trim());
      if (m) {
        return Number(m[1]) * { s: 1, m: 60, h: 3600, d: 86_400, w: 604_800 }[m[2] as "s"];
      }
      const parts = [...v.matchAll(/(\d+)([smhd])/g)];
      if (parts.length) {
        return parts.reduce((s, p) => s + Number(p[1]) * { s: 1, m: 60, h: 3600, d: 86_400 }[p[2] as "s"], 0);
      }
    }
    return 4 * 3600;
  }

  estimate(spec: JobSpec, owner: string): Estimate {
    const workers = spec.workers ?? 1;
    const rate = round(rateOf(spec.resources, workers), 2);
    const runtime = this.runtimeOf(spec);
    const max = round((rate * runtime) / 3600, 2);
    const week = this.window(owner, "week");
    const month = this.window(owner, "month");
    const fits = (w: WindowUsage) => w.limit == null || w.used + w.reserved + max <= w.limit;
    const gpu = spec.resources.gpu;
    const biggest = Math.max(...this.nodes.map((n) => (gpu > 0 ? n.allocatable.gpu : cores(n.allocatable.cpu))));
    const schedulable = gpu > 0 ? gpu <= biggest : cores(spec.resources.cpu) <= biggest;
    const free = this.nodes.filter((n) => n.ready && cores(n.free.cpu) >= cores(spec.resources.cpu) && n.free.gpu >= gpu && gib(n.free.memory) >= gib(spec.resources.memory));
    const ahead = this.jobs.filter((j) => j.state === "queued" && !j.held && (j.spec.priority ?? "normal") !== "low").length;
    const fitsNow = free.length >= workers && ahead === 0;
    const suggestions: string[] = [];
    const warnings: string[] = [];
    if (runtime >= 12 * 3600) {
      suggestions.push("A shorter time limit lowers the most it can cost and reserves fewer of your units.");
    }
    if (gpu > 0 && cores(spec.resources.cpu) < 4) {
      suggestions.push("GPU jobs usually want 4 or more cores to keep the GPU fed.");
    }
    if (gib(spec.resources.memory) * 0.5 > cores(spec.resources.cpu) * 2 && gpu === 0) {
      suggestions.push("Memory sets this job's rate. Asking for less would make it cheaper.");
    }
    if (!fits(week) || !fits(month)) {
      warnings.push("It may cost more than your remaining units, so it would wait in the queue until the window resets.");
    }
    return {
      rate,
      max_cost: max,
      max_runtime: runtime,
      schedulable,
      fits_now: fitsNow,
      estimated_start: fitsNow ? undefined : iso(Date.now() + (ahead + 1) * 11 * MIN),
      queue_ahead: fitsNow ? 0 : ahead,
      week: reserving(week, max),
      month: reserving(month, max),
      within_limits: fits(week) && fits(month),
      violations: this.validate(spec, owner).filter((v) => /_over_limit$/.test(v.code)),
      warnings,
      suggestions,
    };
  }

  // ------------------------------------------------------------------------------------- Changes

  submit(spec: JobSpec, owner: string, key: string | null): Job {
    const k = key ? `${owner}:${key}` : null;
    if (k && this.idempotent.has(k)) {
      return this.idempotent.get(k)!;
    }
    const workers = spec.workers ?? 1;
    const runtime = this.runtimeOf(spec);
    const rate = round(rateOf(spec.resources, workers), 2);
    const job: Job = {
      id: this.nextId(),
      owner,
      spec: { ...spec, workers, priority: spec.priority ?? "normal" },
      state: "queued",
      reason: "pending",
      message: "Just submitted.",
      cu: { rate, used: 0, reserved: round((rate * runtime) / 3600, 2) },
      max_runtime: runtime,
      image: spec.image,
      attempt: 1,
      submitted_at: iso(Date.now()),
    };
    this.jobs.unshift(job);
    this.events.set(job.id, this.seedEvents(job));
    if (k) {
      this.idempotent.set(k, job);
    }
    this.requeue();
    this.changed({ topic: "job", id: job.id, owner }, owner);
    this.changed({ topic: "queue" }, null);
    return job;
  }

  private addEvent(j: Job, kind: string, message: string) {
    const list = this.events.get(j.id) ?? [];
    list.push({ at: iso(Date.now()), kind, message });
    this.events.set(j.id, list);
  }

  cancel(j: Job, by: string) {
    if (j.state === "succeeded" || j.state === "failed" || j.state === "cancelled" || j.state === "timed_out") {
      return;
    }
    const wasRunning = j.state !== "queued";
    j.state = "cancelled";
    j.reason = "cancelled";
    j.message = wasRunning ? `Cancelled by ${by} while it ran.` : `Cancelled by ${by} while it waited.`;
    j.finished_at = iso(Date.now());
    j.cu.reserved = 0;
    j.queue = undefined;
    this.addEvent(j, "cancelled", j.message);
    this.after(j);
  }

  retry(j: Job): Job {
    j.attempt += 1;
    j.state = "queued";
    j.reason = "pending";
    j.message = `Attempt ${j.attempt} is waiting to start.`;
    j.exit_code = undefined;
    j.finished_at = undefined;
    j.started_at = undefined;
    j.admitted_at = undefined;
    j.nodes = undefined;
    j.cu.reserved = round((j.cu.rate * j.max_runtime) / 3600, 2);
    this.addEvent(j, "retried", `Retried as attempt ${j.attempt}.`);
    this.requeue();
    this.changed({ topic: "job", id: j.id, owner: j.owner }, j.owner);
    this.changed({ topic: "queue" }, null);
    return j;
  }

  patch(j: Job, patch: { priority?: Priority; held?: boolean }, by: string) {
    if (patch.priority && patch.priority !== j.spec.priority) {
      j.spec.priority = patch.priority;
      this.addEvent(j, "priority", `${by} changed its priority to ${patch.priority}.`);
    }
    if (patch.held !== undefined && patch.held !== !!j.held) {
      j.held = patch.held;
      j.reason = patch.held ? "held" : "behind";
      j.message = patch.held ? `${by === j.owner ? "You" : by} put it on hold.` : "Released; it waits its turn.";
      this.addEvent(j, patch.held ? "held" : "released", patch.held ? `Held by ${by}.` : `Released by ${by}.`);
    }
    this.requeue();
    this.changed({ topic: "job", id: j.id, owner: j.owner }, j.owner);
    this.changed({ topic: "queue" }, null);
  }

  /** Orders the queue by priority, then submission, as the scheduler does. */
  requeue() {
    const rank: Record<Priority, number> = { urgent: 0, high: 1, normal: 2, low: 3 };
    const waiting = this.jobs
      .filter((j) => j.state === "queued")
      .sort((a, b) => rank[a.spec.priority ?? "normal"] - rank[b.spec.priority ?? "normal"] || Date.parse(a.submitted_at) - Date.parse(b.submitted_at));
    waiting.forEach((j, i) => {
      j.queue = {
        position: i + 1,
        waiting_on: j.reason === "dependency" ? j.spec.after : undefined,
        estimated_start: j.held || j.reason === "quota" ? undefined : iso(Date.now() + (i + 1) * 9 * MIN),
      };
    });
  }

  /** Recomputes each node's allocation from what runs on it. */
  allocate() {
    for (const n of this.nodes) {
      let cpu = 0;
      let mem = 0;
      let gpu = 0;
      let count = 0;
      for (const j of this.jobs.filter((x) => (x.state === "running" || x.state === "starting") && x.nodes?.includes(n.name))) {
        const share = (j.spec.workers ?? 1) / (j.nodes?.length ?? 1);
        cpu += cores(j.spec.resources.cpu) * share;
        mem += gib(j.spec.resources.memory) * share;
        gpu += j.spec.resources.gpu * share;
        count += 1;
      }
      for (const s of this.services.filter((x) => x.nodes?.includes(n.name))) {
        cpu += cores(s.spec.resources.cpu);
        mem += gib(s.spec.resources.memory);
      }
      const a = n.allocatable;
      n.allocated = { cpu: fmtCores(round(cpu, 3)), memory: fmtGi(round(mem, 3)), gpu: Math.round(gpu) };
      n.free = { cpu: fmtCores(round(Math.max(0, cores(a.cpu) - cpu), 3)), memory: fmtGi(round(Math.max(0, gib(a.memory) - mem), 3)), gpu: Math.max(0, a.gpu - Math.round(gpu)) };
      n.rate = round(rateOf(n.allocated), 2);
      n.workloads = count;
    }
  }

  /**
   * Finds ready nodes with room for every worker of a job, or null when it doesn't fit now.
   * Expects `allocate()` to have run, so each node's free resources are current. Jobs without
   * GPUs try the nodes without GPUs first, so they don't take room a GPU job needs.
   */
  private place(j: Job): string[] | null {
    const need = { cpu: cores(j.spec.resources.cpu), mem: gib(j.spec.resources.memory), gpu: j.spec.resources.gpu };
    const free = this.nodes
      .filter((n) => n.ready && n.schedulable)
      .sort((a, b) => a.allocatable.gpu - b.allocatable.gpu)
      .map((n) => ({ name: n.name, cpu: cores(n.free.cpu), mem: gib(n.free.memory), gpu: n.free.gpu }));
    const chosen: string[] = [];
    for (let w = 0; w < (j.spec.workers ?? 1); w++) {
      const n = free.find((f) => f.cpu >= need.cpu && f.mem >= need.mem && f.gpu >= need.gpu);
      if (!n) {
        return null;
      }
      n.cpu -= need.cpu;
      n.mem -= need.mem;
      n.gpu -= need.gpu;
      if (!chosen.includes(n.name)) {
        chosen.push(n.name);
      }
    }
    return chosen;
  }

  /** After a job ends: the first waiting job that fits starts in its place. */
  private after(j: Job) {
    this.changed({ topic: "job", id: j.id, owner: j.owner }, j.owner);
    this.changed({ topic: "usage", owner: j.owner }, j.owner);
    this.allocate();
    // Like the real scheduler, the first waiting job in order that fits starts; one that doesn't
    // fit anywhere keeps waiting rather than being squeezed onto full nodes.
    const waiting = this.jobs
      .filter((x) => x.state === "queued" && !x.held && (x.reason === "capacity" || x.reason === "behind" || x.reason === "pending"))
      .sort((a, b) => (a.queue?.position ?? 0) - (b.queue?.position ?? 0));
    let next: Job | undefined;
    let nodes: string[] | null = null;
    for (const w of waiting) {
      nodes = this.place(w);
      if (nodes) {
        next = w;
        break;
      }
    }
    if (next && nodes) {
      next.state = "starting";
      next.reason = undefined;
      next.message = undefined;
      next.admitted_at = iso(Date.now());
      next.nodes = nodes;
      next.queue = undefined;
      this.addEvent(next, "admitted", `Admitted onto ${next.nodes.join(" and ")}.`);
      this.changed({ topic: "job", id: next.id, owner: next.owner }, next.owner);
    }
    this.requeue();
    this.allocate();
    this.changed({ topic: "queue" }, null);
    this.changed({ topic: "node" }, null);
  }

  changed(c: Change, owner: string | null) {
    for (const l of [...this.listeners]) {
      l(c, owner);
    }
  }

  // ---------------------------------------------------------------------------------- Simulation

  /** Starts the clock that moves the world along. Runs only while someone listens. */
  start() {
    if (this.timer) {
      return;
    }
    this.lastTick = Date.now();
    this.timer = setInterval(() => this.tick(), 2000);
  }

  stop() {
    if (this.timer) {
      clearInterval(this.timer);
      this.timer = null;
    }
  }

  private tickCount = 0;

  tick() {
    const now = Date.now();
    const dt = (now - this.lastTick) / 1000;
    this.lastTick = now;
    this.tickCount += 1;
    for (const j of this.jobs) {
      if (j.state === "starting" && j.admitted_at && now - Date.parse(j.admitted_at) > 8000) {
        j.state = "running";
        j.started_at = iso(now);
        j.message = undefined;
        this.addEvent(j, "started", `${(j.spec.workers ?? 1) > 1 ? `All ${j.spec.workers} workers` : "The worker"} started.`);
        this.changed({ topic: "job", id: j.id, owner: j.owner }, j.owner);
      }
      if (j.state === "running") {
        // Units accrue at the job's rate, sped up 30 times so the figures visibly move.
        const add = (j.cu.rate * dt * 30) / 3600;
        j.cu.used = round(j.cu.used + add);
        j.cu.reserved = round(Math.max(0, j.cu.reserved - add));
      }
    }
    if (this.tickCount % 3 === 0) {
      for (const j of this.jobs.filter((x) => x.state === "running")) {
        this.changed({ topic: "job", id: j.id, owner: j.owner }, j.owner);
      }
      this.changed({ topic: "usage" }, null);
    }
    // Every 45 seconds or so the shortest running job finishes, and the queue moves.
    if (this.tickCount % 23 === 0) {
      const done = this.jobs.filter((x) => x.state === "running" && x.owner !== "ada").sort((a, b) => a.cu.reserved - b.cu.reserved)[0];
      if (done) {
        done.state = "succeeded";
        done.exit_code = 0;
        done.finished_at = iso(now);
        done.cu.reserved = 0;
        done.reason = undefined;
        done.message = undefined;
        this.addEvent(done, "succeeded", "Every worker exited with code 0.");
        this.after(done);
      }
    }
  }
}

// ------------------------------------------------------------------------------------------ Logs

const C = {
  dim: "\x1b[2m",
  bold: "\x1b[1m",
  green: "\x1b[32m",
  yellow: "\x1b[33m",
  red: "\x1b[31m",
  blue: "\x1b[34m",
  cyan: "\x1b[36m",
  reset: "\x1b[0m",
};

/** A believable log for a job: setup, then progress lines, then how it ended. Deterministic per job. */
export function logLines(j: Job, count: number, from = 0): string[] {
  const out: string[] = [];
  const worker = (i: number) => ((j.spec.workers ?? 1) > 1 ? `[w${i % (j.spec.workers ?? 1)}] ` : "");
  for (let i = from; i < from + count; i++) {
    out.push(worker(i) + logLine(j, i));
  }
  return out;
}

function logLine(j: Job, i: number): string {
  const name = j.spec.name;
  if (i === 0) {
    return `${C.dim}quark${C.reset} starting ${C.bold}${name}${C.reset} attempt ${j.attempt} on ${j.nodes?.join(", ") ?? "the cluster"}`;
  }
  if (i === 1) {
    return `${C.dim}quark${C.reset} image ${j.image}`;
  }
  if (i === 2) {
    return `Resolving dependencies from requirements.lock`;
  }
  if (i === 3) {
    return `${C.green}✓${C.reset} 142 packages ready in 3.1s`;
  }
  if (i === 4) {
    return `Loading dataset shards from /data/${name} (48 shards, 312.4 GB)`;
  }
  if (i % 97 === 0) {
    return `${C.yellow}WARN${C.reset} shard ${i % 48} read slower than expected (412 MB/s); retrying with a larger buffer`;
  }
  if (i % 41 === 0) {
    const step = i * 25;
    return `${C.cyan}checkpoint${C.reset} wrote /checkpoints/${name}/step-${step}.pt (1.8 GB) in 4.2s`;
  }
  const step = i * 25;
  const loss = (2.4 * Math.exp(-i / 180) + 0.18 + ((i * 7919) % 100) / 2500).toFixed(4);
  const acc = Math.min(0.99, 0.42 + i / 900).toFixed(3);
  return `step ${String(step).padStart(6)}  loss ${C.bold}${loss}${C.reset}  acc ${acc}  lr 3.0e-4  ${C.dim}${(118 + ((i * 31) % 17)).toFixed(0)} samples/s${C.reset}`;
}

/** The last lines of a job that ended, explaining how. */
export function endLines(j: Job): string[] {
  switch (j.state) {
    case "succeeded":
      return [`${C.green}✓ done${C.reset} final loss 0.1931, accuracy 0.978`, `${C.dim}quark${C.reset} exited with code 0`];
    case "failed":
      if (j.reason === "out_of_memory") {
        return [`${C.red}Killed${C.reset}`, `${C.dim}quark${C.reset} worker 0 was stopped: it used more than its 16Gi of memory (exit code 137)`];
      }
      if (j.reason === "image_pull") {
        return [];
      }
      return [
        `Traceback (most recent call last):`,
        `  File "/app/export.py", line 58, in <module>`,
        `    state = torch.load(args.checkpoint)`,
        `${C.red}FileNotFoundError${C.reset}: [Errno 2] No such file or directory: '/checkpoints/epoch-40.pt'`,
        `${C.dim}quark${C.reset} exited with code ${j.exit_code ?? 1}`,
      ];
    case "timed_out":
      return [`${C.yellow}quark${C.reset} the time limit of ${Math.round(j.max_runtime / 3600)}h ran out; stopping the job`];
    case "cancelled":
      return [`${C.yellow}quark${C.reset} cancelled; sent SIGTERM, then SIGKILL after 30s`];
    default:
      return [];
  }
}

/** How many lines a job has written so far: more the longer it has run. */
export function linesSoFar(j: Job, now = Date.now()): number {
  if (!j.started_at || j.reason === "image_pull") {
    return j.state === "starting" ? 2 : 0;
  }
  const end = j.finished_at ? Date.parse(j.finished_at) : now;
  return Math.min(4000, 6 + Math.floor((end - Date.parse(j.started_at)) / 4000));
}
