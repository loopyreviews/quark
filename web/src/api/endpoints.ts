// One typed function per route the dashboard uses, named after docs/api.md. Pages call these,
// never `fetch`, so a route change is a change in one place.
import { api, newIdempotencyKey, type RequestOptions } from "./client.ts";
import type {
  AcceptInvite,
  AuditEvent,
  ChangeEmail,
  ConfirmedEmail,
  ConfirmEmail,
  CreatedUser,
  CreateUser,
  EmailChange,
  ForgotPassword,
  MailSettings,
  MailTest,
  SetMailSettings,
  Dashboard,
  DashboardSpec,
  DashboardTarget,
  MetricQuery,
  MetricResult,
  NodePatch,
  NodeUsage,
  UpdateUser,
  User,
  UserUsage,
  Capacity,
  ChangePassword,
  CreatedToken,
  CreateToken,
  DeviceDecision,
  DeviceRequest,
  Estimate,
  Invite,
  Job,
  JobPatch,
  JobSpec,
  JobState,
  Login,
  Me,
  Node,
  Page,
  Queue,
  ServerInfo,
  Service,
  Settings,
  Setup,
  Token,
  UsageGroup,
  UsageSeries,
  UsageSummary,
  UserRef,
  WorkloadEvent,
} from "./types.ts";

type Signal = { signal?: AbortSignal };

const enc = encodeURIComponent;

// ------------------------------------------------------------------------------ Platform

export const getInfo = (o: Signal = {}) => api<ServerInfo>("/info", o);
export const getSettings = (o: Signal = {}) => api<Settings>("/settings", o);
export const putSettings = (body: Settings) => api<Settings>("/settings", { method: "PUT", body });

export const getMailSettings = (o: Signal = {}) => api<MailSettings>("/settings/mail", o);
export const putMailSettings = (body: SetMailSettings) => api<MailSettings>("/settings/mail", { method: "PUT", body });
export const deleteMailSettings = () => api<null>("/settings/mail", { method: "DELETE" });
export const testMail = () => api<MailTest>("/settings/mail/test", { method: "POST" });

export interface AuditFilter {
  actor?: string;
  action?: string;
  target?: string;
  since?: string;
  until?: string;
  limit?: number;
  cursor?: string;
}

export const listAudit = (f: AuditFilter = {}, o: Signal = {}) => api<Page<AuditEvent>>("/audit", { ...o, query: { ...f } });

// ------------------------------------------------------------------------------ Accounts

export const getMe = (o: Signal = {}) => api<Me>("/auth/me", o);
export const login = (body: Login) => api<Me>("/auth/login", { method: "POST", body });
export const logout = () => api<null>("/auth/logout", { method: "POST" });
export const setup = (body: Setup) => api<Me>("/auth/setup", { method: "POST", body });
export const changePassword = (body: ChangePassword) => api<null>("/auth/password", { method: "POST", body });
export const getInvite = (token: string, o: Signal = {}) => api<Invite>(`/auth/invites/${enc(token)}`, o);
export const acceptInvite = (body: AcceptInvite) => api<Me>("/auth/invites/accept", { method: "POST", body });
export const forgotPassword = (body: ForgotPassword) => api<null>("/auth/password/forgot", { method: "POST", body });
export const changeEmail = (body: ChangeEmail) => api<EmailChange>("/auth/email", { method: "POST", body });
export const cancelEmailChange = () => api<null>("/auth/email", { method: "DELETE" });
export const confirmEmail = (body: ConfirmEmail) => api<ConfirmedEmail>("/auth/email/confirm", { method: "POST", body });
export const getDeviceRequest = (userCode: string, o: Signal = {}) => api<DeviceRequest>(`/auth/device/${enc(userCode)}`, o);
export const decideDevice = (body: DeviceDecision) => api<null>("/auth/device/approve", { method: "POST", body });

export const listTokens = (o: Signal = {}) => api<Page<Token>>("/tokens", o);
export const createToken = (body: CreateToken, idempotencyKey = newIdempotencyKey()) =>
  api<CreatedToken>("/tokens", { method: "POST", body, idempotencyKey });
export const revokeToken = (id: string) => api<null>(`/tokens/${enc(id)}`, { method: "DELETE" });

export const getDirectory = (o: Signal = {}) => api<UserRef[]>("/directory", o);

export const listUsers = (q: { limit?: number; cursor?: string } = {}, o: Signal = {}) => api<Page<User>>("/users", { ...o, query: q });
export const getUser = (username: string, o: Signal = {}) => api<User>(`/users/${enc(username)}`, o);
export const createUser = (body: CreateUser, idempotencyKey = newIdempotencyKey()) => api<CreatedUser>("/users", { method: "POST", body, idempotencyKey });
export const updateUser = (username: string, body: UpdateUser) => api<User>(`/users/${enc(username)}`, { method: "PATCH", body });
export const inviteUser = (username: string, sendEmail = true) =>
  api<Invite>(`/users/${enc(username)}/invite`, { method: "POST", query: { send_email: sendEmail ? undefined : "false" } });
