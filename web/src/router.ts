// A small history router, ported from Qubit's: the dashboard has a few dozen routes and needs no
// library. Every page has a real URL; `parseRoute` turns a path into a typed route and the
// `paths` helpers build paths, so links and routes cannot drift apart.
import { useSyncExternalStore } from "react";

export type Route =
  | { name: "overview" }
  | { name: "jobs" }
  | { name: "job-new" }
  | { name: "job"; id: string }
  | { name: "queue" }
  | { name: "account" }
  | { name: "signin" }
  | { name: "setup" }
  | { name: "invite"; token: string }
  | { name: "reset"; token: string }
  | { name: "forgot" }
  | { name: "confirm-email"; token: string }
  | { name: "device" }
  | { name: "kit" }
  | { name: "services" }
  | { name: "service-new" }
  | { name: "service"; id: string }
  | { name: "pipelines" }
  | { name: "pipeline-apply" }
  | { name: "pipeline"; pipeline: string }
  | { name: "images" }
  | { name: "repository"; repo: string }
  | { name: "secrets" }
  | { name: "volumes" }
  | { name: "controls" }
  | { name: "control-new" }
  | { name: "integrations" }
  | { name: "integration-new" }
  | { name: "integration"; id: string }
  | { name: "nodes" }
  | { name: "node"; id: string }
  | { name: "usage" }
  | { name: "dashboards" }
  | { name: "dashboard"; id: string }
  | { name: "dashboard-new" }
  | { name: "dashboard-edit"; id: string }
  | { name: "explore" }
  | { name: "people" }
  | { name: "person"; username: string }
  | { name: "admin-settings" }
  | { name: "audit" }
  | { name: "notfound" };

/** The sections the sidebar links to by name. */
export type SectionKey =
  | "services"
  | "pipelines"
  | "images"
  | "secrets"
  | "dashboards"
  | "integrations"
  | "nodes"
  | "usage"
  | "users"
  | "settings"
  | "audit";

const listeners = new Set<() => void>();

function emit() {
  for (const l of listeners) {
    l();
  }
}

if (typeof window !== "undefined") {
  window.addEventListener("popstate", emit);
}

function subscribe(l: () => void) {
  listeners.add(l);
  return () => {
    listeners.delete(l);
  };
}

const snapshot = () => location.pathname + location.search;

/** The current path and query; re-renders on every navigation. */
export function useLocation(): string {
  return useSyncExternalStore(subscribe, snapshot);
}

/**
 * Whether `to` is the documentation site's: `/docs` and everything under it are static pages
 * the server answers itself, never a route of this app.
 */
