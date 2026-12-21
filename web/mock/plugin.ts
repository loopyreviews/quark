// A development-only mock of Quark's `/api/v1`, as a Vite dev-server middleware. It speaks the
// real contract (docs/api.md): session and CSRF cookies, the error envelope with violations,
// idempotency keys, the `GET /events` stream, and streamed job logs. `vite build` never loads this
// file (see vite.config.ts), so none of it reaches the bundle the server embeds.
//
// Sign in as ada (admin), grace, linus or tomas (members) or noor (viewer); every password is
// `correct-horse-battery`. Scenarios switch the world: `/__mock/scenario?name=setup|empty|down|slow|timelines|default`;
// `/__mock/mail?mode=settings|environment|off|failing` switches how email goes (see mail.ts).
import type { IncomingMessage, ServerResponse } from "node:http";
import { randomBytes } from "node:crypto";
import type { Plugin } from "vite";
import type { ApiErrorBody, ErrorCode, JobSpec, Priority, Scope, Token, Violation } from "../src/api/types.ts";
import { mountVolumes, resourceRoutes, seedResources, volumeViolations } from "./resources.ts";
import { mailRoutes, setMailMode } from "./mail.ts";
import { audit, grafanaStandIn, part2Route } from "./part2.ts";
import { pictureRoute, withPictures } from "./pictures.ts";
import { DEVICE_CODE, INVITE_TOKEN, PASSWORD, SETUP_TOKEN, World, endLines, iso, linesSoFar, logLines, type MailMode, type Scenario } from "./world.ts";

const PREFIX = "/api/v1";
const STATUS: Record<ErrorCode, number> = {
  invalid_request: 400,
  validation_failed: 422,
  unschedulable: 422,
  unauthenticated: 401,
  setup_required: 409,
  forbidden: 403,
  policy_denied: 403,
  not_found: 404,
  conflict: 409,
  quota_exceeded: 429,
  rate_limited: 429,
  not_configured: 501,
  unavailable: 503,
  internal: 500,
};

class Fail extends Error {
  constructor(
    readonly code: ErrorCode,
    message: string,
    readonly extra: Partial<ApiErrorBody> = {},
  ) {
    super(message);
  }
}

type Req = IncomingMessage & { body?: unknown };

function cookies(req: IncomingMessage): Record<string, string> {
  const out: Record<string, string> = {};
  for (const part of (req.headers.cookie ?? "").split(";")) {
    const i = part.indexOf("=");
    if (i > 0) {
      out[part.slice(0, i).trim()] = decodeURIComponent(part.slice(i + 1).trim());
    }
  }
  return out;
}

/** Adds people's pictures to each response; set to the current world's by `mockApi`. */
let replacer: ((this: unknown, key: string, value: unknown) => unknown) | undefined;

function send(res: ServerResponse, status: number, body?: unknown, headers: Record<string, string | string[]> = {}) {
  for (const [k, v] of Object.entries(headers)) {
    res.setHeader(k, v);
  }
  if (body === undefined) {
    res.statusCode = status;
    res.end();
    return;
  }
  res.statusCode = status;
  res.setHeader("Content-Type", "application/json");
  res.end(JSON.stringify(body, replacer));
}

function fail(res: ServerResponse, e: Fail) {
  failAs(res, e, STATUS[e.code]);
}

/** The error envelope with a status of its own, for the 413 and 415 the code alone does not say. */
function failAs(res: ServerResponse, e: Fail, status: number) {
  const body: ApiErrorBody = {
    code: e.code,
    message: e.message,
    retryable: e.code === "unavailable" || e.code === "rate_limited",
    request_id: `req-${randomBytes(4).toString("hex")}`,
    ...e.extra,
  };
  send(res, status, { error: body });
}

async function readBody(req: IncomingMessage): Promise<unknown> {
  const chunks: Buffer[] = [];
  for await (const c of req) {
    chunks.push(c as Buffer);
  }
  const text = Buffer.concat(chunks).toString("utf8");
  if (!text) {
    return undefined;
  }
  try {
    return JSON.parse(text);
  } catch {
    throw new Fail("invalid_request", "The request body is not valid JSON.");
  }
}

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

