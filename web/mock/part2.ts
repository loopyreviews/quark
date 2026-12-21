// The mock's routes for the dashboard's second part: nodes and their settings, usage by person,
// node, kind and workload, people and their policies, the platform settings, the audit log,
// dashboards and metric queries. `plugin.ts` asks `part2Route` first and falls through to its own
// routes when this answers false. Development only, like the rest of `mock/`.
//
// The `off` scenario runs the server without metrics, Grafana and dashboards: every route of
// those parts answers not_configured (501), as a real server built without them does.
import { randomBytes } from "node:crypto";
import type { IncomingMessage, ServerResponse } from "node:http";
import type {
  AuditEvent,
  Delivery,
  Chart,
  Dashboard,
  DashboardSpec,
  ErrorCode,
  ApiErrorBody,
  Invite,
  MetricSeries,
  Node,
  NodePatch,
  Policy,
  PolicyPatch,
  Resources,
  Role,
  Settings,
  User,
  UsageGroup,
  UserUsage,
  Violation,
} from "../src/api/types.ts";
import { deliverInvite } from "./mail.ts";
import { cores, gib, iso, rateOf, type World } from "./world.ts";

const MIN = 60_000;
const HOUR = 60 * MIN;
const DAY = 24 * HOUR;

type Account = NonNullable<ReturnType<World["user"]>>;

/** What the router in plugin.ts hands over: the request, the signed-in person and the way to answer. */
export interface Part2Context {
  world: World;
  method: string;
  path: string;
  query: URLSearchParams;
  body: unknown;
  /** The signed-in account; throws unauthenticated when nobody is. */
  me: () => Account;
  /** The signed-in admin; throws forbidden for anyone else. */
  admin: () => Account;
  send: (status: number, body?: unknown) => void;
  fail: (code: ErrorCode, message: string, extra?: Partial<ApiErrorBody>) => never;
}

// ------------------------------------------------------------------------------------- State

interface Part2State {
  settings: Settings;
  dashboards: Dashboard[];
  audit: AuditEvent[];
  seq: number;
}

const states = new WeakMap<World, Part2State>();

function round(n: number, places = 2): number {
  const f = 10 ** places;
  return Math.round(n * f) / f;
}

const fmtCores = (n: number) => (Number.isInteger(n) ? String(n) : `${Math.round(n * 1000)}m`);
const fmtGi = (n: number) => (Number.isInteger(n) ? `${n}Gi` : `${Math.round(n * 1024)}Mi`);

function sub(a: Resources, ...rest: Resources[]): Resources {
  let cpu = cores(a.cpu);
  let mem = gib(a.memory);
  let gpu = a.gpu;
  for (const r of rest) {
    cpu -= cores(r.cpu);
    mem -= gib(r.memory);
    gpu -= r.gpu;
  }
  return { cpu: fmtCores(round(Math.max(0, cpu), 3)), memory: fmtGi(round(Math.max(0, mem), 3)), gpu: Math.max(0, gpu) };
}

/** The policy each role gets, as the seeded people carry it before any override. */
function rolePolicies(world: World): Settings["roles"] {
  const of = (role: Role, fallback: string) => {
    const u = world.users.find((x) => x.role === role && !x.overrides) ?? world.user(fallback);
    return structuredClone(u?.policy) as Policy;
  };
  return { admin: of("admin", "ada"), member: of("member", "linus"), viewer: of("viewer", "noor") };
}

function state(world: World): Part2State {
  let s = states.get(world);
  if (s) {
    return s;
  }
  s = { settings: defaultSettings(world), dashboards: [], audit: [], seq: 0 };
  states.set(world, s);
  seedWorld(world, s);
  return s;
}

function defaultSettings(world: World): Settings {
  return {
    cu: { cpu_core: 1, memory_gib: 0.5, gpu: 10, mode: "max" },
    roles: rolePolicies(world),
    queue: { backfill: true, preemption: false },
    defaults: { job_max_runtime: 4 * 3600, job_retries: 0, service_ttl: 3600, node_reserve: { cpu: "1", memory: "2Gi", gpu: 0 }, log_retention: 30 * 86_400 },
  };
}

/** Each person's effective policy: their role's, with their own overrides on top. */
function applyPolicies(world: World, s: Part2State) {
  for (const u of world.users) {
    u.policy = { ...structuredClone(s.settings.roles[u.role]), ...(u.overrides ?? {}) } as Policy;
  }
}

