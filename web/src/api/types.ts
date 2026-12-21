// The wire types of the Quark API, mirrored by hand from `crates/quark-model`. The Rust crate is
// the contract (see docs/api.md); each block names the file it comes from. When a type changes
// there, change it here in the same commit.
//
// Conventions carried over from the model:
// - Times are RFC 3339 strings in UTC.
// - Durations are whole seconds on output. On input the server also takes "30m", "2h", "1h30m".
// - CPU and memory are quantity strings ("500m", "8Gi"). CPU may be a bare number on input.
// - Compute units are numbers rounded to four places.

/** An RFC 3339 timestamp in UTC. */
export type Timestamp = string;
/** Whole seconds. Inputs may also send a string like "2h". */
export type Seconds = number;
/** A CPU quantity: "2", "500m". */
export type Cpu = string;
/** A memory quantity: "512Mi", "8Gi". */
export type Memory = string;
/** Compute units, or a rate in compute units per hour. */
export type Cu = number;

// ---------------------------------------------------------------------------- error.rs

export type ErrorCode =
  | "invalid_request"
  | "validation_failed"
  | "unauthenticated"
  | "forbidden"
  | "policy_denied"
  | "not_found"
  | "conflict"
  | "quota_exceeded"
  | "unschedulable"
  | "rate_limited"
  | "setup_required"
  | "not_configured"
  | "unavailable"
  | "internal";

/** One thing wrong with a request, pinned to the field it is about (`resources.memory`, `after[1]`). */
export interface Violation {
  /** The path of the field. Empty for the request as a whole. */
  field: string;
  code: string;
  message: string;
}

/** The body of a failed request, inside `{"error": ...}`. */
export interface ApiErrorBody {
  code: ErrorCode;
  message: string;
  hint?: string;
  retryable: boolean;
  violations?: Violation[];
  request_id?: string;
}

export interface Page<T> {
  items: T[];
  next_cursor?: string | null;
}

export const PAGE_DEFAULT = 50;
export const PAGE_MAX = 500;

// ---------------------------------------------------------------------------- resources.rs

export interface Resources {
  cpu: Cpu;
  memory: Memory;
  gpu: number;
}

// ---------------------------------------------------------------------------- cu.rs

export type CuMode = "max" | "sum";

export interface CuWeights {
  cpu_core: number;
  memory_gib: number;
  gpu: number;
  mode: CuMode;
}

export type WindowKind = "week" | "month";

// ---------------------------------------------------------------------------- policy.rs

export type Role = "admin" | "member" | "viewer";

export interface Policy {
  submit_jobs: boolean;
  max_priority: Priority;
  preempt: boolean;
  native_runtime: boolean;
  create_services: boolean;
  persistent_services: boolean;
  public_services: boolean;
  push_images: boolean;
  manage_dashboards: boolean;
  own_integrations: boolean;
  max_cpu: Cpu;
  max_memory: Memory;
  max_gpu: number;
  max_workers: number;
  max_replicas: number;
  max_runtime: Seconds;
  max_temporary_ttl: Seconds;
  max_running_jobs: number;
  max_queued_jobs: number;
  max_services: number;
  /** `null` is every pool. */
  pools: string[] | null;
  /** `null` is unlimited. */
  cu_weekly: Cu | null;
  cu_monthly: Cu | null;
  registry_quota: Memory | null;
}

/** Overrides of single policy fields. Missing inherits; an explicit `null` means unlimited. */
export type PolicyPatch = Partial<Policy>;

// ---------------------------------------------------------------------------- usage.rs

export interface WindowUsage {
  kind: WindowKind;
  start: Timestamp;
  end: Timestamp;
  used: Cu;
  reserved: Cu;
  /** `null` is unlimited. */
  limit: Cu | null;
  /** `null` when unlimited. */
  remaining: Cu | null;
}

export interface UsageSummary {
  week: WindowUsage;
  month: WindowUsage;
  /** Units per hour the user's running work holds right now. */
  rate: Cu;
}

export interface UserUsage extends UsageSummary {
  username: string;
  display_name: string;
  avatar_url?: string;
  running_jobs: number;
  queued_jobs: number;
  services: number;
}

export interface NodeUsage {
  node: string;
  week: Cu;
  month: Cu;
  capacity_rate: Cu;
  rate: Cu;
}