export function mockApi(): Plugin {
  let world = new World((process.env.MOCK_SCENARIO as Scenario) || "default");
  replacer = (key, value) => withPictures(world)(key, value);
  const streams = new Set<ServerResponse>();

  const session = (req: IncomingMessage) => {
    const id = cookies(req).quark_session;
    return id ? world.sessions.get(id) : undefined;
  };

  const startSession = (res: ServerResponse, username: string) => {
    const id = randomBytes(18).toString("hex");
    const csrf = randomBytes(12).toString("hex");
    world.sessions.set(id, { username, csrf });
    res.setHeader("Set-Cookie", [`quark_session=${id}; Path=/; HttpOnly; SameSite=Lax`, `quark_csrf=${csrf}; Path=/; SameSite=Lax`]);
    return world.me(username);
  };

  const route = async (req: Req, res: ServerResponse, path: string, query: URLSearchParams) => {
    const method = req.method ?? "GET";
    const s = session(req);

    // CSRF: a signed-in unsafe request must echo the readable cookie in a header. The routes that
    // need no credential (signing in, setup, accepting an invite) don't check it.
    const open =
      path === "/auth/login" || path === "/auth/setup" || path === "/auth/invites/accept" || path === "/auth/password/forgot" || path === "/auth/email/confirm";
    if (s && !open && method !== "GET" && method !== "HEAD" && req.headers["x-quark-csrf"] !== s.csrf) {
      throw new Fail("forbidden", "The request is missing its CSRF header.", { hint: "Reload the page and try again." });
    }
    const me = () => {
      if (!s) {
        throw new Fail("unauthenticated", "You're not signed in.", { hint: "Sign in, then try again." });
      }
      return world.user(s.username)!;
    };
    // Pictures are raw bytes, not JSON: answered before the body is read as JSON.
    if (
      await pictureRoute({
        world,
        method,
        path,
        query,
        req,
        res,
        me,
        send: (status, b) => send(res, status, b),
        error: (status, code, message, hint) => failAs(res, new Fail(code as ErrorCode, message, hint ? { hint } : {}), status),
        audit: (actor, action, target, summary, outcome) => audit(world, actor, action, target, summary, outcome),
      })
    ) {
      return;
    }
    const body = method === "GET" ? undefined : await readBody(req);
    const admin = () => {
      const u = me();
      if (u.role !== "admin") {
        throw new Fail("forbidden", "Only an admin can do that.");
      }
      return u;
    };
    const jobFor = (id: string) => {
      const u = me();
      const j = world.jobs.find((x) => x.id === id);
      if (!j || (j.owner !== u.username && u.role !== "admin")) {
        throw new Fail("not_found", `No job has the ID ${id}.`);
      }
      return j;
    };
    let m: RegExpExecArray | null;

    const fail = (code: ErrorCode, message: string, extra?: Partial<ApiErrorBody>): never => {
      throw new Fail(code, message, extra);
    };
    seedResources(world);
    const mailContext = {
      world,
      method,
      path,
      query,
      body,
      me,
      admin,
      send: (status: number, b?: unknown) => send(res, status, b),
      fail,
      startSession: (username: string) => startSession(res, username),
      audit: (actor: string, action: string, target: string | undefined, summary: string, outcome: "ok" | "denied" | "error" = "ok") =>
        audit(world, actor, action, target, summary, outcome),
    };
    if (world.users.length && mailRoutes(mailContext)) {
      return;
    }
    if (part2Route({ world, method, path, query, body, me, admin, send: (status, b) => send(res, status, b), fail })) {
      return;
    }
    if (path === "/info" && method === "GET") {
      return send(res, 200, world.info());
    }
    if (world.users.length === 0 && path !== "/auth/setup") {
      throw new Fail("setup_required", "Quark has no admin yet.", { hint: "Open the dashboard to set it up." });
    }
    if (path === "/auth/setup" && method === "POST") {
      const b = body as { setup_token?: string; username?: string; display_name?: string; email?: string; password?: string };
      if (world.users.length) {
        throw new Fail("conflict", "Quark is already set up.");
      }
      if (b.setup_token !== SETUP_TOKEN) {
        throw new Fail("unauthenticated", "That setup token is not the one this server printed.", { hint: "Copy it again from the server's log or the quark-setup secret." });
      }
      const violations: Violation[] = [];
      if (!b.username || !/^[a-z0-9]([a-z0-9-]*[a-z0-9])?$/.test(b.username)) {
        violations.push({ field: "username", code: "invalid_name", message: "Use lowercase letters, numbers and hyphens." });
      }
      if (!b.password || b.password.length < 10) {
        violations.push({ field: "password", code: "too_short", message: "Use at least 10 characters." });
      }
      if (violations.length) {
        throw new Fail("validation_failed", "Some fields need fixing.", { violations });
      }
      world = new World("default");
      const u = world.users[0];
      u.username = b.username!;
      u.id = `u-${b.username}`;
      u.display_name = b.display_name || b.username!;
      u.email = b.email || undefined;
      u.password = b.password!;
      for (const j of world.jobs.filter((x) => x.owner === "ada")) {
        j.owner = u.username;
      }
      world.tokens.set(u.username, world.tokens.get("ada") ?? []);
      return send(res, 200, startSession(res, u.username));
    }
    if (path === "/auth/login" && method === "POST") {
      const b = body as { login?: string; password?: string };
      const u = world.users.find((x) => x.username === b.login?.trim().toLowerCase() || x.email === b.login?.trim().toLowerCase());
      if (!u || u.password !== b.password) {
        throw new Fail("unauthenticated", "That username and password don't match.", { hint: `In the mock, every password is ${PASSWORD}.` });
      }
      if (u.status !== "active") {
        throw new Fail("forbidden", "This account is disabled. Ask an admin to turn it back on.");
      }
      return send(res, 200, startSession(res, u.username));
    }
    if (path === "/auth/logout" && method === "POST") {
      const id = cookies(req).quark_session;
      if (id) {
        world.sessions.delete(id);
      }
      return send(res, 204, undefined, { "Set-Cookie": ["quark_session=; Path=/; Max-Age=0", "quark_csrf=; Path=/; Max-Age=0"] });
    }
    if (path === "/auth/me" && method === "GET") {
      return send(res, 200, world.me(me().username));
    }
    if (path === "/auth/password" && method === "POST") {
      const u = me();
      const b = body as { current?: string; new?: string };
      if (b.current !== u.password) {
        throw new Fail("validation_failed", "Your current password is not right.", { violations: [{ field: "current", code: "wrong_password", message: "That's not your current password." }] });
      }
      if (!b.new || b.new.length < 10) {
        throw new Fail("validation_failed", "The new password is too short.", { violations: [{ field: "new", code: "too_short", message: "Use at least 10 characters." }] });
      }
      u.password = b.new;
      return send(res, 204);
    }
    if ((m = /^\/auth\/invites\/([\w-]+)$/.exec(path)) && method === "GET") {
      if (m[1] !== INVITE_TOKEN) {
        throw new Fail("not_found", "This invite link has ended or never existed.");
      }
      return send(res, 200, { id: "i-mira", username: "mira", created_by: "ada", created_at: iso(Date.now() - 2 * 86_400_000), expires_at: iso(Date.now() + 5 * 86_400_000) });
    }
    if (path === "/auth/invites/accept" && method === "POST") {
      const b = body as { token?: string; password?: string; display_name?: string };
      if (b.token !== INVITE_TOKEN) {
        throw new Fail("not_found", "This invite link has ended or never existed.");
      }
      if (!b.password || b.password.length < 10) {
        throw new Fail("validation_failed", "The password is too short.", { violations: [{ field: "password", code: "too_short", message: "Use at least 10 characters." }] });
      }
      if (!world.user("mira")) {
        const grace = world.user("grace")!;
        world.users.push({ ...grace, id: "u-mira", username: "mira", display_name: b.display_name || "Mira", email: "mira@example.com", created_at: iso(Date.now()), password: b.password });
      }
      return send(res, 200, startSession(res, "mira"));
    }
    if ((m = /^\/auth\/device\/([\w-]+)$/.exec(path)) && method === "GET") {
      me();
      if (m[1].toUpperCase() !== DEVICE_CODE) {
        throw new Fail("not_found", "No sign-in is waiting for that code.");
      }
      return send(res, 200, { user_code: DEVICE_CODE, client_name: "quark CLI on a laptop", scopes: ["read", "write", "registry"], expires_at: iso(Date.now() + 9 * 60_000) });
    }
    if (path === "/auth/device/approve" && method === "POST") {
      me();
      const b = body as { user_code?: string };
      if (b.user_code?.toUpperCase() !== DEVICE_CODE) {
        throw new Fail("not_found", "No sign-in is waiting for that code.");
      }
      return send(res, 204);
    }

    // ----------------------------------------------------------------------------- Tokens

    if (path === "/tokens" && method === "GET") {
      return send(res, 200, { items: world.tokens.get(me().username) ?? [] });
    }
    if (path === "/tokens" && method === "POST") {
      const u = me();
      const b = body as { name?: string; scopes?: Scope[]; expires_in?: string | null };
      const violations: Violation[] = [];
      if (!b.name || !/^[a-z0-9]([a-z0-9-]{0,38}[a-z0-9])?$/.test(b.name)) {
        violations.push({ field: "name", code: "invalid_name", message: "Use lowercase letters, numbers and hyphens, up to 40." });
      }
      if ((world.tokens.get(u.username) ?? []).some((t) => t.name === b.name)) {
        violations.push({ field: "name", code: "duplicate", message: `You already have a token called ${b.name}.` });
      }
      if (!b.scopes?.length) {
        violations.push({ field: "scopes", code: "required", message: "Pick at least one scope." });
      }
      if (violations.length) {
        throw new Fail("validation_failed", "Some fields need fixing.", { violations });
      }
      const days = b.expires_in ? Number(/^(\d+)d$/.exec(b.expires_in)?.[1] ?? 30) : null;
      const secret = `qk_${randomBytes(24).toString("base64url")}`;
      const t: Token = {
        id: `t-${randomBytes(4).toString("hex")}`,
        name: b.name!,
        prefix: secret.slice(0, 9),
        scopes: b.scopes!,
        created_at: iso(Date.now()),
        expires_at: days ? iso(Date.now() + days * 86_400_000) : undefined,
      };
      world.tokens.set(u.username, [t, ...(world.tokens.get(u.username) ?? [])]);
      return send(res, 201, { ...t, secret });
    }
    if ((m = /^\/tokens\/([\w-]+)$/.exec(path)) && method === "DELETE") {
      const u = me();
      const list = world.tokens.get(u.username) ?? [];
      if (!list.some((t) => t.id === m![1])) {
        throw new Fail("not_found", "That token doesn't exist or was already revoked.");
      }
      world.tokens.set(
        u.username,
        list.filter((t) => t.id !== m![1]),
      );
      return send(res, 204);
    }
    if (path === "/directory" && method === "GET") {
      me();
      return send(res, 200, world.directory());
    }

    // ------------------------------------------------------------------------------- Jobs

    if (path === "/jobs" && method === "GET") {
      const u = me();
      const all = query.get("all") === "true";
      if (all && u.role !== "admin") {
        throw new Fail("forbidden", "Only an admin can list everyone's jobs.");
      }
      const states = query.getAll("state");
      const name = query.get("name")?.toLowerCase();
      const user = query.get("user");
      let list = world.jobs.filter((j) => (all ? true : j.owner === u.username));
      if (user) {
        list = list.filter((j) => j.owner === user);
      }
      if (states.length) {
        list = list.filter((j) =>
          states.some((s) => (s === "active" ? ["queued", "starting", "running"].includes(j.state) : s === "finished" ? ["succeeded", "failed", "cancelled", "timed_out"].includes(j.state) : j.state === s)),
        );
      }
      if (name) {
        list = list.filter((j) => j.spec.name.includes(name) || j.id.includes(name));
      }
      list = [...list].sort((a, b) => Date.parse(b.submitted_at) - Date.parse(a.submitted_at));
      const limit = Math.min(500, Number(query.get("limit") ?? 50) || 50);
      const start = Number(query.get("cursor") ?? 0) || 0;
      const page = list.slice(start, start + limit);
      return send(res, 200, { items: page, next_cursor: start + limit < list.length ? String(start + limit) : null });
    }
    if (path === "/jobs" && method === "POST") {
      const u = me();
      if (!u.policy.submit_jobs) {
        throw new Fail("policy_denied", "Your role can't submit jobs.");
      }
      const spec = body as JobSpec;
      const v = [...world.validate(spec, u.username), ...volumeViolations(world, u.username, spec.volumes)];
      if (v.length) {
        const policy = v.every((x) => /_over_limit$/.test(x.code));
        throw new Fail(policy ? "policy_denied" : "validation_failed", policy ? "Your policy doesn't allow this job." : "The job spec needs fixing.", { violations: v });
      }
      const key = (req.headers["idempotency-key"] as string | undefined) ?? null;
      const job = world.submit(spec, u.username, key);
      mountVolumes(world, u.username, job.id, spec.volumes);
      return send(res, 201, job);
    }
    if (path === "/estimate" && method === "POST") {
      const u = me();
      const spec = body as JobSpec;
      const v = [...world.validate(spec, u.username).filter((x) => !/_over_limit$/.test(x.code)), ...volumeViolations(world, u.username, spec.volumes)];
      if (v.length) {
        throw new Fail("validation_failed", "The job spec needs fixing.", { violations: v });
      }
      return send(res, 200, world.estimate(spec, u.username));
    }
    if ((m = /^\/jobs\/([\w.-]+)$/.exec(path))) {
      const j = jobFor(m[1]);
      if (method === "GET") {
        return send(res, 200, j);
      }
      if (method === "PATCH") {
        const b = body as { priority?: Priority; held?: boolean };
        if (j.state !== "queued") {
          throw new Fail("conflict", "Only a queued job's priority or hold can change.", { hint: "It has already started." });
        }
        world.patch(j, b, me().username);
        return send(res, 200, j);
      }
      if (method === "DELETE") {
        world.jobs = world.jobs.filter((x) => x !== j);
        return send(res, 204);
      }
    }
    if ((m = /^\/jobs\/([\w.-]+)\/cancel$/.exec(path)) && method === "POST") {
      const j = jobFor(m[1]);
      world.cancel(j, me().username);
      return send(res, 200, j);
    }
    if ((m = /^\/jobs\/([\w.-]+)\/retry$/.exec(path)) && method === "POST") {
      const j = jobFor(m[1]);
      if (j.state !== "failed" && j.state !== "cancelled" && j.state !== "timed_out") {
        throw new Fail("conflict", "Only a failed, cancelled or timed-out job can be retried.");
      }
      return send(res, 200, world.retry(j));
    }
    if ((m = /^\/jobs\/([\w.-]+)\/events$/.exec(path)) && method === "GET") {
      const j = jobFor(m[1]);
      return send(res, 200, world.events.get(j.id) ?? []);
    }
    if ((m = /^\/jobs\/([\w.-]+)\/logs$/.exec(path)) && method === "GET") {
      const j = jobFor(m[1]);
      const attempt = Number(query.get("attempt") ?? j.attempt);
      const follow = query.get("follow") === "true";
      const stamps = query.get("timestamps") === "true";
      const tail = Number(query.get("tail") ?? 0);
      const worker = query.get("worker");
      res.statusCode = 200;
      res.setHeader("Content-Type", "text/plain; charset=utf-8");
      res.setHeader("Cache-Control", "no-store");
      const start = j.started_at ? Date.parse(j.started_at) : Date.now();
      const stamp = (i: number) => (stamps ? `${new Date(start + i * 4000).toISOString()} ` : "");
      const pick = (lines: string[], from: number) =>
        lines
          .map((l, k) => ({ l, i: from + k }))
          .filter(({ l }) => worker === null || l.startsWith(`[w${worker}] `) || !l.startsWith("[w"))
          // As the server writes it: the worker first, then the time.
          .map(({ l, i }) => {
            const w = /^\[w\d+\] /.exec(l)?.[0] ?? "";
            return (worker !== null ? "" : w) + stamp(i) + l.slice(w.length);
          });
      // An earlier attempt is finished: its log ends where it failed.
      const n = attempt < j.attempt ? 180 : linesSoFar(j);
      let lines = pick(logLines(j, n), 0);
      if (attempt < j.attempt) {
        lines.push(`\x1b[33mquark\x1b[0m stopped for a more urgent job; attempt ${attempt + 1} will start from the last checkpoint`);
      } else if (j.finished_at) {
        lines.push(...endLines(j));
      }
      if (tail > 0) {
        lines = lines.slice(-tail);
      }
      // Big logs go out in chunks, as a real stream would.
      for (let i = 0; i < lines.length; i += 400) {
        res.write(lines.slice(i, i + 400).join("\n") + "\n");
      }
      if (!follow || attempt < j.attempt || j.finished_at) {
        return res.end();
      }
      let next = n;
      const timer = setInterval(() => {
        if (j.finished_at || j.state === "cancelled") {
          res.write(endLines(j).join("\n") + (endLines(j).length ? "\n" : ""));
          clearInterval(timer);
          res.end();
          return;
        }
        if (j.state === "running") {
          res.write(pick(logLines(j, 1, next), next).join("\n") + "\n");
          next += 1;
        }
      }, 700);
      req.on("close", () => clearInterval(timer));
      return;
    }
    if (path === "/queue" && method === "GET") {
      me();
      return send(res, 200, world.queue(query.get("pool")));
    }

    // Services, pipelines, images, secrets, volumes, controls and integrations: mock/resources.ts.
    if (await resourceRoutes({ world, method, path, query, body, req, res, me, send, Fail })) {
      return;
    }

    // ---------------------------------------------------------------------------- Compute

    if (path === "/services" && method === "GET") {
      const u = me();
      const all = query.get("all") === "true" && u.role === "admin";
      return send(res, 200, { items: world.services.filter((s) => all || s.owner === u.username) });
    }
    if (path === "/nodes" && method === "GET") {
      me();
      return send(res, 200, world.nodes);
    }
    if (path === "/capacity" && method === "GET") {
      me();
      return send(res, 200, world.capacity());
    }
    if (path === "/usage" && method === "GET") {
      return send(res, 200, world.usage(me().username));
    }
    if (path === "/usage/series" && method === "GET") {
      const u = me();
      const to = Date.parse(query.get("to") ?? iso(Date.now()));
      const from = Date.parse(query.get("from") ?? iso(to - 14 * 86_400_000));
      const step = Number(query.get("step") ?? 86_400);
      return send(res, 200, world.series(u.username, from, to, step));
    }
    if (path === "/settings" && method === "GET") {
      admin();
      return send(res, 200, { cu: { cpu_core: 1, memory_gib: 0.5, gpu: 10, mode: "max" } });
    }
    throw new Fail("not_found", `The mock has no ${method} ${PREFIX}${path}.`, { hint: "Add it to web/mock/plugin.ts if the dashboard needs it." });
  };

  const events = (req: IncomingMessage, res: ServerResponse) => {
    const s = session(req);
    if (!s) {
      return fail(res, new Fail("unauthenticated", "You're not signed in."));
    }
    res.writeHead(200, { "Content-Type": "text/event-stream", "Cache-Control": "no-store", Connection: "keep-alive" });
    res.write(": connected\n\n");
    const u = world.user(s.username);
    const listener = (c: Parameters<World["changed"]>[0], owner: string | null) => {
      // Members hear about their own things and platform topics, as the server does.
      if (owner && u?.role !== "admin" && owner !== s.username) {
        return;
      }
      res.write(`data: ${JSON.stringify(c)}\n\n`);
    };
    world.listeners.add(listener);
    streams.add(res);
    world.start();
    const keep = setInterval(() => res.write(": keep-alive\n\n"), 20_000);
    req.on("close", () => {
      clearInterval(keep);
      world.listeners.delete(listener);
      streams.delete(res);
      if (!streams.size) {
        world.stop();
      }
    });
  };

  return {
    name: "quark-mock-api",
    apply: "serve",
    configureServer(server) {
      server.middlewares.use(async (req: Req, res, next) => {
        const url = new URL(req.url ?? "/", "http://localhost");
        if (url.pathname === "/__mock/scenario") {
          const name = (url.searchParams.get("name") ?? "default") as Scenario;
          world.stop();
          for (const r of streams) {
            r.end();
          }
          streams.clear();
          world = new World(name);
          return send(res, 200, { scenario: name });
        }
        if (url.pathname === "/__mock/mail") {
          const mode = (url.searchParams.get("mode") ?? "settings") as MailMode;
          setMailMode(world, mode);
          return send(res, 200, { mail: mode });
        }
        if (grafanaStandIn(url.pathname, res, req)) {
          return;
        }
        if (!url.pathname.startsWith(PREFIX)) {
          return next();
        }
        const path = url.pathname.slice(PREFIX.length) || "/";
        if (world.scenario === "slow") {
          await sleep(1200);
        }
        if (world.scenario === "down") {
          return fail(res, new Fail("unavailable", "Quark did not answer. It may be restarting.", { hint: "Wait a moment, then try again." }));
        }
        if (path === "/events") {
          return events(req, res);
        }
        try {
          await route(req, res, path, url.searchParams);
        } catch (e) {
          if (e instanceof Fail) {
            return fail(res, e);
          }
          server.config.logger.error(`mock: ${req.method} ${url.pathname} threw: ${(e as Error).stack ?? e}`);
          return fail(res, new Fail("internal", "The mock hit a bug while answering."));
        }
      });
    },
  };
}