function seedWorld(world: World, s: Part2State) {
  const t = world.t0;
  if (!world.users.length) {
    return;
  }
  // Overrides: Grace may use two GPUs and urgent priority; Tomás only runs on the cpu pool.
  const grace = world.user("grace");
  if (grace) {
    grace.overrides = { max_gpu: 2, max_priority: "urgent" };
  }
  const tomas = world.user("tomas");
  if (tomas) {
    tomas.overrides = { pools: ["cpu"], cu_weekly: 300 };
  }
  // A member who left: disabled, not seen for weeks.
  if (!world.user("hedy") && grace) {
    world.users.push({
      ...structuredClone(grace),
      id: "u-hedy",
      username: "hedy",
      display_name: "Hedda Okafor",
      email: "hedy@example.com",
      status: "disabled",
      overrides: undefined,
      created_at: iso(t - 300 * DAY),
      last_seen_at: iso(t - 41 * DAY),
    });
  }
  for (const u of world.users) {
    if (u.username === "linus") {
      u.last_seen_at = iso(t - 2 * DAY);
    }
    if (u.username === "noor") {
      u.last_seen_at = undefined;
    }
  }
  applyPolicies(world, s);

  // Nodes: what other tenants of the cluster hold, live use, labels and a drained node.
  for (const n of world.nodes) {
    n.labels = { "kubernetes.io/hostname": n.name, "quark.dev/pool": n.pool, "topology.kubernetes.io/zone": n.name.startsWith("gpu") ? "zone-b" : "zone-a" };
    if (n.name === "cpu-1") {
      n.other = { cpu: "4", memory: "12Gi", gpu: 0 };
    }
    if (n.name === "gpu-a") {
      n.other = { cpu: "2", memory: "16Gi", gpu: 0 };
      n.info = { ...n.info, address: "192.0.2.11" };
    }
    if (n.name === "cpu-3") {
      n.schedulable = false;
    }
    n.runtimes = n.name === "cpu-2" ? ["container", "native"] : ["container"];
  }

  // Dashboards, as the server lists them: "My work" for everyone, the platform's for admins, one
  // per job or service that exposes metrics, and the ones people made.
  const dash = (owner: string, id: string, name: string, title: string, charts: Chart[], target: DashboardSpec["target"], ago: number): Dashboard => ({
    id,
    owner,
    spec: { name, title, target, charts },
    builtin: owner === "platform",
    url: `${world.info().base_url}/dashboards/${id}`,
    embed_path: world.info().features.grafana ? `/grafana/d/${id}/${name}?kiosk` : "",
    created_at: iso(t - ago),
    updated_at: iso(t - ago / 3),
  });
  const resnet = world.jobs.find((j) => j.spec.name === "train-resnet" && j.owner === "ada")?.id ?? "j-000000";
  const evals = world.jobs.find((j) => j.spec.name === "eval-shards" && j.owner === "grace")?.id ?? "j-000001";
  const smoke = world.jobs.find((j) => j.spec.name === "train-resnet-smoke" && j.owner === "ada")?.id ?? "j-000002";
  const ch = (title: string, query: string, unit: string, legend?: string, kind: Chart["kind"] = "timeseries", width?: number): Chart => ({ title, query, kind, unit, legend, width });
  s.dashboards = [
    dash(
      "platform",
      "platform",
      "platform",
      "Quark platform",
      [
        ch("Queue depth", 'quark_queue_depth{job="quark"}', "short", "{{pool}} {{priority}}"),
        ch("Running jobs", 'quark_jobs{job="quark",state="running"}', "short", "{{quark_owner}}"),
        ch("Compute units per hour by owner", 'quark_owner_cu_rate{job="quark"}', "short", "{{quark_owner}}"),
        ch("Compute units per hour by node", 'quark_node_cu_rate{job="quark"}', "short", "{{node}}"),
        ch("Node allocation", 'quark_node_resources{job="quark",category="allocated"} / ignoring(category) quark_node_resources{job="quark",category="allocatable"}', "percentunit", "{{node}} {{resource}}"),
        ch("Registry storage", 'quark_registry_bytes{job="quark"}', "bytes", "Stored"),
      ],
      undefined,
      400 * DAY,
    ),
    dash(
      "platform",
      resnet,
      "job",
      `Job ${resnet}`,
      [
        ch("CPU usage and limit", 'rate(pod_cpu_usage_seconds_total{job="nodes",quark_id="$job"}[5m]) or quark_pod_limit{job="quark",resource="cores",quark_id="$job"}', "cores", "{{pod}} {{resource}}"),
        ch("Memory and limit", 'pod_memory_working_set_bytes{job="nodes",quark_id="$job"} or quark_pod_limit{job="quark",resource="bytes",quark_id="$job"}', "bytes", "{{pod}} {{resource}}"),
      ],
      { job: resnet },
      190 * MIN,
    ),
    dash(
      "platform",
      "s-model-api",
      "service",
      "Service s-model-api",
      [
        ch("CPU usage", 'rate(pod_cpu_usage_seconds_total{job="nodes",quark_id="$service"}[5m])', "cores", "{{pod}}"),
        ch("Memory", 'pod_memory_working_set_bytes{job="nodes",quark_id="$service"}', "bytes", "{{pod}}"),
      ],
      { service: "s-model-api" },
      2 * DAY,
    ),
    dash(
      "ada",
      "d-7ka2m1",
      "resnet-training",
      "ResNet training",
      [
        ch("Loss", 'avg by (worker) (train_loss{quark_id="$job"})', "short", "worker {{worker}}", "timeseries", 16),
        ch("Accuracy", 'max(train_accuracy_ratio{quark_id="$job"})', "percentunit", undefined, "gauge", 8),
        ch("Samples per second", 'sum(rate(train_samples_total{quark_id="$job"}[1m]))', "short", undefined, "stat", 8),
        ch("Step time", 'avg(train_step_seconds{quark_id="$job"})', "s", undefined, "stat", 8),
        ch("GPU memory per worker", 'max by (worker) (gpu_memory_used_bytes{quark_id="$job"})', "bytes", "worker {{worker}}", "bar", 8),
        ch("Checkpoints", 'train_checkpoint_bytes{quark_id="$job"}', "bytes", "step {{step}}", "table", 24),
      ],
      { job: resnet },
      9 * DAY,
    ),
    dash(
      "ada",
      "d-3pq9x0",
      "model-api",
      "Model API",
      [
        ch("Requests", 'sum(rate(http_requests_total{quark_id="$service"}[5m]))', "reqps", undefined, "timeseries", 12),
        ch("Latency p95", 'histogram_quantile(0.95, sum by (le) (rate(http_request_duration_seconds_bucket{quark_id="$service"}[5m])))', "s", undefined, "timeseries", 12),
        ch("Errors", 'sum(rate(http_requests_total{quark_id="$service",code=~"5.."}[5m])) / sum(rate(http_requests_total{quark_id="$service"}[5m]))', "percentunit", undefined, "stat", 12),
        ch("Queue depth", 'nothing_here{quark_id="$service"}', "short", undefined, "timeseries", 12),
      ],
      { service: "s-model-api" },
      30 * DAY,
    ),
    // A job that is over: its series ended with it, so its dashboard is read over its own run.
    dash(
      "ada",
      "d-5sm0k3",
      "resnet-smoke",
      "ResNet smoke test",
      [
        ch("Loss", 'train_loss{quark_id="$job"}', "short", "loss", "timeseries", 16),
        ch("Accuracy", 'train_accuracy_ratio{quark_id="$job"}', "percentunit", undefined, "stat", 8),
        ch("Samples per second", 'sum(rate(train_samples_total{quark_id="$job"}[1m]))', "short", undefined, "stat", 8),
        ch("Memory", 'pod_memory_working_set_bytes{job="nodes",quark_id="$job"}', "bytes", "{{pod}}", "timeseries", 16),
      ],
      { job: smoke },
      420 * MIN,
    ),
    dash("grace", "d-8gr4c3", "evals", "Evals", [ch("Shards done", 'sum(evals_shards_done_total{quark_id="$job"})', "short", undefined, "stat", 12)], { job: evals }, 4 * DAY),
  ];

  // The audit log: a few days of what happened, newest last as it is written.
  const ev = (minsAgo: number, actor: string, action: string, target: string | undefined, summary: string, extra: Partial<AuditEvent> = {}) => {
    s.seq += 1;
    s.audit.push({ id: s.seq, at: iso(t - minsAgo * MIN), actor, action, target, outcome: "ok", summary, ip: actor === "system" ? undefined : "192.0.2.24", ...extra });
  };
  ev(9000, "ada", "auth.setup", "ada", "ada set up Quark and became its first admin.");
  ev(8800, "ada", "user.create", "grace", "ada created the member grace and invited them.");
  ev(8790, "ada", "user.create", "linus", "ada created the member linus and invited them.");
  ev(8000, "grace", "auth.invite_accept", "grace", "grace chose a password and signed in.");
  ev(7400, "ada", "settings.update", "settings", "ada replaced the platform settings.");
  ev(6000, "ada", "user.update", "grace", "ada changed grace's policy overrides.");
  ev(5200, "ada", "node.update", "cpu-3", "ada set cpu-3 to not schedulable.");
  ev(4100, "linus", "job.submit", "j-report", "linus submitted report-weekly.", { token: "laptop-cli", agent: "claude-code" });
  ev(3000, "ada", "user.update", "hedy", "ada changed hedy's status to disabled, ending 2 sessions.");
  ev(2900, "grace", "job.submit", "j-evals", "grace submitted eval-shards-v1.");
  ev(1500, "system", "job.update", "j-evals", "eval-shards-v1 used more than its memory and was stopped.", { outcome: "error" });
  ev(1450, "tomas", "access.denied", "/api/v1/users", "tomas was refused GET /api/v1/users: only admins can list users.", { outcome: "denied" });
  ev(600, "grace", "job.cancel", "scratch-notebook", "grace cancelled scratch-notebook.");
  ev(400, "ada", "token.create", "ci-deploy", "ada created the token ci-deploy with read, write and registry.", { agent: "codex" });
  ev(260, "linus", "job.submit", "etl-backfill", "linus submitted etl-backfill.", { token: "laptop-cli", agent: "claude-code" });
  ev(190, "ada", "job.submit", "train-resnet", "ada submitted train-resnet at high priority.", { token: "laptop-cli", agent: "claude-code" });
  ev(95, "system", "job.update", "backfill-embeddings", "backfill-embeddings was preempted for sweep-lr-0.003 and waits to run again.");
  ev(64, "grace", "job.submit", "eval-shards", "grace submitted eval-shards.", { token: "notebook" });
  ev(41, "grace", "job.submit", "eval-long-context", "grace submitted eval-long-context; it waits on her weekly limit.");
  ev(30, "ada", "job.submit", "sweep-lr-0.003", "ada submitted sweep-lr-0.003 at urgent priority.", { token: "laptop-cli", agent: "claude-code" });
  ev(12, "tomas", "user.update", "grace", "tomas was refused PATCH /api/v1/users/grace: only admins can change other people's accounts.", { outcome: "denied", agent: "cursor" });
  ev(2, "ada", "job.submit", "index-rebuild", "ada submitted index-rebuild.");
}

