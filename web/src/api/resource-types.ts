// Wire types for services' changes, pipelines, images, secrets, volumes, controls and
// integrations, mirrored by hand from `crates/quark-model` (service.rs and platform.rs). They sit
// beside types.ts rather than in it so the dashboard's two halves could be built side by side; the
// same rule holds: when a type changes in the crate, change it here in the same commit.
import type { CuInfo, Estimate, Expose, Job, Memory, Resources, Seconds, Service, Timestamp, Violation } from "./types.ts";

// ---------------------------------------------------------------------------- service.rs

/** A change to a running service. A new image, resources or environment rolls the replicas. */
export interface ServicePatch {
  image?: string;
  replicas?: number;
  resources?: Resources;
  env?: Record<string, string>;
  expose?: Expose;
  /** Adds time to a temporary service, up to the policy's `max_temporary_ttl` from now. */
  extend?: Seconds | string;
  persistent?: boolean;
}

export type ControlAction = "start" | "stop" | "restart" | "logs";
export const CONTROL_ACTIONS: ControlAction[] = ["start", "stop", "restart", "logs"];

export interface ControlSpec {
  name: string;
  title?: string;
  jobs?: string[];
  services?: string[];
  actions?: ControlAction[];
  expose?: Expose;
  ttl?: Seconds | string;
}

export interface Control {
  id: string;
  owner: string;
  spec: ControlSpec;
  urls: { url: string; public: boolean }[];
  expires_at?: Timestamp;
  created_at: Timestamp;
}

// ---------------------------------------------------------------------------- platform.rs: images

export interface Retention {
  keep_last?: number | null;
  keep_within?: Seconds | string | null;
  keep_tags?: string[];
  untagged_after?: Seconds | string;
}

/** The platform default (platform.rs `Retention::default`), used when a repository has none. */
export const DEFAULT_RETENTION: Required<Pick<Retention, "keep_last" | "keep_within" | "keep_tags">> & { untagged_after: Seconds } = {
  keep_last: 10,
  keep_within: 14 * 86_400,
  keep_tags: ["latest"],
  untagged_after: 86_400,
};

export interface Repository {
  /** `<owner>/<repo>`. */
  name: string;
  owner: string;
  tags: number;
  /** Bytes of the layers its tags reference, each shared layer once. */
  size_bytes: number;
  pushed_at?: Timestamp;
  pulled_at?: Timestamp;
  /** Absent: the platform default applies. */
  retention?: Retention;
}

export interface ImageTag {
  repository: string;
  tag: string;
  digest: string;
  size_bytes: number;
  platforms: string[];
  pushed_at: Timestamp;
  pulled_at?: Timestamp;
  /** What a spec's `image` says to run this tag: `<owner>/<repo>:<tag>`. */
  reference: string;
  /** Workloads queued or running with it. A tag in use is never pruned or deleted. */
  in_use: number;
}

export interface GcReport {
  started_at: Timestamp;
  finished_at: Timestamp;
  tags_removed: number;
  manifests_removed: number;
  blobs_removed: number;
  bytes_freed: number;
  error?: string;
}

export interface RegistryUsage {
  repositories: number;
  tags: number;
  stored_bytes: number;
  /** Absent when the volume's free space is unknown. */
  free_bytes?: number;
  last_gc?: GcReport;
}

// ---------------------------------------------------------------------------- platform.rs: secrets, volumes

export interface Secret {
  name: string;
  owner: string;
  created_at: Timestamp;
  updated_at: Timestamp;
  /** Ids of jobs, services and controls that use it. */
  used_by?: string[];
}

export interface SetSecret {
  value: string;
}

/** platform.rs `SECRET_MAX_BYTES`. */
export const SECRET_MAX_BYTES = 64 * 1024;

export interface Volume {
  name: string;
  owner: string;
  size: Memory;
  /** The node its data lives on, once used. Work that mounts it runs there. */
  node?: string;
  created_at: Timestamp;
  /** Ids of unfinished jobs and services that mount it. */
  used_by?: string[];
}

// ---------------------------------------------------------------------------- platform.rs: dashboards

export type ChartKind = "timeseries" | "stat" | "gauge" | "bar" | "table";

export interface Chart {
  title: string;
  query: string;
  kind?: ChartKind;
  unit?: string;
  legend?: string;
  width?: number;
}

export interface DashboardTarget {
  job?: string;
  service?: string;
  pipeline?: string;
}

export interface DashboardSpec {
  name: string;
  title?: string;
  target?: DashboardTarget;
  charts: Chart[];
}

export interface Dashboard {
  id: string;
  owner: string;
  spec: DashboardSpec;
  builtin: boolean;
  url: string;
  embed_path: string;
  created_at: Timestamp;
  updated_at: Timestamp;
}

// ---------------------------------------------------------------------------- platform.rs: integrations

export type IntegrationScope = "platform" | "user";
export type IntegrationStatus = "pending" | "ready" | "error";
export type IntegrationKind = "cloudflare" | "domain";

/** Connects a Cloudflare zone. The token is stored encrypted and never returned. */
export interface CloudflareSetup {
  name: string;
  account_id: string;
  zone: string;
  /** The zone itself or a subdomain of it. Defaults to the zone. */
  domain?: string | null;
  api_token: string;
}

/** A domain whose every name already reaches Quark's public gateway. */
export interface DomainSetup {
  name: string;
  domain: string;
  /** With it, Quark runs the tunnel's connector. Stored encrypted and never returned. */
  tunnel_token?: string | null;
}

export interface Integration {
  id: string;
  /** `cloudflare` or `domain`; kept a string so a new kind does not break the client. */
  kind: string;
  scope: IntegrationScope;
  owner?: string;
  name: string;
  account_id?: string;
  zone?: string;
  domain: string;
  tunnel_id?: string;
  connector: boolean;
  status: IntegrationStatus;
  message?: string;
  /** Hostnames currently published through it. */
  hostnames: number;
  created_at: Timestamp;
}

// ---------------------------------------------------------------------------- platform.rs: manifests

export interface Manifest {
  pipeline?: string;
  jobs?: import("./types.ts").JobSpec[];
  services?: import("./types.ts").ServiceSpec[];
  dashboards?: DashboardSpec[];
  controls?: ControlSpec[];
}

export interface PlannedItem {
  name: string;
  estimate: Estimate;
}

export interface Plan {
  jobs: PlannedItem[];
  services: PlannedItem[];
  max_cost: number;
  service_rate: number;
  violations?: Violation[];
  warnings?: string[];
  ok: boolean;
}

export interface Applied {
  pipeline?: string;
  jobs: Job[];
  services: Service[];
  dashboards: Dashboard[];
  controls: Control[];
  plan: Plan;
}

/** `running` while any job is unfinished, then `succeeded`, `failed` or `cancelled`. */
export type PipelineState = "running" | "succeeded" | "failed" | "cancelled" | string;

export interface Pipeline {
  name: string;
  owner: string;
  state: PipelineState;
  jobs: Job[];
  services: Service[];
  dashboards: Dashboard[];
  controls: Control[];
  cu: CuInfo;
  created_at: Timestamp;
}