export function isDocs(to: string): boolean {
  const path = to.split(/[?#]/)[0];
  return path === "/docs" || path.startsWith("/docs/");
}

export function navigate(to: string, opts: { replace?: boolean; keepScroll?: boolean } = {}) {
  if (isDocs(to)) {
    if (opts.replace) {
      location.replace(to);
    } else {
      location.assign(to);
    }
    return;
  }
  if (to === snapshot()) {
    return;
  }
  if (opts.replace) {
    history.replaceState(null, "", to);
  } else {
    history.pushState(null, "", to);
  }
  if (!opts.keepScroll) {
    window.scrollTo(0, 0);
  }
  emit();
}

/** Click handler for `<a href>`: client-side navigation unless a modifier asks for a new tab. */
export function linkClick(e: React.MouseEvent, href: string) {
  if (e.defaultPrevented || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey || e.button !== 0 || isDocs(href)) {
    return;
  }
  e.preventDefault();
  navigate(href);
}

const ID = "([A-Za-z0-9._-]{1,128})";

export function parseRoute(pathname: string): Route {
  const p = pathname.replace(/\/+$/, "") || "/";
  if (p === "/") {
    return { name: "overview" };
  }
  if (p === "/jobs") {
    return { name: "jobs" };
  }
  if (p === "/jobs/new") {
    return { name: "job-new" };
  }
  let m = new RegExp(`^/jobs/${ID}$`).exec(p);
  if (m) {
    return { name: "job", id: decodeURIComponent(m[1]) };
  }
  if (p === "/queue") {
    return { name: "queue" };
  }
  if (p === "/account") {
    return { name: "account" };
  }
  if (p === "/signin") {
    return { name: "signin" };
  }
  if (p === "/setup") {
    return { name: "setup" };
  }
  if (p === "/device") {
    return { name: "device" };
  }
  m = /^\/invite\/([A-Za-z0-9_-]{1,256})$/.exec(p);
  if (m) {
    return { name: "invite", token: m[1] };
  }
  m = /^\/reset\/([A-Za-z0-9_-]{1,256})$/.exec(p);
  if (m) {
    return { name: "reset", token: m[1] };
  }
  if (p === "/forgot-password") {
    return { name: "forgot" };
  }
  m = /^\/confirm-email\/([A-Za-z0-9_-]{1,256})$/.exec(p);
  if (m) {
    return { name: "confirm-email", token: m[1] };
  }
  if (p === "/kit") {
    return { name: "kit" };
  }
  const resource = parseResourceRoute(p);
  if (resource) {
    return resource;
  }
  const part2 = parsePart2(p);
  if (part2) {
    return part2;
  }
  return { name: "notfound" };
}

/** A path segment decoded, or as it stands when its escapes are broken. */
function safeDecode(s: string): string {
  try {
    return decodeURIComponent(s);
  } catch {
    return s;
  }
}

/** The routes of the nodes, usage, dashboards and admin pages. */
function parsePart2(p: string): Route | null {
  let m: RegExpExecArray | null;
  if (p === "/nodes") {
    return { name: "nodes" };
  }
  if ((m = new RegExp(`^/nodes/${ID}$`).exec(p))) {
    return { name: "node", id: decodeURIComponent(m[1]) };
  }
  if (p === "/usage") {
    return { name: "usage" };
  }
  if (p === "/dashboards") {
    return { name: "dashboards" };
  }
  if (p === "/dashboards/new") {
    return { name: "dashboard-new" };
  }
  if (p === "/dashboards/explore") {
    return { name: "explore" };
  }
  // Dashboard ids include built-in keys like `my-work` and `pipeline:nightly`.
  if ((m = /^\/dashboards\/([^/]{1,200})\/edit$/.exec(p))) {
    return { name: "dashboard-edit", id: safeDecode(m[1]) };
  }
  if ((m = /^\/dashboards\/([^/]{1,200})$/.exec(p))) {
    return { name: "dashboard", id: safeDecode(m[1]) };
  }
  if (p === "/admin/users") {
    return { name: "people" };
  }
  if ((m = /^\/admin\/users\/([a-z][a-z0-9-]{0,63})$/.exec(p))) {
    return { name: "person", username: m[1] };
  }
  if (p === "/admin/settings") {
    return { name: "admin-settings" };
  }
  if (p === "/admin/audit") {
    return { name: "audit" };
  }
  return null;
}

/** `?a=1&b=2` from a record, leaving out empty values; "" when nothing is left. */
function qs(q: Record<string, string | undefined> = {}): string {
  const out = new URLSearchParams();
  for (const [k, v] of Object.entries(q)) {
    if (v) {
      out.set(k, v);
    }
  }
  const s = out.toString();
  return s ? `?${s}` : "";
}

export const paths = {
  overview: () => "/",
  jobs: (query?: string) => (query ? `/jobs?${query}` : "/jobs"),
  newJob: () => "/jobs/new",
  job: (id: string) => `/jobs/${encodeURIComponent(id)}`,
  queue: () => "/queue",
  account: () => "/account",
  signin: (next?: string) => (next && next !== "/" ? `/signin?next=${encodeURIComponent(next)}` : "/signin"),
  setup: () => "/setup",
  forgot: () => "/forgot-password",
  device: (code?: string) => (code ? `/device?code=${encodeURIComponent(code)}` : "/device"),
  service: (id: string) => `/services/${encodeURIComponent(id)}`,
  services: () => "/services",
  node: (name: string) => `/nodes/${encodeURIComponent(name)}`,
  newService: () => "/services/new",
  pipelines: () => "/pipelines",
  pipeline: (name: string) => `/pipelines/${encodeURIComponent(name)}`,
  applyManifest: () => "/pipelines/apply",
  images: () => "/images",
  repository: (repo: string) => `/images/${repo.split("/").map(encodeURIComponent).join("/")}`,
  secrets: () => "/secrets",
  volumes: () => "/volumes",
  controls: () => "/controls",
  newControl: () => "/controls/new",
  integrations: () => "/integrations",
  newIntegration: () => "/integrations/new",
  integration: (id: string) => `/integrations/${encodeURIComponent(id)}`,
  nodes: () => "/nodes",
  usage: (q?: Record<string, string | undefined>) => `/usage${qs(q)}`,
  dashboards: () => "/dashboards",
  dashboard: (id: string, q?: Record<string, string | undefined>) => `/dashboards/${encodeURIComponent(id)}${qs(q)}`,
  newDashboard: (q?: Record<string, string | undefined>) => `/dashboards/new${qs(q)}`,
  editDashboard: (id: string) => `/dashboards/${encodeURIComponent(id)}/edit`,
  explore: (q?: Record<string, string | undefined>) => `/dashboards/explore${qs(q)}`,
  people: () => "/admin/users",
  person: (username: string) => `/admin/users/${encodeURIComponent(username)}`,
  adminSettings: () => "/admin/settings",
  audit: (q?: Record<string, string | undefined>) => `/admin/audit${qs(q)}`,
  section: (s: SectionKey) => (s === "users" || s === "settings" || s === "audit" ? `/admin/${s}` : `/${s}`),
};

/** The services, pipelines, images, secrets, volumes, controls and integrations pages. */
function parseResourceRoute(p: string): Route | null {
  const fixed: Record<string, Route> = {
    "/services": { name: "services" },
    "/services/new": { name: "service-new" },
    "/pipelines": { name: "pipelines" },
    "/pipelines/apply": { name: "pipeline-apply" },
    "/images": { name: "images" },
    "/secrets": { name: "secrets" },
    "/volumes": { name: "volumes" },
    "/controls": { name: "controls" },
    "/controls/new": { name: "control-new" },
    "/integrations": { name: "integrations" },
    "/integrations/new": { name: "integration-new" },
  };
  if (fixed[p]) {
    return fixed[p];
  }
  let m = new RegExp(`^/services/${ID}$`).exec(p);
  if (m) {
    return { name: "service", id: decodeURIComponent(m[1]) };
  }
  m = new RegExp(`^/pipelines/${ID}$`).exec(p);
  if (m) {
    return { name: "pipeline", pipeline: decodeURIComponent(m[1]) };
  }
  m = new RegExp(`^/images/${ID}/${ID}$`).exec(p);
  if (m) {
    return { name: "repository", repo: `${decodeURIComponent(m[1])}/${decodeURIComponent(m[2])}` };
  }
  m = new RegExp(`^/integrations/${ID}$`).exec(p);
  if (m) {
    return { name: "integration", id: decodeURIComponent(m[1]) };
  }
  return null;
}

/** Only same-site paths are followed after signing in, never another origin. */
export function safeNext(next: string | null): string | null {
  if (!next || !next.startsWith("/") || next.startsWith("//") || next.includes("\\")) {
    return null;
  }
  return next;
}