export function audit(world: World, actor: string, action: string, target: string | undefined, summary: string, outcome: AuditEvent["outcome"] = "ok") {
  const s = state(world);
  s.seq += 1;
  s.audit.push({ id: s.seq, at: iso(Date.now()), actor, action, target, outcome, summary, ip: "192.0.2.24" });
}

// ------------------------------------------------------------------------------------- Nodes

/** The node as the server shows it: free is what is left after the reserve, other tenants and Quark. */
function nodeView(n: Node): Node {
  const free = sub(n.allocatable, n.reserve, n.other, n.allocated);
  const room = sub(n.allocatable, n.reserve, n.other);
  const busy = n.ready ? cores(n.allocated.cpu) * 0.72 + cores(n.other.cpu) * 0.5 : 0;
  return {
    ...n,
    free,
    capacity_rate: round(rateOf(room)),
    usage: n.ready ? { cpu: fmtCores(round(busy, 1)), memory: fmtGi(Math.round(gib(n.allocated.memory) * 0.64 + gib(n.other.memory) * 0.8)) } : undefined,
  };
}

function nodeRoutes(c: Part2Context): boolean {
  const { world, method, path } = c;
  let m: RegExpExecArray | null;
  if (path === "/nodes" && method === "GET") {
    c.me();
    c.send(200, world.nodes.map(nodeView));
    return true;
  }
  if ((m = /^\/nodes\/([\w.-]+)$/.exec(path))) {
    const name = decodeURIComponent(m[1]);
    const n = world.nodes.find((x) => x.name === name);
    if (method === "GET") {
      c.me();
      if (!n) {
        c.fail("not_found", `No node is called ${name}.`, { hint: "GET /nodes lists every node Quark knows." });
      }
      c.send(200, nodeView(n));
      return true;
    }
    if (method === "PATCH") {
      const a = c.admin();
      if (!n) {
        c.fail("not_found", `No node is called ${name}.`);
      }
      const p = (c.body ?? {}) as NodePatch;
      if (p.pool !== undefined && !/^[a-z0-9]([a-z0-9-]{0,38}[a-z0-9])?$/.test(p.pool)) {
        c.fail("invalid_request", "The pool is not a valid name.", {
          violations: [{ field: "pool", code: "invalid_name", message: "A pool name is lowercase letters, numbers and hyphens, up to 40, starting and ending with a letter or number." }],
        });
      }
      if (p.reserve) {
        const r = p.reserve;
        if (!(cores(r.cpu) >= 0) || !(gib(r.memory) >= 0) || cores(r.cpu) > cores(n.allocatable.cpu) || gib(r.memory) > gib(n.allocatable.memory) || r.gpu > n.allocatable.gpu) {
          c.fail("invalid_request", `The reserve cannot be more than what the node has: ${n.allocatable.cpu} CPU, ${n.allocatable.memory} memory, ${n.allocatable.gpu} GPU.`, {
            violations: [{ field: "reserve", code: "over_allocatable", message: `The reserve cannot be more than what the node has: ${n.allocatable.cpu} CPU, ${n.allocatable.memory} memory, ${n.allocatable.gpu} GPU.` }],
          });
        }
        n.reserve = { cpu: r.cpu, memory: r.memory, gpu: r.gpu };
      }
      if (p.pool !== undefined) {
        n.pool = p.pool;
      }
      if (p.schedulable !== undefined) {
        n.schedulable = p.schedulable;
      }
      audit(world, a.username, "node.update", name, `${a.username} changed ${name}.`);
      world.changed({ topic: "node", id: name }, null);
      c.send(200, nodeView(n));
      return true;
    }
  }
  return false;
}

// ------------------------------------------------------------------------------------- Usage

const NODE_SHARE: Record<string, number> = { "gpu-a": 0.34, "gpu-b": 0.27, "cpu-1": 0.14, "cpu-2": 0.13, "cpu-3": 0.12 };