export interface Capacity {
  nodes: number;
  nodes_ready: number;
  schedulable: Resources;
  allocated: Resources;
  free: Resources;
  largest_free: Resources;
  capacity_rate: Cu;
  rate: Cu;
  running_jobs: number;
  queued_jobs: number;
  services: number;
  week_used: Cu;
  month_used: Cu;
}

export type UsageGroup = "total" | "user" | "node" | "kind" | "workload";

export interface UsageLine {
  key: string;
  values: Cu[];
  total: Cu;
}

export interface UsageSeries {
  from: Timestamp;
  to: Timestamp;
  step: Seconds;
  group: UsageGroup;
  series: UsageLine[];
}

// ---------------------------------------------------------------------------- user.rs

export type UserStatus = "active" | "disabled";

export interface User {
  id: string;
  username: string;
  email?: string;
  /** Set by an admin, or confirmed by a mailed link. Reset links go only to a confirmed address. */
  email_confirmed?: boolean;
  display_name: string;
  /**
   * The profile picture: a relative URL carrying a version, so the bytes behind it never change.
   * Absent when there is none.
   */
  avatar_url?: string;
  role: Role;
  status: UserStatus;
  policy: Policy;
  overrides?: PolicyPatch;
  created_at: Timestamp;
  last_seen_at?: Timestamp;
}

export interface UserRef {
  username: string;
  display_name: string;
  avatar_url?: string;
  role: Role;
}

/** The largest profile picture the server accepts, in bytes (user.rs `AVATAR_MAX_BYTES`). */
export const AVATAR_MAX_BYTES = 512 * 1024;

/** An admin creating a user. With a password the account is ready; without, an invite link comes back. */
export interface CreateUser {
  username: string;
  email?: string | null;
  display_name?: string | null;
  role?: Role;
  password?: string | null;
  overrides?: PolicyPatch;
  /** Email the invite link when the server sends email. Default true. */
  send_email?: boolean;
}

export interface CreatedUser {
  user: User;
  /** A one-time link for the user to choose their password, when none was given. */
  invite_url?: string;
  /** How emailing the link went, when there is a link. */
  invite_email?: Delivery;
}

/** Changes to a user. `overrides` replaces the user's overrides as a whole; `{}` clears them. */
export interface UpdateUser {
  email?: string;
  display_name?: string;
  role?: Role;
  status?: UserStatus;
  overrides?: PolicyPatch;
}

export interface Me {
  user: User;
  usage: UsageSummary;
  /** Present when the request was authenticated by an API token. */
  token?: Token;
  /** A change of address waiting for the link mailed to it. */
  pending_email?: PendingEmail;
}

export interface PendingEmail {
  email: string;
  expires_at: Timestamp;
}

/** Changing one's own address. */
export interface ChangeEmail {
  email: string;
  password: string;
}

/** With email on, the new address waits for its link; with email off, it is changed at once. */
export type EmailChange = { status: "pending"; email: string; expires_at: Timestamp } | { status: "changed"; email: string };

export interface ConfirmEmail {
  token: string;
}

export interface ConfirmedEmail {
  username: string;
  email: string;
}

export interface ForgotPassword {
  /** A username or an email address. */
  login: string;
}

export interface Login {
  /** A username or an email address. */
  login: string;
  password: string;
}

export interface Setup {
  setup_token: string;
  username: string;
  email?: string | null;
  display_name?: string | null;
  password: string;
}

export interface ChangePassword {
  current: string;
  new: string;
}

export interface AcceptInvite {
  token: string;
  password: string;
  display_name?: string | null;
}

/** The shortest password the server accepts (user.rs `PASSWORD_MIN`). */
export const PASSWORD_MIN = 10;

export type Scope = "read" | "write" | "admin" | "registry";

export interface Token {
  id: string;
  name: string;
  prefix: string;
  scopes: Scope[];
  created_at: Timestamp;
  expires_at?: Timestamp;
  last_used_at?: Timestamp;
}

export interface CreateToken {
  name: string;
  scopes: Scope[];
  expires_in?: Seconds | string | null;
}

/** The token, flattened, with its secret. Shown once. */
export interface CreatedToken extends Token {
  secret: string;
}

export const TOKEN_PREFIX = "qk_";

/** `reset` is a link for someone who already has a password: it sets a new one. */
export type InviteKind = "invite" | "reset";

export interface Invite {
  id: string;
  kind?: InviteKind;
  username: string;
  created_by: string;
  created_at: Timestamp;
  expires_at: Timestamp;
  url?: string;
  /** How emailing the link went. Only in the answer that made it. */
  email?: Delivery;
}

