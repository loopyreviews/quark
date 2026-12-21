# Quark API

The server, the `quark` command and the dashboard all speak this API. Field shapes are defined
once, in [`crates/quark-model`](../crates/quark-model/src); this page lists the routes and the
type each one takes and returns. A change to a route or to a model type is a contract change:
update this page, the CLI and the dashboard client in the same change.

## Conventions

- Routes below are relative to `/api/v1` unless they start with another prefix.
- Bodies are JSON. Keys and enum values are `lower_snake_case`. Times are RFC 3339 in UTC.
  Durations are whole seconds on output and accept `"30m"`, `"2h"` or `"1h30m"` on input. CPU and
  memory are quantity strings (`"500m"`, `"8Gi"`). Compute units are numbers.
- Specs refuse unknown fields.
- Lists that can grow return `Page<T>`: `{"items": [...], "next_cursor": "..."}`. Pass
  `?limit=` (default 50, at most 500) and `?cursor=`.
- A path segment `{job}`, `{service}`, `{dashboard}` or `{control}` takes an id (`j-4kz7n2qf8m`) or
  one of the caller's own names. A name resolves to the caller's newest job, or their one live
  service, dashboard or control of that name.

### Signing in

Two kinds of credential:

| Credential | How it is sent | Used by |
|---|---|---|
| Session | Cookie `__Host-quark_session` over HTTPS, `quark_session` over plain HTTP (HttpOnly, SameSite=Lax). Unsafe methods also need `X-Quark-CSRF`, the value of the readable cookie `__Host-quark_csrf` or `quark_csrf`. | Dashboard |
| API token | `Authorization: Bearer qk_...` | CLI, agents, scripts, `docker login` |

Over HTTPS the session's two cookies carry the `__Host-` prefix and `Secure`, and only those
names are read: a cookie that another site under the same domain planted as `quark_session`
signs nobody in. A request is HTTPS when it came through the public gateway from a visitor on
HTTPS, or when `QUARK_BASE_URL` is `https` and the request's `Host` is that address. A request to
any other address of the server, such as a node port, is plain HTTP and uses the plain names.

A token carries scopes: `read`, `write`, `admin` (only useful to an admin), `registry` (push and
pull images, nothing else). A token never grants more than its user's role and policy allow.

Requests may carry `X-Quark-Agent: <name>` to say which coding agent sent them. It is recorded in
the audit log and grants nothing.

### Errors

Every failure answers `{"error": ApiError}` with the HTTP status of its code.

| `code` | HTTP | CLI exit | Meaning |
|---|---|---|---|
| `invalid_request` | 400 | 2 | The request could not be read |
| `validation_failed` | 422 | 2 | The spec is wrong; `violations` lists each field |
| `unschedulable` | 422 | 2 | No node could ever run it as specified |
| `unauthenticated` | 401 | 5 | No valid credential |
| `setup_required` | 409 | 5 | The platform has no admin yet |
| `forbidden` | 403 | 3 | Not theirs to do |
| `policy_denied` | 403 | 3 | Their policy forbids it; `violations` says which rule |
| `not_found` | 404 | 6 | No such thing |
| `conflict` | 409 | 7 | Clashes with the current state |
| `quota_exceeded` | 429 | 8 | It would pass a compute-unit limit or quota |
| `rate_limited` | 429 | 8 | Too many requests; see `Retry-After` |
| `not_configured` | 501 | 10 | This server runs without the part that serves it |
| `unavailable` | 503 | 4 | The cluster or a dependency did not answer |
| `internal` | 500 | 4 | A bug |

`retryable` is true when the same request can succeed later unchanged. `hint` says what to do next.
Every error also carries `request_id`, the value of the response's `X-Request-Id` header (sent
with every response, and taken from the request when it sets one).