function usageRoutes(c: Part2Context): boolean {
  const { world, method, path, query } = c;
  if (path === "/usage" && method === "GET") {
    const u = c.me();
    const who = query.get("user");
    if (who && who !== u.username) {
      c.admin();
      if (!world.user(who)) {
        c.fail("not_found", `No user is called ${who}.`);
      }
      c.send(200, world.usage(who));
      return true;
    }
    c.send(200, world.usage(u.username));
    return true;
  }
  if (path === "/usage/users" && method === "GET") {
    c.admin();
    const rows: UserUsage[] = world.users.map((u) => {
      const mine = world.jobs.filter((j) => j.owner === u.username);
      return {
        username: u.username,
        display_name: u.display_name,
        ...world.usage(u.username),
        running_jobs: mine.filter((j) => j.state === "running" || j.state === "starting").length,
        queued_jobs: mine.filter((j) => j.state === "queued").length,
        services: world.services.filter((s) => s.owner === u.username).length,
      };
    });
    c.send(200, rows);
    return true;
  }
  if (path === "/usage/nodes" && method === "GET") {
    c.me();
    const users = world.users.map((u) => world.usage(u.username));
    const week = users.reduce((s, x) => s + x.week.used, 0);
    const month = users.reduce((s, x) => s + x.month.used, 0);
    c.send(
      200,
      world.nodes.map((n) => {
        const v = nodeView(n);
        const share = NODE_SHARE[n.name] ?? 0;
        return { node: n.name, week: round(week * share), month: round(month * share), capacity_rate: v.capacity_rate, rate: n.rate };
      }),
    );
    return true;
  }
  if (path === "/usage/series" && method === "GET") {
    const u = c.me();
    const now = Date.now();
    const to = query.get("to") ? Date.parse(query.get("to")!) : now;
    const from = query.get("from") ? Date.parse(query.get("from")!) : to - 7 * DAY;
    const step = Number(query.get("step") ?? 3600);
    const group = (query.get("group") ?? "total") as UsageGroup;
    if (!(step >= 3600)) {
      c.fail("invalid_request", "step must be at least 3600 seconds.", { violations: [{ field: "step", code: "too_small", message: "step must be at least 3600 seconds." }] });
    }
    if (!(from < to)) {
      c.fail("invalid_request", "from must be before to.", { violations: [{ field: "from", code: "after_to", message: "from must be before to." }] });
    }
    const buckets = Math.ceil((to - from) / (step * 1000));
    if (buckets > 10_000) {
      c.fail("invalid_request", `That range and step make ${buckets} buckets; the most is 10000. Use a larger step.`, {
        violations: [{ field: "step", code: "too_many_buckets", message: `That range and step make ${buckets} buckets; the most is 10000. Use a larger step.` }],
      });
    }
    let people = world.users.map((x) => x.username);
    if (u.role !== "admin") {
      people = [u.username];
    } else if (query.get("user")) {
      if (!world.user(query.get("user")!)) {
        c.fail("not_found", `No user is called ${query.get("user")}.`);
      }
      people = [query.get("user")!];
    }
    c.send(200, series(world, people, group, from, to, step, buckets));
    return true;
  }
  return false;
}

/** Deterministic usage per bucket: each person's monthly habit, quiet at weekends and at night. */
function series(world: World, people: string[], group: UsageGroup, from: number, to: number, step: number, buckets: number) {
  const lines = new Map<string, number[]>();
  const add = (key: string, i: number, v: number) => {
    if (!lines.has(key)) {
      lines.set(key, new Array(buckets).fill(0));
    }
    lines.get(key)![i] += v;
  };
  const empty = world.scenario === "empty";
  for (const person of people) {
    const month = world.usage(person).month.used;
    const perHour = empty ? 0 : month / (30 * 24);
    let seed = person.length * 131 + person.charCodeAt(0);
    const jobs = world.jobs.filter((j) => j.owner === person && j.cu.used > 0).sort((a, b) => b.cu.used - a.cu.used).slice(0, 4);
    for (let i = 0; i < buckets; i++) {
      seed = (seed * 9301 + 49297) % 233280;
      const at = new Date(from + i * step * 1000);
      const weekend = at.getUTCDay() === 0 || at.getUTCDay() === 6 ? 0.4 : 1;
      const night = step < DAY / 1000 && (at.getUTCHours() < 7 || at.getUTCHours() > 20) ? 0.45 : 1;
      const v = Math.max(0, perHour * (step / 3600) * weekend * night * (0.5 + (seed / 233280) * 1.0));
      if (from + i * step * 1000 > Date.now()) {
        continue;
      }
      switch (group) {
        case "user":
          add(person, i, v);
          break;
        case "node":
          for (const [node, share] of Object.entries(NODE_SHARE)) {
            add(node, i, v * share);
          }
          break;
        case "kind":
          add("job", i, v * 0.82);
          add("service", i, v * 0.18);
          break;
        case "workload":
          jobs.forEach((j, k) => add(j.id, i, v * [0.4, 0.25, 0.15, 0.1][k]));
          break;
        default:
          add("total", i, v);
      }
    }
  }
  if (!lines.size && group === "total") {
    lines.set("total", new Array(buckets).fill(0));
  }
  return {
    from: iso(from),
    to: iso(to),
    step,
    group,
    series: [...lines.entries()].map(([key, values]) => ({ key, values: values.map((v) => round(v, 4)), total: round(values.reduce((a, b) => a + b, 0), 4) })),
  };
}

// ------------------------------------------------------------------------------------- People

const RESERVED = new Set(["admin", "root", "system", "platform", "quark", "api"]);

function usernameProblem(name: string): string | null {
  if (!/^[a-z][a-z0-9-]{1,23}$/.test(name)) {
    return `The username "${name}" is not valid. Use 2 to 24 lowercase letters, digits and hyphens, starting with a letter.`;
  }
  if (RESERVED.has(name)) {
    return `The username "${name}" is reserved. Use 2 to 24 lowercase letters, digits and hyphens, starting with a letter.`;
  }
  return null;
}

/** The checks the server's Policy type makes when it reads an override. */
function overrideViolations(o: PolicyPatch, prefix: string): Violation[] {
  const out: Violation[] = [];
  const bad = (field: string, message: string) => out.push({ field: `${prefix}.${field}`, code: "invalid", message });
  for (const k of ["max_cpu"] as const) {
    if (o[k] !== undefined && !(cores(String(o[k])) >= 0)) {
      bad(k, `"${o[k]}" is not a CPU quantity. Use cores like 4 or millicores like 500m.`);
    }
  }
  for (const k of ["max_memory", "registry_quota"] as const) {
    const v = o[k];
    if (v !== undefined && v !== null && !(gib(String(v)) >= 0)) {
      bad(k, `"${v}" is not a memory quantity. Use a unit, like 16Gi or 512Mi.`);
    }
  }
  for (const k of ["max_gpu", "max_workers", "max_replicas", "max_running_jobs", "max_queued_jobs", "max_services", "max_runtime", "max_temporary_ttl"] as const) {
    const v = o[k];
    if (v !== undefined && !(Number.isInteger(v) && (v as number) >= 0)) {
      bad(k, "Use a whole number of zero or more.");
    }
  }
  for (const k of ["cu_weekly", "cu_monthly"] as const) {
    const v = o[k];
    if (v !== undefined && v !== null && !(typeof v === "number" && v >= 0)) {
      bad(k, "Use a number of units of zero or more, or no limit.");
    }
  }
  return out;
}

function lastAdmin(world: World, u: Account): boolean {
  return u.role === "admin" && u.status === "active" && world.users.filter((x) => x.role === "admin" && x.status === "active").length <= 1;
}

function publicUser(u: Account): User {
  const { password: _password, ...rest } = u;
  return structuredClone(rest);
}

function inviteFor(world: World, u: Account, by: string, reset = false): Invite & { url: string } {
  const token = `${u.username}-${randomBytes(6).toString("hex")}`;
  return {
    id: `i-${randomBytes(4).toString("hex")}`,
    kind: reset ? "reset" : "invite",
    username: u.username,
    created_by: by,
    created_at: iso(Date.now()),
    expires_at: iso(Date.now() + 7 * DAY),
    url: `${world.info().base_url}/${reset ? "reset" : "invite"}/${token}`,
  };
}

function deliveryWords(d: Delivery): string {
  switch (d.status) {
    case "sent":
      return "emailed the link";
    case "failed":
      return "the email did not send";
    default:
      return "did not email it";
  }
}