/** Sets a profile picture from the bytes of a PNG, JPEG or WebP. Answers with the user. */
export const setAvatar = (username: string, picture: Blob) => api<User>(`/users/${enc(username)}/avatar`, { method: "PUT", raw: picture });
export const removeAvatar = (username: string) => api<null>(`/users/${enc(username)}/avatar`, { method: "DELETE" });
export const deleteUser = (username: string, force = false) => api<null>(`/users/${enc(username)}`, { method: "DELETE", query: { force } });

// ------------------------------------------------------------------------------ Jobs

export interface JobFilter {
  /** Specific states, or `active` / `finished`. */
  state?: (JobState | "active" | "finished")[];
  name?: string;
  pipeline?: string;
  user?: string;
  all?: boolean;
  limit?: number;
  cursor?: string;
}

export const listJobs = (f: JobFilter = {}, o: Signal = {}) =>
  api<Page<Job>>("/jobs", { ...o, query: { state: f.state, name: f.name, pipeline: f.pipeline, user: f.user, all: f.all, limit: f.limit, cursor: f.cursor } });
export const getJob = (id: string, o: Signal = {}) => api<Job>(`/jobs/${enc(id)}`, o);
export const submitJob = (spec: JobSpec, idempotencyKey: string) => api<Job>("/jobs", { method: "POST", body: spec, idempotencyKey });
export const estimateJob = (spec: JobSpec, o: Signal = {}) => api<Estimate>("/estimate", { ...o, method: "POST", body: spec });
export const patchJob = (id: string, body: JobPatch) => api<Job>(`/jobs/${enc(id)}`, { method: "PATCH", body });
export const cancelJob = (id: string) => api<Job>(`/jobs/${enc(id)}/cancel`, { method: "POST" });
export const retryJob = (id: string) => api<Job>(`/jobs/${enc(id)}/retry`, { method: "POST", idempotencyKey: newIdempotencyKey() });
export const deleteJob = (id: string) => api<null>(`/jobs/${enc(id)}`, { method: "DELETE" });
export const getJobEvents = (id: string, o: Signal = {}) => api<WorkloadEvent[]>(`/jobs/${enc(id)}/events`, o);

export interface LogQuery {
  worker?: number;
  attempt?: number;
  tail?: number;
  timestamps?: boolean;
  follow?: boolean;
}

/** The path and query of a job's log stream, for `streamLines`. */
export function jobLogsRequest(id: string, q: LogQuery): { path: string; query: RequestOptions["query"] } {
  return { path: `/jobs/${enc(id)}/logs`, query: { worker: q.worker, attempt: q.attempt, tail: q.tail, timestamps: q.timestamps, follow: q.follow } };
}

export const getQueue = (pool: string | null = null, o: Signal = {}) => api<Queue>("/queue", { ...o, query: { pool } });

// ------------------------------------------------------------------------------ Services

export const listServices = (o: Signal & { all?: boolean } = {}) => api<Page<Service>>("/services", { signal: o.signal, query: { all: o.all } });

// ------------------------------------------------------------------------------ Compute

export const listNodes = (o: Signal = {}) => api<Node[]>("/nodes", o);
export const getCapacity = (o: Signal = {}) => api<Capacity>("/capacity", o);
export const getUsage = (o: Signal & { user?: string } = {}) => api<UsageSummary>("/usage", { signal: o.signal, query: { user: o.user } });
export const getUsageSeries = (q: { group?: UsageGroup; from?: string; to?: string; step?: number; user?: string }, o: Signal = {}) =>
  api<UsageSeries>("/usage/series", { ...o, query: q });
export const getNode = (name: string, o: Signal = {}) => api<Node>(`/nodes/${enc(name)}`, o);
export const patchNode = (name: string, body: NodePatch) => api<Node>(`/nodes/${enc(name)}`, { method: "PATCH", body });
export const listUserUsage = (o: Signal = {}) => api<UserUsage[]>("/usage/users", o);
export const listNodeUsage = (o: Signal = {}) => api<NodeUsage[]>("/usage/nodes", o);

// ------------------------------------------------------------------------------ Dashboards and metrics

export const listDashboards = (o: Signal = {}) => api<Dashboard[]>("/dashboards", o);
export const getDashboard = (id: string, o: Signal = {}) => api<Dashboard>(`/dashboards/${enc(id)}`, o);
export const createDashboard = (body: DashboardSpec, idempotencyKey = newIdempotencyKey()) => api<Dashboard>("/dashboards", { method: "POST", body, idempotencyKey });
export const putDashboard = (id: string, body: DashboardSpec) => api<Dashboard>(`/dashboards/${enc(id)}`, { method: "PUT", body });
export const deleteDashboard = (id: string) => api<null>(`/dashboards/${enc(id)}`, { method: "DELETE" });
/** `target` fills `$job`, `$service` and `$pipeline` in the query on the server. */
export const queryMetrics = (body: MetricQuery, target: DashboardTarget = {}, o: Signal = {}) =>
  api<MetricResult>("/metrics/query", { ...o, method: "POST", body, query: { job: target.job, service: target.service, pipeline: target.pipeline } });