// ---------------------------------------------------------------------------- mail.rs

/** How an email went. A failure never fails the request: the link is in the answer either way. */
export type Delivery =
  | { status: "sent"; to: string }
  | { status: "failed"; to: string; error: string }
  | { status: "off" }
  | { status: "no_address" }
  | { status: "skipped" };

export type MailProvider = "ses" | "smtp" | "file";
export type MailSource = "environment" | "settings" | "off";
export type SmtpSecurity = "tls" | "starttls" | "none";

export interface SesSettings {
  region: string;
  access_key_id: string;
  port: number;
}

export interface SmtpSettings {
  host: string;
  port: number;
  security: SmtpSecurity;
  username: string;
}

/** The email settings as an admin sees them. Never a secret. */
export interface MailSettings {
  source: MailSource;
  provider?: MailProvider;
  from?: string;
  /** What mail goes through, in words: "Amazon SES (eu-west-1)". */
  via?: string;
  ses?: SesSettings;
  smtp?: SmtpSettings;
  has_secret: boolean;
  updated_by?: string;
  updated_at?: Timestamp;
}

/** Settings to save. A secret left out keeps the one saved for the same provider. */
export type SetMailSettings =
  | { provider: "ses"; from: string; region: string; access_key_id: string; secret_access_key?: string; port?: number }
  | { provider: "smtp"; from: string; host: string; port: number; security?: SmtpSecurity; username?: string; password?: string };

export interface MailTest {
  to: string;
  via: string;
}

/** Regions with an SES SMTP endpoint (quark-mail `SES_REGIONS`). */
export const SES_REGIONS: readonly string[] = [
  "us-east-1",
  "us-east-2",
  "us-west-1",
  "us-west-2",
  "ca-central-1",
  "eu-west-1",
  "eu-west-2",
  "eu-west-3",
  "eu-central-1",
  "eu-north-1",
  "eu-south-1",
  "ap-south-1",
  "ap-northeast-1",
  "ap-northeast-2",
  "ap-northeast-3",
  "ap-southeast-1",
  "ap-southeast-2",
  "sa-east-1",
  "me-south-1",
  "af-south-1",
  "il-central-1",
  "us-gov-west-1",
];

export interface DeviceRequest {
  user_code: string;
  client_name: string;
  scopes: Scope[];
  expires_at: Timestamp;
}

export interface DeviceDecision {
  user_code: string;
  approve: boolean;
}

// ---------------------------------------------------------------------------- job.rs

export type Priority = "low" | "normal" | "high" | "urgent";
export const PRIORITIES: Priority[] = ["low", "normal", "high", "urgent"];

export type Runtime = "container" | "native";
export type AfterPolicy = "succeeded" | "finished";

export interface SecretRef {
  name: string;
  env?: string;
}

export interface MetricsSpec {
  port: number;
  path?: string;
  interval?: Seconds;
}

export interface VolumeMount {
  name: string;
  path: string;
  size?: Memory;
  read_only?: boolean;
}

export interface JobSpec {
  name: string;
  image?: string;
  command?: string[];
  args?: string[];
  env?: Record<string, string>;
  secrets?: SecretRef[];
  resources: Resources;
  workers?: number;
  max_runtime?: Seconds | string;
  retries?: number;
  priority?: Priority;
  after?: string[];
  after_policy?: AfterPolicy;
  runtime?: Runtime;
  node?: string;
  pool?: string;
  working_dir?: string;
  metrics?: MetricsSpec;
  volumes?: VolumeMount[];
  labels?: Record<string, string>;
  preemptible?: boolean;
  pipeline?: string;
}

export type JobState = "queued" | "starting" | "running" | "succeeded" | "failed" | "cancelled" | "timed_out";
export const JOB_STATES: JobState[] = ["queued", "starting", "running", "succeeded", "failed", "cancelled", "timed_out"];

/** The job will not change state again (job.rs `JobState::is_terminal`). */
export function isTerminal(s: JobState): boolean {
  return s === "succeeded" || s === "failed" || s === "cancelled" || s === "timed_out";
}

/** Stable codes for `Job.reason` (job.rs `reason`). */
export type JobReason =
  | "pending"
  | "capacity"
  | "quota"
  | "dependency"
  | "concurrency"
  | "held"
  | "behind"
  | "preempted"
  | "node_lost"
  | "unschedulable"
  | "exit_code"
  | "out_of_memory"
  | "image_pull"
  | "dependency_failed"
  | "cancelled"
  | "deadline"
  | "cluster_error";