function peopleRoutes(c: Part2Context): boolean {
  const { world, method, path, query } = c;
  const s = state(world);
  let m: RegExpExecArray | null;
  if (path === "/directory" && method === "GET") {
    c.me();
    c.send(
      200,
      world.users.filter((u) => u.status === "active").map((u) => ({ username: u.username, display_name: u.display_name, role: u.role })),
    );
    return true;
  }
  if (path === "/users" && method === "GET") {
    c.admin();
    c.send(200, { items: world.users.map(publicUser), next_cursor: null });
    return true;
  }
  if (path === "/users" && method === "POST") {
    const a = c.admin();
    const b = (c.body ?? {}) as {
      username?: string;
      email?: string | null;
      display_name?: string | null;
      role?: Role;
      password?: string | null;
      overrides?: PolicyPatch;
      send_email?: boolean;
    };
    const username = (b.username ?? "").trim();
    const violations: Violation[] = [];
    const un = usernameProblem(username);
    if (un) {
      violations.push({ field: "username", code: "invalid_username", message: un });
    }
    const email = b.email?.trim() || null;
    if (email && !/^[^\s@]+@[^\s@]+$/.test(email)) {
      violations.push({ field: "email", code: "invalid_email", message: `"${email}" is not an email address.` });
    }
    if ((b.display_name ?? "").length > 100) {
      violations.push({ field: "display_name", code: "invalid_display_name", message: "Use a display name of at most 100 characters." });
    }
    if (b.password != null && b.password.length < 10) {
      violations.push({ field: "password", code: "too_short", message: "Use a password of at least 10 characters." });
    }
    violations.push(...overrideViolations(b.overrides ?? {}, "overrides"));
    if (violations.length) {
      c.fail("validation_failed", "Some fields need fixing.", { violations });
    }
    if (world.user(username)) {
      c.fail("conflict", `The username "${username}" is already taken.`, { hint: "Choose another username." });
    }
    if (email && world.users.some((u) => u.email === email)) {
      c.fail("conflict", `Another user already has the email address ${email}.`);
    }
    const role = b.role ?? "member";
    const u: Account = {
      id: `u-${username}`,
      username,
      email: email ?? undefined,
      email_confirmed: Boolean(email),
      display_name: b.display_name?.trim() || username,
      role,
      status: "active",
      policy: structuredClone(s.settings.roles[role]),
      overrides: b.overrides && Object.keys(b.overrides).length ? b.overrides : undefined,
      created_at: iso(Date.now()),
      password: b.password ?? `unset-${randomBytes(8).toString("hex")}`,
    };
    world.users.push(u);
    applyPolicies(world, s);
    const invite = b.password ? undefined : inviteFor(world, u, a.username);
    const delivery = invite ? deliverInvite(world, u, b.send_email !== false, invite.url, false) : undefined;
    audit(
      world,
      a.username,
      "user.create",
      username,
      `${a.username} created the ${role} ${username}${invite && delivery ? ` and invited them; ${deliveryWords(delivery)}` : ""}.`,
    );
    world.changed({ topic: "user", id: u.id, owner: username }, null);
    c.send(200, { user: publicUser(u), invite_url: invite?.url, invite_email: delivery });
    return true;
  }
  if ((m = /^\/users\/([\w-]+)\/invite$/.exec(path)) && method === "POST") {
    const a = c.admin();
    const u = world.user(m[1]);
    if (!u) {
      c.fail("not_found", `No user is called ${m[1]}.`);
    }
    const reset = !u.password.startsWith("unset-");
    const invite = inviteFor(world, u, a.username, reset);
    const email = deliverInvite(world, u, c.query.get("send_email") !== "false", invite.url, reset);
    audit(world, a.username, "user.invite", u.username, `${a.username} made a new link for ${u.username} to set a password, ending earlier ones; ${deliveryWords(email)}.`);
    c.send(200, { ...invite, email });
    return true;
  }
  if ((m = /^\/users\/([\w-]+)$/.exec(path))) {
    const name = m[1];
    if (method === "GET") {
      const u = c.me();
      if (u.username !== name && u.role !== "admin") {
        c.fail("forbidden", "You can only look up your own account.", { hint: "GET /directory lists everyone's name and role." });
      }
      const target = world.user(name);
      if (!target) {
        c.fail("not_found", `No user is called ${name}.`);
      }
      c.send(200, publicUser(target));
      return true;
    }
    if (method === "PATCH") {
      const a = c.me();
      const b = (c.body ?? {}) as { email?: string; display_name?: string; role?: Role; status?: User["status"]; overrides?: PolicyPatch };
      if (a.username !== name && a.role !== "admin") {
        c.fail("forbidden", "Only admins can change other people's accounts.", { hint: "Ask an admin to make the change." });
      }
      if (a.role !== "admin" && (b.role || b.status || b.overrides)) {
        c.fail("forbidden", "Only admins can change roles, status and policy overrides.", { hint: "You can change your own email and display name." });
      }
      const target = world.user(name);
      if (!target) {
        c.fail("not_found", `No user is called ${name}.`);
      }
      if (a.username === name && b.email !== undefined && world.mail.source !== "off" && b.email.trim().toLowerCase() !== (target.email ?? "").toLowerCase()) {
        c.fail("conflict", "A new address of your own is confirmed by email before it takes effect.", { hint: "Use POST /api/v1/auth/email with your password." });
      }
      const violations = overrideViolations(b.overrides ?? {}, "overrides");
      if (b.email && !/^[^\s@]+@[^\s@]+$/.test(b.email.trim())) {
        violations.push({ field: "email", code: "invalid_email", message: `"${b.email}" is not an email address.` });
      }
      if (violations.length) {
        c.fail("validation_failed", "Some fields need fixing.", { violations });
      }
      const demote = b.role !== undefined && b.role !== "admin";
      const disable = b.status === "disabled";
      if ((demote || disable) && lastAdmin(world, target)) {
        const what = demote ? "demote" : "disable";
        audit(world, a.username, "user.update", name, `${a.username} could not ${what} ${name}: they are the last admin.`, "denied");
        c.fail("conflict", `${name} is the last admin, so they cannot be ${what}d.`, { hint: "Make someone else an admin first." });
      }
      const what: string[] = [];
      if (b.role && b.role !== target.role) {
        what.push(`role from ${target.role} to ${b.role}`);
        target.role = b.role;
      }
      if (b.status && b.status !== target.status) {
        what.push(b.status === "disabled" ? "status to disabled, ending 1 sessions" : "status to active");
        target.status = b.status;
        if (b.status === "disabled") {
          for (const [id, sess] of world.sessions) {
            if (sess.username === name) {
              world.sessions.delete(id);
            }
          }
        }
      }
      if (b.overrides) {
        target.overrides = Object.keys(b.overrides).length ? b.overrides : undefined;
        what.push("policy overrides");
      }
      if (b.email !== undefined) {
        target.email = b.email.trim() || undefined;
        target.email_confirmed = Boolean(target.email) && a.username !== name ? true : target.email_confirmed && Boolean(target.email);
        if (a.username !== name) {
          world.pendingEmail.delete(name);
        }
        what.push("email");
      }
      if (b.display_name !== undefined) {
        target.display_name = b.display_name.trim() || target.username;
        what.push("display name");
      }
      applyPolicies(world, s);
      audit(world, a.username, "user.update", name, what.length ? `${a.username} changed ${name}'s ${what.join(", ")}.` : `${a.username} saved ${name} without changes.`);
      world.changed({ topic: "user", id: target.id, owner: name }, null);
      c.send(200, publicUser(target));
      return true;
    }
    if (method === "DELETE") {
      const a = c.admin();
      const target = world.user(name);
      if (!target) {
        c.fail("not_found", `No user is called ${name}.`);
      }
      if (lastAdmin(world, target)) {
        c.fail("conflict", `${name} is the last admin, so they cannot be deleted.`, { hint: "Make someone else an admin first." });
      }
      const jobs = world.jobs.filter((j) => j.owner === name && (j.state === "queued" || j.state === "starting" || j.state === "running"));
      const services = world.services.filter((x) => x.owner === name);
      if ((jobs.length || services.length) && query.get("force") !== "true") {
        const message = `${name} has ${jobs.length} unfinished job${jobs.length === 1 ? "" : "s"} and ${services.length} live service${services.length === 1 ? "" : "s"}.`;
        audit(world, a.username, "user.delete", name, message, "denied");
        c.fail("conflict", message, { hint: "Cancel their jobs and delete their services first, or delete with ?force=true to stop them." });
      }
      world.jobs = world.jobs.filter((j) => j.owner !== name);
      world.services = world.services.filter((x) => x.owner !== name);
      world.users = world.users.filter((u) => u.username !== name);
      world.allocate();
      audit(world, a.username, "user.delete", name, `${a.username} deleted the user ${name}.`);
      world.changed({ topic: "user", id: target.id, owner: name }, null);
      world.changed({ topic: "queue" }, null);
      c.send(204);
      return true;
    }
  }
  return false;
}

