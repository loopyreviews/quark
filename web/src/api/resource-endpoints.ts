// One typed function per route of services, pipelines, images, secrets, volumes, controls and
// integrations, named after docs/api.md. Pages call these, never `fetch`.
import { api, newIdempotencyKey, type RequestOptions } from "./client.ts";
import type { Estimate, Page, Service, ServiceSpec, ServiceState, WorkloadEvent } from "./types.ts";
import type {
  Applied,
  CloudflareSetup,
  Control,
  ControlSpec,
  DomainSetup,
  GcReport,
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
} from "./resource-types.ts";

type Signal = { signal?: AbortSignal };

const enc = encodeURIComponent;

// ------------------------------------------------------------------------------ Services

export interface ServiceFilter {
  state?: ServiceState[];
  pipeline?: string;
  user?: string;
  all?: boolean;
  limit?: number;
  cursor?: string;
}

export const listServicesBy = (f: ServiceFilter = {}, o: Signal = {}) =>
  api<Page<Service>>("/services", { ...o, query: { state: f.state, pipeline: f.pipeline, user: f.user, all: f.all, limit: f.limit, cursor: f.cursor } });
export const getService = (id: string, o: Signal = {}) => api<Service>(`/services/${enc(id)}`, o);
export const createService = (spec: ServiceSpec, idempotencyKey = newIdempotencyKey()) => api<Service>("/services", { method: "POST", body: spec, idempotencyKey });
/** `POST /services?dry_run=true`: validated and estimated, nothing created. */
export const estimateService = (spec: ServiceSpec, o: Signal = {}) => api<Estimate>("/services", { ...o, method: "POST", body: spec, query: { dry_run: true } });
export const patchService = (id: string, body: ServicePatch) => api<Service>(`/services/${enc(id)}`, { method: "PATCH", body });
export const estimatePatch = (id: string, body: ServicePatch, o: Signal = {}) => api<Estimate>(`/services/${enc(id)}`, { ...o, method: "PATCH", body, query: { dry_run: true } });
export const stopService = (id: string) => api<Service>(`/services/${enc(id)}/stop`, { method: "POST" });
export const startService = (id: string) => api<Service>(`/services/${enc(id)}/start`, { method: "POST" });
export const restartService = (id: string) => api<Service>(`/services/${enc(id)}/restart`, { method: "POST" });
export const deleteService = (id: string) => api<null>(`/services/${enc(id)}`, { method: "DELETE" });
export const getServiceEvents = (id: string, o: Signal = {}) => api<WorkloadEvent[]>(`/services/${enc(id)}/events`, o);

/** The path and query of a service's log stream, for `streamLines`. */
export function serviceLogsRequest(id: string, q: { replica?: number; tail?: number; timestamps?: boolean; follow?: boolean }): { path: string; query: RequestOptions["query"] } {
  return { path: `/services/${enc(id)}/logs`, query: { replica: q.replica, tail: q.tail, timestamps: q.timestamps, follow: q.follow } };
}

// ------------------------------------------------------------------------------ Pipelines

export const applyManifest = (m: Manifest, opts: { replace?: boolean; idempotencyKey?: string } = {}) =>
  api<Applied>("/apply", { method: "POST", body: m, query: { replace: opts.replace }, idempotencyKey: opts.idempotencyKey ?? newIdempotencyKey() });
export const planManifest = (m: Manifest, opts: Signal & { replace?: boolean } = {}) =>
  api<Plan>("/apply", { signal: opts.signal, method: "POST", body: m, query: { dry_run: true, replace: opts.replace } });
export const listPipelines = (q: { limit?: number; cursor?: string } = {}, o: Signal = {}) => api<Page<Pipeline>>("/pipelines", { ...o, query: q });
export const getPipeline = (name: string, o: Signal = {}) => api<Pipeline>(`/pipelines/${enc(name)}`, o);
export const cancelPipeline = (name: string) => api<Pipeline>(`/pipelines/${enc(name)}/cancel`, { method: "POST" });
export const deletePipeline = (name: string) => api<null>(`/pipelines/${enc(name)}`, { method: "DELETE" });

// ------------------------------------------------------------------------------ Images

/** `owner/name` as two path segments, each encoded. */
const repoPath = (repo: string) => repo.split("/").map(enc).join("/");

export const listRepositories = (q: { user?: string; limit?: number; cursor?: string } = {}, o: Signal = {}) => api<Page<Repository>>("/images", { ...o, query: q });
export const getRepository = (repo: string, o: Signal = {}) => api<Repository>(`/images/${repoPath(repo)}`, o);
export const listTags = (repo: string, o: Signal = {}) => api<ImageTag[]>(`/images/${repoPath(repo)}/tags`, o);
export const deleteRepository = (repo: string) => api<null>(`/images/${repoPath(repo)}`, { method: "DELETE" });
export const deleteTag = (repo: string, tag: string) => api<null>(`/images/${repoPath(repo)}/tags/${enc(tag)}`, { method: "DELETE" });
/** `null` returns the repository to the platform default. */
export const setRetention = (repo: string, r: Retention | null) => api<Repository>(`/images/${repoPath(repo)}/retention`, { method: "PUT", body: r });
export const getRegistryUsage = (o: Signal = {}) => api<RegistryUsage>("/registry", o);
/** Admins: applies every repository's retention and deletes unreferenced layers now. */
export const collectGarbage = () => api<GcReport>("/registry/gc", { method: "POST" });

// ------------------------------------------------------------------------------ Secrets and volumes

export const listSecrets = (o: Signal = {}) => api<Secret[]>("/secrets", o);
export const setSecret = (name: string, value: string) => api<Secret>(`/secrets/${enc(name)}`, { method: "PUT", body: { value } });
export const deleteSecret = (name: string) => api<null>(`/secrets/${enc(name)}`, { method: "DELETE" });
export const listVolumes = (o: Signal = {}) => api<Volume[]>("/volumes", o);
export const deleteVolume = (name: string) => api<null>(`/volumes/${enc(name)}`, { method: "DELETE" });

// ------------------------------------------------------------------------------ Controls

export const listControls = (o: Signal = {}) => api<Control[]>("/controls", o);
export const createControl = (spec: ControlSpec, idempotencyKey = newIdempotencyKey()) => api<Control>("/controls", { method: "POST", body: spec, idempotencyKey });
export const deleteControl = (id: string) => api<null>(`/controls/${enc(id)}`, { method: "DELETE" });

// ------------------------------------------------------------------------------ Integrations

export type IntegrationScopeQuery = "platform" | "user";

export const listIntegrations = (o: Signal = {}) => api<Integration[]>("/integrations", o);
export const getIntegration = (id: string, o: Signal = {}) => api<Integration>(`/integrations/${enc(id)}`, o);
export const createCloudflare = (body: CloudflareSetup, scope: IntegrationScopeQuery, idempotencyKey = newIdempotencyKey()) =>
  api<Integration>("/integrations/cloudflare", { method: "POST", body, query: { scope: scope === "platform" ? "platform" : undefined }, idempotencyKey });
export const createDomain = (body: DomainSetup, scope: IntegrationScopeQuery, idempotencyKey = newIdempotencyKey()) =>
  api<Integration>("/integrations/domain", { method: "POST", body, query: { scope: scope === "platform" ? "platform" : undefined }, idempotencyKey });
export const checkIntegration = (id: string) => api<Integration>(`/integrations/${enc(id)}/check`, { method: "POST" });
export const deleteIntegration = (id: string) => api<null>(`/integrations/${enc(id)}`, { method: "DELETE" });