Two failures keep the code `invalid_request` but use a more precise status, so proxies and HTTP
libraries understand them: a body over 1 MiB is 413, and a method a route does not take is 405.
A profile picture adds two more: over 512 KiB is 413, and a body that is not a PNG, JPEG or WebP
file is 415 (see [Profile pictures](#profile-pictures)).

The registry, metrics, dashboards, integrations and control pages are parts a server can run
without. Every route of a part that is off answers `not_configured`, where a path nothing would
ever serve answers `not_found`.

### Safe retries

`POST` routes that create something accept an `Idempotency-Key` header (any string up to 128
characters). Sending the same key with the same body again returns the first response instead of
creating a second thing; the same key with a different body is a `conflict`. Keys are kept for 24
hours, per user. A replayed response carries `Idempotent-Replayed: true`. Only successes are kept:
after a failure the same key runs the request again. A request sent while the first is still
running waits for it and replays its answer.

### Dry runs

`POST /jobs`, `POST /services`, `PATCH /services/{service}` and `POST /apply` accept
`?dry_run=true`: everything is validated and estimated, nothing is created or changed, and the
answer is the `Estimate` or `Plan`. For a service that already exists the estimate is of the
service as the patch would leave it, counted against what it already holds.

## Platform

| Route | Auth | Returns | Notes |
|---|---|---|---|
| `GET /healthz` | none | `ok` | Liveness. Not under `/api/v1`. |
| `GET /readyz` | none | `ok` or 503 | The database opens and the cluster answers. Not under `/api/v1`. |
| `GET /info` | none | `ServerInfo` | Version, setup state, address and features for anyone. `features.email` says whether the server sends email, and nothing else about it. The registry's hosts, the gateway's private address and the public domains are filled in only for a signed-in caller, so `features.public_services` is `false` for anyone else. The gateway reports `private_url` (pattern or empty string), optional `ports` (inclusive range such as `31000-31099`, signed in only), and `public_domains` (ready domains the caller may use). |
| `GET /settings` | read | `Settings` | Everyone may read; the weights and limits are not secret |
| `PUT /settings` | admin | `Settings` | Replaces the whole document |
| `GET /events` | read | SSE of `Change` | One `data:` line per change. A comment line opens it at once, so a proxy that holds headers until the first bytes lets them through, and one every 20 s keeps it open. Members only hear about their own things and platform topics. A listener that falls too far behind gets `{"topic":"resync"}`: fetch everything again. The stream ends when the credential stops being valid. `topic` is one of `jobs`, `services`, `pipelines`, `queue`, `nodes`, `users`, `images`, `registry`, `secrets`, `volumes`, `dashboards`, `integrations`, `controls`, `routes`, `settings`. |
| `GET /audit` | read | `Page<AuditEvent>` | Members see their own actions; admins see all. Filters: `actor`, `action`, `target`, `since`, `until` |

## Accounts

| Route | Auth | Body | Returns |
|---|---|---|---|
| `POST /auth/setup` | none | `Setup` | `Me`, and the session cookies. Only while `setup_required`. The setup token is printed in the server's log and stored in the `quark-setup` secret by the chart. |
| `POST /auth/login` | none | `Login` | `Me`, and the session cookies |
| `POST /auth/logout` | session | | 204 |
| `GET /auth/me` | read | | `Me` |
| `POST /auth/password` | session | `ChangePassword` | 204. Ends the user's other sessions. |
| `GET /auth/invites/{token}` | none | | `Invite` |
| `POST /auth/invites/accept` | none | `AcceptInvite` | `Me`, and the session cookies. A link of `kind` `reset` also ends the person's other sessions, cancels a pending change of address and mails "Your password was changed". |
| `POST /auth/password/forgot` | none | `ForgotPassword` | 202, always the same body and timing whatever the account. Mails a reset link (`/reset/{token}`, valid 1 hour) when `login` names an active account with a password and a confirmed address. `not_configured` when email is off. Limited per client (10 per 15 minutes), per typed login and per account (3 per hour). |
| `POST /auth/email` | session | `ChangeEmail` | `EmailChange`. Needs the current password (`validation_failed` on `password` when wrong). With email on: 202 `pending`, and a link (`/confirm-email/{token}`, valid 30 minutes) is mailed to the new address; one pending change per account, a new one replaces it. With email off: 200 `changed`, at once and unconfirmed. `conflict` when another user has the address. 5 requests per hour, whatever their outcome. Not with a token. |
| `DELETE /auth/email` | session | | 204. Cancels the pending change. |
| `POST /auth/email/confirm` | none | `ConfirmEmail` | `ConfirmedEmail`. The token works once; `conflict` when it is expired, used, replaced, or the address was taken meanwhile. The old address is told. |
| `POST /auth/device` | none | `DeviceStart` | `DeviceCode` |
| `POST /auth/device/token` | none | `DevicePoll` | `DeviceGrant`. Poll no faster than `interval`. |
| `GET /auth/device/{user_code}` | session | | `DeviceRequest` |
| `POST /auth/device/approve` | session | `DeviceDecision` | 204 |
| `GET /tokens` | read | | `Page<Token>` |
| `POST /tokens` | session, or a token with `admin` | `CreateToken` | `CreatedToken`. The secret is shown once. |
| `DELETE /tokens/{id}` | write | | 204 |
| `GET /directory` | read | | `[UserRef]`: every active user, for access lists and the queue |
| `GET /users` | admin | | `Page<User>` |
| `POST /users` | admin | `CreateUser` | `CreatedUser`: with no password, an invite link valid for 7 days, and `invite_email`, how emailing it went (`send_email: false` asks for none) |
| `GET /users/{username}` | read | | `User`. Their own, or any for an admin. |
| `PATCH /users/{username}` | write (own profile) or admin | `UpdateUser` | `User`. People can edit their display name. With email on, changing or clearing their own address returns `conflict`. Use `POST /auth/email` to confirm a new address. With email off, an address they set for themselves is unconfirmed. Only admins may edit another account or change roles, status and policy overrides. An address an admin sets for someone else is confirmed immediately. |
| `POST /users/{username}/invite` | admin | | `Invite`: a fresh link, ending earlier ones, with `email`, how emailing it went. `?send_email=false` asks for none. For someone who has a password the link's `kind` is `reset` and its path `/reset/{token}`. |
| `DELETE /users/{username}` | admin | | 204. Refused with `conflict` while they have unfinished jobs or live services, unless `?force=true`, which cancels and removes those first. |
| `GET /users/{username}/avatar` | read | | The picture's bytes. 404 when they have none. |
| `PUT /users/{username}/avatar` | write | the picture's raw bytes | `User`. Their own, or any for an admin. |
| `DELETE /users/{username}/avatar` | write | | 204, with or without a picture to remove. Their own, or any for an admin. |

A user's effective `policy` is their role's policy from `Settings.roles` with their `overrides`
applied. The last admin cannot be demoted, disabled or deleted.

`User.email_confirmed` is true for an address an admin set, or one confirmed by a mailed link.
Reset links go only to a confirmed address. `Me.pending_email` is a change of address waiting for
its link: `{email, expires_at}`.

`Delivery`, how an email went, is tagged by `status`: `sent` (`to`), `failed` (`to`, and `error`,
the mail server's answer in one line), `off` (the server does not send email), `no_address`, or
`skipped` (the request asked for no email). A failed email never fails the request: the link is
in the answer either way.

### Profile pictures

A picture is sent as its raw bytes, not JSON: `PUT` the file as the body with its
`Content-Type`. The server takes the kind from the first bytes alone and ignores the header:

- PNG, JPEG or WebP. Anything else is 415 `invalid_request`, whatever it claims to be.
- At most 512 KiB (`AVATAR_MAX_BYTES`). A larger `Content-Length` is refused with 413 before the
  body is read, and a body without one is cut off at the limit with the same 413.
- Kept as sent: the server never decodes or resizes it. The dashboard crops to a 512 × 512 square
  in the browser and sends WebP (JPEG where WebP cannot be made).
- An empty body is 400.

Every person the API returns carries their picture's URL when they have one, and leaves the field
out when they do not:

| Type | Field |
|---|---|
| `User`, `UserRef`, `UserUsage` | `avatar_url` |
| `Job`, `Service`, `Control`, `Pipeline`, `Repository` | `owner_avatar_url` |
| `AuditEvent` | `actor_avatar_url` |

The URL is relative and versioned, `/api/v1/users/ada/avatar?v=3f9c2a71d04e8b65`: `v` is the
first 16 hex digits of the SHA-256 of the bytes, so a new picture is a new URL. The answer is
`private`. With the current `v` it is also `max-age=31536000, immutable`; without `v`, or with an
old one, it is `no-cache`, so a stale URL never stays cached. Every answer carries
`ETag: "{v}"` (and answers `If-None-Match` with 304), `X-Content-Type-Options: nosniff`,
`Content-Security-Policy: default-src 'none'; sandbox` and
`Cross-Origin-Resource-Policy: same-origin`. Pictures are served only under `/api/v1`, by the
dashboard's own origin, never on a service's hostname.

A picture is deleted with its user. Changing one is audited as `user.avatar_set`, removing one
as `user.avatar_delete`; someone else's refused is an `access.denied`.

## Email

| Route | Auth | Body | Returns |
|---|---|---|---|
| `GET /settings/mail` | admin | | `MailSettings`. Never a secret: `has_secret` says whether one is saved. |
| `PUT /settings/mail` | admin | `SetMailSettings` | `MailSettings`. The secret is sealed under the master key. Leaving it out keeps the one saved for the same provider. `conflict` when the server's environment configures email. |
| `DELETE /settings/mail` | admin | | 204: email off. `conflict` when the environment configures it. |
| `POST /settings/mail/test` | admin | | `MailTest`: a test email to the caller's own address. When it does not send, `unavailable` with the mail server's answer as the message and `retryable: false`. `not_configured` when email is off; `conflict` when the caller has no address. 10 per 10 minutes. |

`MailSettings.source` is `environment` (`QUARK_MAIL_*`; the settings are read-only), `settings`
(saved by an admin) or `off`. `SetMailSettings` is tagged by `provider`:

- `ses`: `from`, `region`, `access_key_id`, `secret_access_key` (optional), `port` (465, or 587
  for STARTTLS).
- `smtp`: `from`, `host`, `port`, `security` (`tls`, `starttls` (default) or `none`), `username`
  (optional), `password` (optional).

`from` may carry a name like `Quark <noreply@example.com>`. Email links use `QUARK_LINK_URL`,
which defaults to `QUARK_BASE_URL`.

## Jobs

| Route | Auth | Body | Returns |
|---|---|---|---|
| `POST /jobs` | write | `JobSpec` | 201 `Job`. With `?dry_run=true`: 200 `Estimate`. |
| `POST /estimate` | read | `JobSpec` | `Estimate` |
| `GET /jobs` | read | | `Page<Job>`, newest first. Filters: `state` (repeatable, or `active` / `finished`), `name`, `pipeline`, `user`, `all=true` (admin, or anyone for the queue view: other people's jobs come back without `spec.env`, `spec.secrets`, `command` and `args`). |
| `GET /jobs/{job}` | read | | `Job` |
| `PATCH /jobs/{job}` | write | `JobPatch` | `Job`. Only while queued. Raising priority is checked against the policy. |
| `POST /jobs/{job}/cancel` | write | | `Job`. Idempotent: cancelling a finished job returns it unchanged. |
| `POST /jobs/{job}/retry` | write | | 201 `Job`: a new job with the same spec. In a pipeline it takes its stage, and what failed waiting for it is submitted again after it (below). |
| `DELETE /jobs/{job}` | write | | 204. Finished jobs only; removes the record and its logs. |
| `GET /jobs/{job}/logs` | read | | `text/plain`, streamed. `worker` (index, default all, each line prefixed `[w0] ` when the job has more than one), `attempt` (default latest), `tail` (lines), `since` (duration), `timestamps=true`, `follow=true` (stays open until the job ends; see below). |
| `GET /jobs/{job}/events` | read | | `[WorkloadEvent]`, oldest first |
| `GET /queue` | read | | `Queue`: what is running and what waits, in the order it will start, with the reason each one waits. `pool` filters. |

A job moves `queued` → `starting` → `running` → `succeeded` | `failed` | `timed_out`, or to
`cancelled` from any unfinished state. `reason` is a stable code and `message` a sentence:

| While | `reason` | Meaning |
|---|---|---|
| queued | `pending` | Not looked at yet |
| queued | `capacity` | No node has room right now |
| queued | `quota` | Starting it would pass the owner's weekly or monthly limit |
| queued | `dependency` | A job in `after` has not finished |
| queued | `concurrency` | The owner is at their limit of running jobs |
| queued | `behind` | Jobs ahead of it in the queue go first |
| queued | `held` | Its owner or an admin put it on hold |
| queued | `preempted` | It was stopped for a more urgent job and waits to run again |
| queued | `node_lost` | Its node went away; it waits to run again |
| failed | `exit_code`, `out_of_memory`, `image_pull`, `unschedulable`, `dependency_failed`, `cluster_error` | |
| timed_out | `deadline` | It ran for `max_runtime` |
| cancelled | `cancelled` | |

The queue orders by priority, then by submission time. With `queue.backfill` on, a smaller job may
start ahead of a larger one that is waiting for room, as long as it cannot delay it.

The workers of a job with `workers` above 1 start together and find each other by name: worker
`i` is `w<i>.<job id>.quark-<owner>.svc.cluster.local` (resolvers that use the pod's DNS search
path also find the short form `w<i>.<job id>`). Each worker gets `QUARK_WORKER_INDEX` and `QUARK_WORKERS`; a
rendezvous on worker 0, port 29500, is the usual arrangement.

A log is read live while its pod exists and from Quark's archive afterwards, so the same request
works before, during and after a run. With `follow=true` the stream:

- waits while the job is queued, and begins when its container starts;
- sends each attempt in turn, a retry's log after the failed attempt's, unless `attempt` names
  one;
- is read on from the next line when the cluster cuts it short (a node that restarts, a
  connection that drops), so no line is lost and none comes twice;
- ends when the job has finished.

`tail` and `since` choose among the lines written before the request. Everything written after
it is sent. A line that starts with `[quark]` is from Quark and not from the job: the archive of
a long log keeps its start and its end and says how much it left out, and a log the cluster
cannot read is said to be unreadable.

## Services

| Route | Auth | Body | Returns |
|---|---|---|---|
| `POST /services` | write | `ServiceSpec` | 201 `Service`. With `?dry_run=true`: 200 `Estimate`. |
| `GET /services` | read | | `Page<Service>`. Filters: `state`, `pipeline`, `user`, `all=true` (admin). |
| `GET /services/{service}` | read | | `Service` |
| `PATCH /services/{service}` | write | `ServicePatch` | `Service`. A new image, resources or environment rolls the replicas. With `?dry_run=true`: 200 `Estimate`. |
| `POST /services/{service}/stop` | write | | `Service`. Replicas go to zero; the hostname answers with a "stopped" page. |
| `POST /services/{service}/start` | write | | `Service` |
| `POST /services/{service}/restart` | write | | `Service` |
| `DELETE /services/{service}` | write | | 204 |
| `GET /services/{service}/logs` | read | | `text/plain`, streamed. `replica`, `tail`, `since`, `timestamps`, `follow` (the replicas it has when asked, through their restarts, until each is removed). |
| `GET /services/{service}/events` | read | | `[WorkloadEvent]` |

A temporary service (the default) has a `ttl` and is removed when it runs out; `extend` in
`ServicePatch` adds time, up to the policy's `max_temporary_ttl` from now. A persistent service
(`persistent: true`) needs the `persistent_services` permission and runs until it is stopped.

A private service or control URL needs a gateway address pattern or a free gateway port.
With neither, `urls` is empty unless published. `expose.public: true` needs the owner's
`public_services` permission and publishes on
`<service>-<owner>.<domain>`, or on `expose.hostname`, under the domain of an integration the
owner may use. Under the domain of a platform integration, a member's `expose.hostname` must
be one label below the domain, where the wildcard record already reaches; the domain itself and
deeper names need records of their own and are an admin's, refused with `hostname_for_admins`
for anyone else. `expose.access` decides who gets in: `quark` (the owner, admins and the
usernames in `users`; with no list, the owner and admins only), `password` (a password kept in
one of the owner's secrets) or `open`. `open` needs the `public_services` permission.

## Pipelines

| Route | Auth | Body | Returns |
|---|---|---|---|
| `POST /apply` | write | `Manifest` | 201 `Applied`. With `?dry_run=true`: 200 `Plan`. All or nothing. A manifest with jobs is refused (409 `conflict`) while jobs of the same pipeline name are unfinished; `?replace=true` first cancels and removes what an earlier apply of the name left unfinished. |
| `GET /pipelines` | read | | `Page<Pipeline>` |
| `GET /pipelines/{name}` | read | | `Pipeline`: its newest work, one job per stage |
| `POST /pipelines/{name}/cancel` | write | | `Pipeline`: cancels its unfinished jobs and stops its services |
| `DELETE /pipelines/{name}` | write | | 204: removes everything it created, the jobs of earlier runs included |

In a manifest, `after`, a dashboard's `target` and a control's `jobs` and `services` may name
things in the same manifest by `name`; the server swaps in the ids it assigns. Its jobs are
submitted in the order the manifest lists them.

A pipeline is its newest work. A job stops being the pipeline's when a newer one takes its
place: the same name is submitted again (`POST /jobs/{job}/retry`, or a control page's start),
or a manifest with jobs is applied to the pipeline's name again. So a pipeline that failed, was
fixed and applied again is `succeeded` once the new jobs are, and a stage the new manifest no
longer has is gone from it. The jobs that were replaced keep their records, logs and usage:
`GET /jobs?pipeline=NAME` lists them all. A manifest without jobs adds its services, dashboards
and controls to the pipeline and leaves its jobs as they are.

A stage that did not succeed takes down the stages that wait for it to: they fail with
`dependency_failed`. When such a stage is run again (a retry, a control page's start), the
pipeline's jobs that failed waiting for it, or still wait for it, are submitted again after it,
and so on down, each waiting for the job that holds the stage before it now. Stopping a stage
and starting it again leaves a pipeline that goes on as it would have. A job that also waits for
another one that did not succeed is left as it is, with an event that says so. Jobs on hold
and cancelled jobs stay as they are. What matters is the run named in `after`. Retrying a
successful run leaves jobs waiting for that run alone, but still brings back jobs that failed
waiting for an earlier run of the same stage.

A dry run returns a `Plan`. A real apply returns `Applied` with that plan under `plan`.
The plan's `jobs` and `services` list `name` and `estimate` in manifest order. Its `dashboards`
and `controls` list `name` and `action` (`create`, or `replace` for an existing page of the
pipeline being replaced). Each planned service and control includes `urls`, an array of
`{url, public}`, empty when there is no address. A dry run reserves no port or hostname.
`missing_secrets` lists missing job, service and password secret names once each, sorted.
Their field paths appear in `violations`. In the applied objects read `jobs[].spec.name` and
`services[].spec.name`.

In a `Plan`, `max_cost` is the most the jobs can cost together, one attempt each. Services are
not in it: `service_rate` is what they hold per hour, and each service's own estimate carries
its `max_cost` over its `ttl`. A plan names the manifest's jobs by their names, also where an
estimate's warning speaks of a job another one waits for.

## Compute

| Route | Auth | Body | Returns |
|---|---|---|---|
| `GET /nodes` | read | | `[Node]` |
| `GET /nodes/{name}` | read | | `Node` |
| `PATCH /nodes/{name}` | admin | `NodePatch` | `Node`: pool, reserve, and whether Quark places new work there |
| `GET /capacity` | read | | `Capacity` |
| `GET /usage` | read | | `UsageSummary` for the caller; `?user=` for an admin |
| `GET /usage/users` | admin | | `[UserUsage]` |
| `GET /usage/nodes` | read | | `[NodeUsage]` |
| `GET /usage/series` | read | | `UsageSeries`. `group` = `user`, `node`, `kind` or `workload`; `from`, `to`, `step` (seconds, at least 3600); `user` (admin; members always get their own). |

A compute unit is one hour of one unit of rate. A workload's rate comes from what it was admitted
with, by `Settings.cu`: by default the larger of its cores × 1, its GiB × 0.5 and its GPUs × 10.
Usage is the rate multiplied by the time its pods ran, never sampled CPU or memory. A job reserves
`rate × max_runtime` against its owner's weekly and monthly windows when it starts and gives back
what it did not use when it ends. Weeks start Monday 00:00 UTC; months are calendar months in UTC.

## Images

Quark serves the OCI distribution protocol at `/v2/` on the main listener. `GET /info`
reports `features.registry` when the module is mounted. For signed-in callers,
`registry.architectures` lists the distinct architectures of ready container nodes in
their allowed pools. The list is omitted when unknown. This lets a registry-only token
check an image before uploading without access to node records.

Use `docker login <push_host>` with a username and a live API token carrying the
`registry` scope as the password, or send the token as a bearer. CLI device sign-in
includes this scope by default. Everyone can pull. Members with `push_images` can
push under their username and admins can push anywhere. Viewers and the derived
node credential can only pull. Published content deletion over OCI also requires
`write`. The owner's `registry_quota` counts each distinct blob once across their
repositories, even when an admin pushes it.

In a job or service, `ada/train:1` resolves locally. A missing tag defaults to
`latest`. Quark keeps the input in `spec.image` and stores the immutable
`<pull_host>/ada/train@sha256:...` in `image`. Retries within the job, new replicas
and service restarts use that digest. To pick up a moved tag, include `image` again
in a service patch. A new submission resolves afresh. Local images must support an
eligible node architecture when known. Images with explicit registry hosts pass
through without inspection or credentials. To pull from Docker Hub, write
`docker.io/pytorch/pytorch:2.4`.

Readers can browse all repositories. Changes require ownership and write access or
administrative access. `ImageTag.in_use` counts unfinished jobs and live services
matching the tag or its current digest, once per workload. Both the submitted tag and
the pinned digest stay protected if a tag moves. Deleting a user with `force=true`
removes their repositories and pending uploads after stopping their work. If another
user's work still needs an image, deletion returns `conflict`.

Retention and collection run at 03:00 UTC, after deletion and on an admin's request.
Deleting a tag does not immediately reclaim space. Untagged manifests observe the
repository's `untagged_after` and at least one hour of grace. Inactive upload sessions
expire after 24 hours. `GET /registry` includes the data volume's `free_bytes` and
the last completed collection report when available.

| Route | Auth | Body | Returns |
|---|---|---|---|
| `GET /images` | read | | `Page<Repository>`. `user` filters. |
| `GET /images/{owner}/{name}` | read | | `Repository` |
| `GET /images/{owner}/{name}/tags` | read | | `[ImageTag]`, newest first |
| `DELETE /images/{owner}/{name}` | write | | 204. Refused while a tag is in use. |
| `DELETE /images/{owner}/{name}/tags/{tag}` | write | | 204. Refused while in use. |
| `PUT /images/{owner}/{name}/retention` | write | `Retention` or `null` | `Repository` |
| `GET /registry` | read | | `RegistryUsage` |
| `POST /registry/gc` | admin | | `GcReport` |

## Secrets and volumes

| Route | Auth | Body | Returns |
|---|---|---|---|
| `GET /secrets` | read | | `[Secret]`. Values are never returned. |
| `PUT /secrets/{name}` | write | `SetSecret` | `Secret` |
| `DELETE /secrets/{name}` | write | | 204. Refused while something unfinished uses it. |
| `GET /volumes` | read | | `[Volume]` |
| `DELETE /volumes/{name}` | write | | 204. Refused while mounted. Deletes the data. |

A volume is created the first time a spec mounts a name that does not exist yet, with that mount's
`size`.

## Dashboards and metrics

| Route | Auth | Body | Returns |
|---|---|---|---|
| `GET /dashboards` | read | | `[Dashboard]`: the caller's and the built-in ones |
| `POST /dashboards` | write | `DashboardSpec` | 201 `Dashboard` |
| `GET /dashboards/{dashboard}` | read | | `Dashboard` |
| `PUT /dashboards/{dashboard}` | write | `DashboardSpec` | `Dashboard` |
| `DELETE /dashboards/{dashboard}` | write | | 204 |
| `POST /metrics/query` | read | `MetricQuery` | `MetricResult` |

Use a dashboard id or name, a job or service id, `pipeline:<name>`, `my-work` or
`platform` (admins only). Built-ins are read-only. A stored dashboard belongs to its
creator. Dashboard writes also require the effective `manage_dashboards` policy.
Manifest dashboards are removed with their pipeline even if their target changes.
A target can refer to a job or service by id or by the owner's name for it, or to a
pipeline by name. A name from the same apply takes precedence. Job and service targets
are stored as ids, so a later job with the same name does not move a chart. A dashboard
that a pipeline's manifest made is the exception, because its target is a stage: when a
newer job takes that stage (a retry, a control page's start), the dashboard's `target.job`
becomes the newer job.

For a chart with `target: {job: train}`, use `loss{quark_id="$job"}`. Service charts
use `quark_id="$service"` and pipelines use `quark_pipeline="$pipeline"`. Direct queries
can supply the same target fields as query parameters, for example
`POST /api/v1/metrics/query?job=train` with `{"query":"loss{quark_id=\"$job\"}"}`.
Omit times for an instant query. For a range, give both `start` and `end` at most
365 days apart. The optional `step` defaults to 30 seconds and must be between one
second and one year. Return at most 11,000 steps including the first point per series
and 16 MiB of data per query. A sample that is not a finite number (`NaN`, `+Inf`,
`-Inf`: a share of nothing is 0/0) is left out, as a gap in its series, and a series
with no samples left is left out of the result.

Every series scraped from or pushed by a workload carries `quark_owner`, `quark_kind`, `quark_id`,
`quark_name` and, when set, `quark_pipeline`. A member's queries are confined to their own series:
the server adds `quark_owner="<them>"` to every selector. Admins query everything.

A workload exposes metrics by setting `metrics.port` in its spec (Quark scrapes
`http://<pod>:<port><path>`), or pushes them: `POST $QUARK_METRICS_URL` with
`Authorization: Bearer $QUARK_METRICS_TOKEN` and a body in the Prometheus text format. Both
variables are set in every workload. A successful push returns 204. Each push accepts
up to 1 MiB and 32 labels per sample, with up to 5,000 live series per workload. Names
and decoded label values are limited to 1,024 bytes each. Bad batches change nothing.
Pushed samples expire after five minutes without a refresh or after a final scrape
when the workload ends. They live in memory and must be pushed again after a restart.
A workload's series therefore end with it: an instant query about a finished job is
empty, and its last values are read with a range or `last_over_time(...)`.

Node CPU and memory series carry `quark_owner`, `quark_kind` and `quark_id`, without
name or pipeline. Use `job="nodes"` to select them. For Quark's ledger metrics use
`job="quark"` and the following series.

| Series | Labels and meaning |
|---|---|
| `quark_cu_consumed_total` | Lifetime counter per `quark_owner`, incremented when each ledger interval closes. |
| `quark_cu_used`, `quark_cu_limit` | Usage including open intervals and configured limits per `quark_owner` and `window` (`week` or `month`). Unlimited windows omit the limit. |
| `quark_owner_cu_rate`, `quark_node_cu_rate` | Admitted units per hour by `quark_owner` or `node`. |
| `quark_workload_cu_used` | Gauge for each running workload across all attempts and replicas. Carries the workload labels above. For example, `quark_workload_cu_used{job="quark",quark_id="$job"}`. |

Grafana is served under `/grafana/` behind Quark's sign-in. `Dashboard.embed_path` is the path to
load in a same-origin frame. It is empty when Grafana is disabled. Grafana's own address options
can follow it, such as `&from=now-1h&to=now&refresh=30s&theme=dark`; a dashboard keeps what it
shows until asked again unless `refresh` is given. Dashboard definitions
are available with either sidecar configured. Grafana synchronization is asynchronous.
Only Quark sessions can open Grafana. Members have Viewer access to their own folder.
Grafana's own pages do not send `X-Quark-CSRF`, so Quark adds it to a request whose `Origin` is
the dashboard's own: the address `QUARK_BASE_URL` names, or the scheme, host and port the
request itself asks for, as behind a node port. A request from any other origin is refused.

## Integrations and controls

| Route | Auth | Body | Returns |
|---|---|---|---|
| `GET /integrations` | read | | `[Integration]`: the platform's and the caller's; an admin sees everyone's |
| `POST /integrations/cloudflare` | write | `CloudflareSetup` | 201 `Integration`. `?scope=platform` needs admin; a user's own needs the `own_integrations` permission. |
| `POST /integrations/domain` | write | `DomainSetup` | 201 `Integration`. The same rule for `scope`. |
| `GET /integrations/{id}` | read | | `Integration` |
| `POST /integrations/{id}/check` | write | | `Integration`, after testing it again |
| `DELETE /integrations/{id}` | write | | 204. Undoes what Quark set up for it. Refused with `conflict` while hostnames are published through it. |
| `GET /controls` | read | | `[Control]`: the caller's; with `?all=true`, everyone's for an admin |
| `POST /controls` | write | `ControlSpec` | 201 `Control` |
| `GET /controls/{control}` | read | | `Control`, by id or name |
| `DELETE /controls/{control}` | write | | 204 |

An integration is a domain services can be published under, and comes in two kinds. With
`cloudflare`, Quark holds an API token for a Cloudflare zone and keeps a tunnel, its routes and its
DNS records itself. With `domain`, the route was made outside Quark: every name under the domain
already reaches the public gateway, through a tunnel somebody else keeps or through any proxy, and
Quark only hands out hostnames under it. Given that tunnel's token (`tunnel_token`), Quark also
runs the tunnel's connector. API and tunnel tokens are stored encrypted and never returned,
logged or put in an error.

An integration is the platform's, for everyone to publish under, or one account's own. An
account may have three of its own; another is refused with `quota_exceeded`. The domain of an
account's own integration may not contain one of Quark's own addresses, which only a platform
integration may carry: that is refused with `domain_reserved` on `domain`. The connector of an
account's own integration runs in that account's namespace, and is stopped, with `status`
`error`, while the account is disabled.

Making a `cloudflare` integration first asks Cloudflare what the token may do. A token that is
missing a permission is refused with `validation_failed`, one violation for each thing it lacks,
saying where in the Cloudflare dashboard to add it. Quark then finds the zone, makes the tunnel
`quark-<name>` (or adopts it, if one of that name is already in the account), starts its
connector and publishes the hostnames. If something fails once the tunnel exists, the integration
is kept with `status` `error` and a `message`, and `check` tries again.

Hostnames are published with one wildcard record for the domain, explicit records only where the
wildcard does not reach, and a catch-all rule that answers 404 for names Quark does not know. On
a tunnel Quark adopted, the rules somebody else made stay and go on deciding for their own
hostnames, as does the tunnel's own catch-all; only a rule for a hostname Quark now publishes is
replaced. The publishing runs again whenever a route changes and every few minutes, and backs
off when Cloudflare limits the rate. `hostnames` counts what is published through the
integration; Quark's own address is not counted.

A hostname that cannot be published, because a DNS record Quark did not make is in the way or
the name lies outside the zone, is that name's trouble alone. The integration stays `ready`,
with a note in its `message`, and the service says why in its own `message`.

`check` tests the token, the zone, the tunnel and its live connections of a `cloudflare`
integration. For both kinds it then sends a probe: a request for a random name under the domain,
to `/_quark/probe` with a nonce, which only this Quark's public gateway can answer correctly. Any
other answer, or an error status, sets `error` with what answered. A probe that could not be sent
at all (no DNS answer yet, no route out) leaves `ready` and says so in `message`. The probe
follows no redirects, gives up after a few seconds, reads no more than a few kilobytes of the
answer, and never sends to private, loopback, link-local or other addresses that are not on the
public internet. A `cloudflare` integration is also probed after each publishing pass that
changed something. An integration whose last probe did not reach this Quark is probed again on
its own: every few seconds for a minute after the server starts or a connector comes up, then
every two minutes. One that was checked too early turns `ready` without anyone asking. While its
connector is starting an integration is `pending`, whatever a probe found.

A domain may not overlap the domain of another integration: the same domain, one under another,
or one containing another is refused with `validation_failed` on `domain`. Deleting a
`cloudflare` integration removes its connector and, if Quark made the tunnel, the tunnel and its
records; for an adopted tunnel only the records Quark made and the rules pointing at the gateway
go. Deleting a `domain` integration removes its connector if Quark runs one.

When `QUARK_BASE_URL`'s host falls under the domain of a platform integration, whatever its
status, the public gateway also answers that host and hands the request to the API untouched:
streams, uploads and WebSockets work as on the main listener. No service or control can take
Quark's own host.

A control is a small page, served by the gateway on its own hostname (`<name>-<owner>`, as a
service's), with buttons that start, stop or restart chosen jobs and services and show their
state and recent logs. Its targets are checked when it is made: each must be a job or a live
service of its owner, or anyone's when the owner is an admin. `actions` defaults to every action
that applies. It is always behind `quark` or `password` access; `open` is refused. A button acts
as the control's owner, and the audit log names the control and who pressed it. With `ttl` the
control is removed when it runs out. Controls can be part of a manifest, under `controls`, where
names of the manifest's jobs and services resolve to the ids being made, and deleting the
pipeline removes them.

A control looks after what its jobs are doing now. Start on a job that is over submits it again
as a new job, and from then on the control's `jobs` hold the new job's id where the old one
stood, so the page that started a run shows it and can stop it. The same happens when the job is
run again from anywhere else: `POST /jobs/{job}/retry`, or a newer job taking its stage of a
pipeline. The job that was replaced keeps its record and its logs.

## Routes that are not for people

| Route | Auth | What |
|---|---|---|
| `GET /metrics` | metrics token | Quark's own metrics: queue depth, running workloads, compute units per user and node |
| `GET /internal/prometheus/sd` | metrics token | Scrape targets, in Prometheus `http_sd` format |
| `POST /internal/metrics/push` | a workload's metrics token | Pushed metrics, labelled by the token's workload |
| `GET /internal/metrics/pushed` | metrics token | The last pushed values for Prometheus with `honor_labels` |
| `/internal/prom/*` | Grafana's datasource secret | The Prometheus query API, confined to the Grafana user's own series |
| `/grafana/*` | session | Grafana, embedded |
| `/v2/*` | registry | The OCI registry |

The gateway listens on its own port and routes by `Host`. Paths under `/_quark/` on any gateway
hostname belong to Quark (sign-in, sign-out, the expired and stopped pages); everything else goes
to the service.

There are two gateway listeners. The private one (`QUARK_GATEWAY_LISTEN`) answers every hostname
it knows; the public one (`QUARK_PUBLIC_GATEWAY_LISTEN`) is what tunnel connectors talk to, and
answers only published hostnames and, when a platform integration covers it, Quark's own. The
public gateway believes `CF-Connecting-IP`, `X-Forwarded-For` and `X-Forwarded-Proto` only from
`QUARK_TRUSTED_PROXIES` and from Quark's connector pods: the connector of a platform integration
for every hostname, the connector of an account's own integration only for hostnames under that
integration's domain, and never for Quark's own. From anyone else they are dropped. A request a
trusted peer says arrived over plain HTTP is sent to `https` with 308 for `GET` and `HEAD`, and
refused for anything else. A service receives the visitor first in `X-Forwarded-For`, never
Quark's cookies (`quark_*`, `__Host-quark_*`, `__Secure-quark_*`) or the `Authorization` the
gateway consumed, and cannot set Quark's cookies in its answers.

A `password` route takes the password from Quark's sign-in page or from `Authorization: Basic`
with any user name. A request that is not a page being opened is answered 401 with a Basic
challenge, except on a port of `QUARK_GATEWAY_PORTS`: a browser goes on sending what it answered
a challenge with to the same host and port, and would hand the password to whatever holds the
port next.