// ------------------------------------------------------------------------------- Settings, audit

function settingsRoutes(c: Part2Context): boolean {
  const { world, method, path, query } = c;
  const s = state(world);
  if (path === "/settings" && method === "GET") {
    c.me();
    c.send(200, s.settings);
    return true;
  }
  if (path === "/settings" && method === "PUT") {
    const a = c.admin();
    const b = c.body as Settings;
    const w = b?.cu;
    let problem: string | null = null;
    for (const k of ["cpu_core", "memory_gib", "gpu"] as const) {
      if (!w || !(typeof w[k] === "number" && Number.isFinite(w[k]) && w[k] >= 0)) {
        problem = `compute-unit weight ${k} must be a non-negative number`;
      }
    }
    if (!problem && w.cpu_core === 0 && w.memory_gib === 0 && w.gpu === 0) {
      problem = "at least one compute-unit weight must be above zero";
    }
    if (!problem && !(b.defaults?.job_max_runtime > 0)) {
      problem = "The default job runtime must be above zero.";
    }
    if (!problem && !(b.defaults?.service_ttl >= 60)) {
      problem = "The default service lifetime must be at least one minute.";
    }
    if (problem) {
      audit(world, a.username, "settings.update", "settings", `Refused new settings: ${problem}`, "denied");
      c.fail("invalid_request", problem, { violations: [{ field: "", code: "invalid_settings", message: problem }] });
    }
    s.settings = structuredClone(b);
    applyPolicies(world, s);
    audit(world, a.username, "settings.update", "settings", `${a.username} replaced the platform settings.`);
    world.changed({ topic: "settings" }, null);
    c.send(200, s.settings);
    return true;
  }
  if (path === "/audit" && method === "GET") {
    const u = c.me();
    let actor = query.get("actor");
    if (u.role !== "admin") {
      if (actor && actor !== u.username) {
        c.fail("forbidden", "Members can only see their own actions.", { hint: "Leave out actor, or ask an admin." });
      }
      actor = u.username;
    }
    const action = query.get("action");
    const target = query.get("target");
    const before = query.get("cursor") ? Number(query.get("cursor")) : Infinity;
    const limit = Math.min(500, Number(query.get("limit") ?? 50));
    const items = [...s.audit]
      .reverse()
      .filter((e) => e.id < before && (!actor || e.actor === actor) && (!action || e.action === action) && (!target || e.target === target))
      .slice(0, limit);
    c.send(200, { items, next_cursor: items.length === limit ? String(items[items.length - 1].id) : null });
    return true;
  }
  return false;
}

// --------------------------------------------------------------------------- Dashboards, metrics

const off = (c: Part2Context, what: string): never =>
  c.fail("not_configured", `This server does not offer ${what}.`, {
    hint: "quark version lists what this server offers. Whoever runs the server switches its parts on in its configuration.",
  });

function specViolations(spec: DashboardSpec): Violation[] {
  const out: Violation[] = [];
  if (!/^[a-z0-9]([a-z0-9-]{0,38}[a-z0-9])?$/.test(spec.name ?? "")) {
    out.push({ field: "name", code: "invalid_name", message: "A dashboard name is lowercase letters, numbers and hyphens, up to 40, starting and ending with a letter or number." });
  }
  if (!spec.charts?.length) {
    out.push({ field: "charts", code: "no_charts", message: "A dashboard needs at least one chart." });
  }
  if ((spec.charts?.length ?? 0) > 48) {
    out.push({ field: "charts", code: "too_many_charts", message: "A dashboard holds at most 48 charts." });
  }
  (spec.charts ?? []).forEach((ch, i) => {
    if (!ch.title?.trim()) {
      out.push({ field: `charts[${i}].title`, code: "title_required", message: "Every chart needs a title." });
    }
    if (!ch.query?.trim()) {
      out.push({ field: `charts[${i}].query`, code: "query_required", message: "Every chart needs a PromQL query." });
    }
    if (ch.width !== undefined && !(ch.width >= 1 && ch.width <= 24)) {
      out.push({ field: `charts[${i}].width`, code: "invalid_width", message: "width is a number of columns from 1 to 24." });
    }
  });
  return out;
}

