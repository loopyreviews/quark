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
  /** A destination the next part of the dashboard fills in; see web/README.md. */
  | { name: "later"; section: LaterSection; param?: string }
  | { name: "notfound" };

export type LaterSection =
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

export function navigate(to: string, opts: { replace?: boolean; keepScroll?: boolean } = {}) {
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
  if (e.defaultPrevented || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey || e.button !== 0) {
    return;
  }
  e.preventDefault();
  navigate(href);
}

const LATER: Record<string, LaterSection> = {
  services: "services",
  pipelines: "pipelines",
  images: "images",
  secrets: "secrets",
  dashboards: "dashboards",
  integrations: "integrations",
  nodes: "nodes",
  usage: "usage",
};

const ID = "([A-Za-z0-9._-]{1,128})";

export function parseRoute(pathname: string): Route {
  const p = pathname.replace(/\/+$/, "") || "/";
  const seg = p.split("/").slice(1);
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
  if (p === "/kit") {
    return { name: "kit" };
  }
  const resource = parseResourceRoute(p);
  if (resource) {
    return resource;
  }
  const later = LATER[seg[0]];
  if (later && seg.length <= 3) {
    return { name: "later", section: later, param: seg.slice(1).join("/") || undefined };
  }
  if (seg[0] === "admin" && seg.length === 2 && (seg[1] === "users" || seg[1] === "settings" || seg[1] === "audit")) {
    return { name: "later", section: seg[1] };
  }
  return { name: "notfound" };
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
  later: (s: LaterSection) => (s === "users" || s === "settings" || s === "audit" ? `/admin/${s}` : `/${s}`),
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