export interface CuInfo {
  rate: Cu;
  reserved: Cu;
  used: Cu;
}

export interface QueueInfo {
  position: number;
  waiting_on?: string[];
  estimated_start?: Timestamp;
}

export interface Job {
  id: string;
  owner: string;
  /** The owner's profile picture, when they have one. See `User.avatar_url`. */
  owner_avatar_url?: string;
  spec: JobSpec;
  state: JobState;
  /** A stable code; see `JobReason`. Kept as a string so a new code does not break the client. */
  reason?: string;
  message?: string;
  held?: boolean;
  queue?: QueueInfo;
  cu: CuInfo;
  max_runtime: Seconds;
  image?: string;
  attempt: number;
  exit_code?: number;
  nodes?: string[];
  submitted_at: Timestamp;
  admitted_at?: Timestamp;
  started_at?: Timestamp;
  finished_at?: Timestamp;
  url?: string;
}

export interface JobPatch {
  priority?: Priority;
  after?: string[];
  held?: boolean;
}

export interface WorkloadEvent {
  at: Timestamp;
  kind: string;
  message: string;
}

export interface Estimate {
  rate: Cu;
  max_cost: Cu;
  max_runtime: Seconds;
  schedulable: boolean;
  fits_now: boolean;
  estimated_start?: Timestamp;
  queue_ahead: number;
  week: WindowUsage;
  month: WindowUsage;
  within_limits: boolean;
  violations?: Violation[];
  warnings?: string[];
  suggestions?: string[];
}

export interface QueueEntry {
  position: number;
  job: Job;
}

export interface Queue {
  running: Job[];
  waiting: QueueEntry[];
}

// ---------------------------------------------------------------------------- node.rs

export interface LiveUsage {
  cpu: Cpu;
  memory: Memory;
}

export interface NodeInfo {
  os?: string;
  arch?: string;
  kubelet?: string;
  address?: string;
}

export interface Node {
  name: string;
  ready: boolean;
  schedulable: boolean;
  pool: string;
  runtimes: Runtime[];
  capacity: Resources;
  allocatable: Resources;
  reserve: Resources;
  other: Resources;
  allocated: Resources;
  free: Resources;
  capacity_rate: Cu;
  rate: Cu;
  usage?: LiveUsage;
  workloads: number;
  labels?: Record<string, string>;
  info?: NodeInfo;
  first_seen_at: Timestamp;
  last_seen_at: Timestamp;
}

export const DEFAULT_POOL = "default";

/** An admin's changes to Quark's view of a node. `reserve` replaces the node's reserve. */
export interface NodePatch {
  schedulable?: boolean;
  pool?: string;
  reserve?: Resources;
}

// ---------------------------------------------------------------------------- service.rs

export type Access = { mode: "quark"; users?: string[] } | { mode: "password"; secret: string } | { mode: "open" };

export interface Expose {
  public?: boolean;
  hostname?: string;
  access?: Access;
}

export interface HealthCheck {
  path: string;
}

export interface ServiceSpec {
  name: string;
  image: string;
  command?: string[];
  args?: string[];
  env?: Record<string, string>;
  secrets?: SecretRef[];
  port: number;
  replicas?: number;
  resources: Resources;
  persistent?: boolean;
  ttl?: Seconds | string;
  expose?: Expose;
  health?: HealthCheck;
  metrics?: MetricsSpec;
  volumes?: VolumeMount[];
  node?: string;
  pool?: string;
  labels?: Record<string, string>;
  pipeline?: string;
}

export type ServiceState = "deploying" | "running" | "degraded" | "stopped" | "suspended" | "expired" | "failed";

export interface ServiceUrl {
  url: string;
  public: boolean;
}

export interface Service {
  id: string;
  owner: string;
  /** The owner's profile picture, when they have one. See `User.avatar_url`. */
  owner_avatar_url?: string;
  spec: ServiceSpec;
  state: ServiceState;
  reason?: string;
  message?: string;
  ready_replicas: number;
  urls: ServiceUrl[];
  internal_address: string;
  image: string;
  expires_at?: Timestamp;
  cu: CuInfo;
  nodes?: string[];
  created_at: Timestamp;
  updated_at: Timestamp;
  url?: string;
}