function dashboardRoutes(c: Part2Context): boolean {
  const { world, method, path } = c;
  if (!path.startsWith("/dashboards") && !path.startsWith("/metrics")) {
    return false;
  }
  if (world.scenario === "off") {
    off(c, path.startsWith("/metrics") ? "metrics" : "dashboards");
  }
  const s = state(world);
  const u = c.me();
  const mine = (d: Dashboard) => d.owner === u.username;
  /** What the server lists for this person: theirs, "My work", the platform's for admins, and their workloads'. */
  const visible = (d: Dashboard) =>
    mine(d) || (d.builtin && (d.id === "platform" ? u.role === "admin" : d.spec.target?.job || d.spec.target?.service ? workloadOf(world, d) === u.username : true));
  let m: RegExpExecArray | null;
  if (path === "/dashboards" && method === "GET") {
    c.send(200, [...s.dashboards.filter((d) => !d.builtin && mine(d)), myWork(world, u.username), ...s.dashboards.filter((d) => d.builtin && visible(d))]);
    return true;
  }
  if (path === "/dashboards" && method === "POST") {
    if (!u.policy.manage_dashboards) {
      c.fail("policy_denied", "Your policy does not let you create dashboards.", { hint: "Ask an admin for access." });
    }
    const spec = c.body as DashboardSpec;
    const v = specViolations(spec);
    if (v.length) {
      c.fail("validation_failed", "Some fields need fixing.", { violations: v });
    }
    if (s.dashboards.some((d) => d.owner === u.username && d.spec.name === spec.name)) {
      c.fail("conflict", `You already have a dashboard called ${spec.name}.`, { hint: "Choose another name, or edit that one." });
    }
    const id = `d-${randomBytes(4).toString("hex")}`;
    const d: Dashboard = { id, owner: u.username, spec, builtin: false, url: `/dashboards/${id}`, embed_path: `/grafana/d/${id}?kiosk`, created_at: iso(Date.now()), updated_at: iso(Date.now()) };
    s.dashboards.push(d);
    world.changed({ topic: "dashboard", id, owner: u.username }, u.username);
    c.send(201, d);
    return true;
  }
  if ((m = /^\/dashboards\/([^/]+)$/.exec(path))) {
    const key = decodeURIComponent(m[1]);
    const d = key === "my-work" ? myWork(world, u.username) : s.dashboards.find((x) => (x.id === key || (!x.builtin && x.spec.name === key && mine(x))) && visible(x));
    if (!d) {
      c.fail("not_found", `No dashboard is called ${key}.`, { hint: "GET /dashboards lists yours and the built-in ones." });
    }
    if (method === "GET") {
      c.send(200, d);
      return true;
    }
    if (d.builtin) {
      c.fail("forbidden", "Built-in dashboards can't be changed or deleted.", { hint: "Make your own dashboard with the same charts instead." });
    }
    if (d.owner !== u.username && u.role !== "admin") {
      c.fail("forbidden", "Only its owner can change this dashboard.");
    }
    if (method === "PUT") {
      const spec = c.body as DashboardSpec;
      const v = specViolations(spec);
      if (v.length) {
        c.fail("validation_failed", "Some fields need fixing.", { violations: v });
      }
      if (s.dashboards.some((x) => x !== d && x.owner === d.owner && x.spec.name === spec.name)) {
        c.fail("conflict", `You already have a dashboard called ${spec.name}.`, { hint: "Choose another name." });
      }
      d.spec = spec;
      d.updated_at = iso(Date.now());
      world.changed({ topic: "dashboard", id: d.id, owner: d.owner }, d.owner);
      c.send(200, d);
      return true;
    }
    if (method === "DELETE") {
      s.dashboards = s.dashboards.filter((x) => x !== d);
      world.changed({ topic: "dashboard", id: d.id, owner: d.owner }, d.owner);
      c.send(204);
      return true;
    }
  }
  if (path === "/metrics/query" && method === "POST") {
    const q = (c.body ?? {}) as { query?: string; start?: string; end?: string; step?: number };
    const text = (q.query ?? "").trim();
    if (!text) {
      c.fail("invalid_request", "The query is empty.", { violations: [{ field: "query", code: "required", message: "Write a PromQL query." }] });
    }
    const problem = parseProblem(text);
    if (problem) {
      c.fail("invalid_request", `Prometheus could not read the query: ${problem}.`, { violations: [{ field: "query", code: "bad_query", message: `Prometheus could not read the query: ${problem}.` }] });
    }
    let expanded = text;
    for (const v of ["job", "service", "pipeline"] as const) {
      if (expanded.includes(`$${v}`)) {
        const value = c.query.get(v);
        if (!value) {
          c.fail("invalid_request", `Specify the target for $${v}.`);
        }
        expanded = expanded.replaceAll(`$${v}`, value);
      }
    }
    if (q.start && q.end && Date.parse(q.end) - Date.parse(q.start) > 365 * DAY) {
      c.fail("invalid_request", "Check the Prometheus request. A range is at most 365 days.");
    }
    c.send(200, { series: metricSeries(world, expanded, q.start, q.end, q.step, u.username, u.role === "admin") });
    return true;
  }
  return false;
}

function workloadOf(world: World, d: Dashboard): string | undefined {
  const t = d.spec.target;
  return t?.job ? world.jobs.find((j) => j.id === t.job)?.owner : t?.service ? world.services.find((x) => x.id === t.service)?.owner : undefined;
}

/** The built-in "My work" dashboard, written for one person as the server writes it. */
function myWork(world: World, owner: string): Dashboard {
  const user = world.user(owner);
  const at = user?.created_at ?? iso(world.t0);
  return {
    id: "my-work",
    owner: "platform",
    builtin: true,
    spec: {
      name: "my-work",
      title: "My work",
      charts: [
        { title: "Jobs", query: `quark_jobs{job="quark",quark_owner="${owner}"}`, kind: "timeseries", unit: "short", legend: "{{state}}" },
        { title: "Services", query: `quark_services{job="quark",quark_owner="${owner}"}`, kind: "timeseries", unit: "short", legend: "{{state}}" },
        { title: "Compute units used", query: `quark_cu_used{job="quark",quark_owner="${owner}"}`, kind: "timeseries", unit: "short", legend: "{{window}}" },
        { title: "Compute units per hour", query: `quark_owner_cu_rate{job="quark",quark_owner="${owner}"}`, kind: "timeseries", unit: "short", legend: "Rate" },
      ],
    },
    url: `${world.info().base_url}/dashboards/my-work`,
    embed_path: world.info().features.grafana ? "/grafana/d/b-3f9a0c/my-work?kiosk" : "",
    created_at: at,
    updated_at: at,
  };
}

/** The first thing a PromQL parser would refuse, or null: unbalanced brackets and quotes. */
function parseProblem(q: string): string | null {
  const stack: string[] = [];
  const pairs: Record<string, string> = { ")": "(", "]": "[", "}": "{" };
  let quote: string | null = null;
  for (let i = 0; i < q.length; i++) {
    const ch = q[i];
    if (quote) {
      if (ch === quote && q[i - 1] !== "\\") {
        quote = null;
      }
      continue;
    }
    if (ch === '"' || ch === "'") {
      quote = ch;
    } else if (ch === "(" || ch === "[" || ch === "{") {
      stack.push(ch);
    } else if (pairs[ch]) {
      if (stack.pop() !== pairs[ch]) {
        return `unexpected "${ch}" at character ${i + 1}`;
      }
    }
  }
  if (quote) {
    return "a quoted string is never closed";
  }
  if (stack.length) {
    return `"${stack[stack.length - 1]}" is never closed`;
  }
  return null;
}

/**
 * When the series a query names exist, in seconds: a job's from its start to its end (its series
 * end with it, after one last reading), a pipeline's across its jobs. Null for anything else,
 * which reports all the time.
 */
function lifeOf(world: World, q: string): { from: number; to: number } | null {
  const id = /quark_id="(j-[^"]+)"/.exec(q)?.[1];
  const pipeline = /quark_pipeline="([^"]+)"/.exec(q)?.[1];
  const jobs = id ? world.jobs.filter((j) => j.id === id) : pipeline ? world.jobs.filter((j) => j.spec.pipeline === pipeline) : [];
  if (!jobs.length) {
    return null;
  }
  const starts = jobs.flatMap((j) => (j.started_at ? [Date.parse(j.started_at) / 1000] : []));
  if (!starts.length) {
    return { from: Infinity, to: -Infinity };
  }
  const over = jobs.every((j) => j.finished_at);
  return { from: Math.min(...starts), to: over ? Math.max(...jobs.map((j) => Date.parse(j.finished_at ?? "") / 1000)) + 15 : Infinity };
}

/** Made-up series shaped by the query: grouped by worker or node, scaled by what it measures. */
function metricSeries(world: World, q: string, start: string | undefined, end: string | undefined, step: number | undefined, owner: string, admin: boolean): MetricSeries[] {
  if (/nothing/.test(q)) {
    return [];
  }
  const life = lifeOf(world, q);
  // last_over_time(x[90s]), last_over_time((x)[90s:15s]), or either after "(x) or": the last
  // reading in the span before.
  const reach = Number(/(?:^|\) or )last_over_time\(.*\[(\d+)s(?::\d+s)?\]\)$/.exec(q)?.[1] ?? 0);
  let by = /by \(([^)]*)\)/.exec(q)?.[1]?.split(",")[0]?.trim();
  if (!by) {
    by = /quark_node|node_resources/.test(q)
      ? "node"
      : /owner_cu_rate|state="running"/.test(q)
        ? "quark_owner"
        : /quark_jobs|quark_services/.test(q)
          ? "state"
          : /cu_used\{/.test(q)
            ? "window"
            : /pod_/.test(q)
              ? "pod"
              : /queue_depth/.test(q)
                ? "pool"
                : /checkpoint/.test(q)
                  ? "step"
                  : undefined;
  }
  const KEYS: Record<string, string[]> = {
    worker: ["0", "1", "2", "3"],
    node: ["gpu-a", "gpu-b", "cpu-1", "cpu-2", "cpu-3"],
    step: ["2000", "4000", "6000", "8000"],
    quark_owner: admin ? ["ada", "grace", "linus", "tomas"] : [owner],
    state: ["running", "queued"],
    window: ["week", "month"],
    pod: ["w0", "w1"],
    pool: ["gpu", "cpu"],
  };
  const keys = (by && KEYS[by]) || [""];
  const name = /quark_name="([^"]+)"/.exec(q)?.[1];
  const scale = /bytes/.test(q) ? (/gpu_memory/.test(q) ? 38e9 : /network/.test(q) ? 4.2e7 : 6e10) : /ratio|accuracy|utilization|code=~/.test(q) ? 0.8 : /seconds|_s\b|latency|quantile|step_seconds/.test(q) ? 0.35 : /loss/.test(q) ? 2.2 : /samples/.test(q) ? 1450 : /requests/.test(q) ? 240 : /running/.test(q) ? 37 : /shards/.test(q) ? 812 : 18;
  let seed = [...q].reduce((s, ch) => (s * 31 + ch.charCodeAt(0)) % 233280, 7);
  const rnd = () => {
    seed = (seed * 9301 + 49297) % 233280;
    return seed / 233280;
  };
  const endS = end ? Date.parse(end) / 1000 : Date.now() / 1000;
  const startS = start ? Date.parse(start) / 1000 : endS;
  const stepS = start ? Math.max(1, step ?? 60) : 1;
  const n = start ? Math.min(11_000, Math.floor((endS - startS) / stepS) + 1) : 1;
  return keys.map((k, ki) => {
    const labels: Record<string, string> = { quark_owner: admin ? "ada" : owner, quark_kind: /model-api|http/.test(q) ? "service" : "job" };
    if (name) {
      labels.quark_name = name;
    }
    if (by && k) {
      labels[by] = k;
    }
    if (/node_resources/.test(q)) {
      labels.resource = "cpu";
    }
    const base = scale * (0.6 + ki * 0.12);
    const points: [number, number][] = [];
    for (let i = 0; i < n; i++) {
      const at = startS + i * stepS;
      // A reading is the series' own while it lives, its last one within the reach after, else none.
      let t = at;
      let part = i / Math.max(1, n);
      if (life) {
        const last = Math.min(life.to, Date.now() / 1000);
        if (at < life.from || (at > last && !(reach && at - reach <= last))) {
          rnd();
          continue;
        }
        t = Math.min(at, last);
        part = (t - life.from) / Math.max(1, last - life.from);
      }
      const trend = /loss/.test(q) ? Math.exp(-3 * part) : /accuracy/.test(q) ? Math.min(1, 0.5 + part / 1.6) : 1;
      const wave = 1 + 0.18 * Math.sin(t / 1800 + ki) + 0.08 * (rnd() - 0.5);
      const v = Math.max(0, base * trend * wave);
      points.push([at, /ratio|accuracy|code=~/.test(q) ? Math.min(0.999, v) : v]);
    }
    return { labels, points };
  }).filter((x) => x.points.length);
}

// ------------------------------------------------------------------------------------ Entry

/** Answers the routes of the dashboard's second part. Returns false for any other route. */
export function part2Route(c: Part2Context): boolean {
  const { world, path, method } = c;
  if (path === "/info" && method === "GET" && world.scenario === "off") {
    const info = world.info();
    c.send(200, { ...info, features: { ...info.features, metrics: false, grafana: false } });
    return true;
  }
  if (!world.users.length) {
    return false;
  }
  state(world);
  return nodeRoutes(c) || usageRoutes(c) || peopleRoutes(c) || settingsRoutes(c) || dashboardRoutes(c);
}

/** A stand-in for Grafana's embedded view under `/grafana/`, so the frame has something to show. */
export function grafanaStandIn(pathname: string, res: ServerResponse, _req: IncomingMessage): boolean {
  if (!pathname.startsWith("/grafana/")) {
    return false;
  }
  res.statusCode = 200;
  res.setHeader("Content-Type", "text/html; charset=utf-8");
  res.end(`<!doctype html><meta charset="utf-8"><title>Grafana</title>
<style>html{color-scheme:light dark}body{margin:0;display:grid;place-items:center;height:100vh;font:13px system-ui;color:#777;background:transparent}</style>
<p>The development mock stands in for Grafana here. A real server shows the embedded dashboard at ${pathname.replace(/[<>&]/g, "")}.</p>`);
  return true;
}

/** For resources.ts: dashboards a pipeline's manifest made, so `/dashboards/{id}` answers for them too. */
export function addDashboards(world: World, ...made: Dashboard[]): void {
  state(world).dashboards.push(...made);
}

/** Remove the dashboards of a pipeline that is being replaced. */
export function removeDashboards(world: World, old: Dashboard[]): void {
  const s = state(world);
  s.dashboards = s.dashboards.filter((d) => !old.includes(d));
}