// ---------------------------------------------------------------------------- settings.rs

/** Both hosts are empty for a caller who is not signed in. */
export interface RegistryInfo {
  /** The architectures of the nodes the caller's work can run on, like `arm64`; an image needs one of them. */
  architectures?: string[];
  push_host: string;
  pull_host: string;
  insecure: boolean;
}

/** `private_url` is empty without a private gateway address, and for a caller who is not signed in. */
export interface GatewayInfo {
  private_url: string;
  /** Private gateway port range, when configured and signed in. */
  ports?: string;
  public_domains: string[];
}

export interface Features {
  /** The image registry is part of this server. */
  registry: boolean;
  metrics: boolean;
  grafana: boolean;
  public_services: boolean;
  native_runtime: boolean;
  /** The server sends email: invites, password resets, confirmations of a new address. */
  email?: boolean;
}

export interface ServerInfo {
  name: string;
  version: string;
  setup_required: boolean;
  base_url: string;
  registry: RegistryInfo;
  gateway: GatewayInfo;
  features: Features;
}

export interface QueueSettings {
  backfill: boolean;
  preemption: boolean;
}

export interface Defaults {
  job_max_runtime: Seconds;
  job_retries: number;
  service_ttl: Seconds;
  node_reserve: Resources;
  log_retention: Seconds;
}

export interface RolePolicies {
  admin: Policy;
  member: Policy;
  viewer: Policy;
}

export interface Settings {
  cu: CuWeights;
  roles: RolePolicies;
  queue: QueueSettings;
  defaults: Defaults;
}

// ---------------------------------------------------------------------------- platform.rs

export type ChartKind = "timeseries" | "stat" | "gauge" | "bar" | "table";
export const CHART_KINDS: ChartKind[] = ["timeseries", "stat", "gauge", "bar", "table"];

/** One chart of a dashboard. */
export interface Chart {
  title: string;
  /** PromQL. `$job`, `$service` and `$pipeline` are replaced by the dashboard's target. */
  query: string;
  kind?: ChartKind;
  /** A Grafana unit id like `percentunit`, `bytes`, `s` or `short`. */
  unit?: string;
  /** A legend template like `{{worker}}`. */
  legend?: string;
  /** Columns out of 24. Defaults to 12. */
  width?: number;
}

export interface DashboardTarget {
  job?: string;
  service?: string;
  pipeline?: string;
}

export interface DashboardSpec {
  /** Unique among the owner's dashboards. */
  name: string;
  title?: string;
  target?: DashboardTarget;
  charts: Chart[];
}

export interface Dashboard {
  id: string;
  /** `platform` for the built-in ones. */
  owner: string;
  spec: DashboardSpec;
  builtin: boolean;
  url: string;
  /** The embedded Grafana view's path, relative to the base URL. Empty when Grafana is off. */
  embed_path: string;
  created_at: Timestamp;
  updated_at: Timestamp;
}

/** A PromQL query: a range query with `start` and `end`, otherwise an instant one. */
export interface MetricQuery {
  query: string;
  start?: Timestamp;
  end?: Timestamp;
  step?: Seconds;
}

export interface MetricSeries {
  labels: Record<string, string>;
  /** Pairs of Unix seconds and value. */
  points: [number, number][];
}

export interface MetricResult {
  series: MetricSeries[];
}

export type AuditOutcome = "ok" | "denied" | "error";

/** One entry of the audit log. Never carries secret values or request bodies. */
export interface AuditEvent {
  id: number;
  at: Timestamp;
  /** The username, or `system` for what the platform did by itself. */
  actor: string;
  /** The actor's profile picture, while they exist and have one. */
  actor_avatar_url?: string;
  /** The name of the API token used, if one was. */
  token?: string;
  /** The coding agent the request said it came from. Attribution only. */
  agent?: string;
  /** A stable code like `job.submit` or `user.update`. */
  action: string;
  target?: string;
  outcome: AuditOutcome;
  summary: string;
  ip?: string;
}

/** Something changed; the event stream says what to fetch again, not the new state. */
export interface Change {
  /** `job`, `service`, `node`, `queue`, `usage`, `user`, `image`, `dashboard`, `integration`, `settings`. */
  topic: string;
  id?: string | null;
  owner?: string | null;
}

export type Topic = "job" | "service" | "node" | "queue" | "usage" | "user" | "image" | "dashboard" | "integration" | "settings";
