-- Quark's schema.
--
-- Times are integers: milliseconds since the Unix epoch, UTC. Booleans are 0 or 1. Columns that
-- hold a wire type hold its JSON, named for the type in a comment. Durations are whole seconds.
--
-- A user's own records cascade when the user is deleted: the server refuses (or first stops) a
-- deletion while work is unfinished, so what cascades is history. The ledger and the audit log
-- keep usernames and ids rather than foreign keys, so they outlive the account.

-- People ----------------------------------------------------------------------------------------

CREATE TABLE users (
    id            TEXT PRIMARY KEY,              -- u-...
    username      TEXT NOT NULL UNIQUE,
    email         TEXT UNIQUE COLLATE NOCASE,
    display_name  TEXT NOT NULL,
    role          TEXT NOT NULL,                 -- admin | member | viewer
    status        TEXT NOT NULL DEFAULT 'active',-- active | disabled
    password_hash TEXT,                          -- argon2id, PHC string; NULL until an invite is accepted
    overrides     TEXT NOT NULL DEFAULT '{}',    -- PolicyPatch
    created_at    INTEGER NOT NULL,
    updated_at    INTEGER NOT NULL,
    last_seen_at  INTEGER
) STRICT;

CREATE TABLE sessions (
    hash         TEXT PRIMARY KEY,               -- sha256 of the cookie value, hex
    user_id      TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    csrf         TEXT NOT NULL,
    created_at   INTEGER NOT NULL,
    expires_at   INTEGER NOT NULL,
    last_seen_at INTEGER NOT NULL,
    ip           TEXT,
    user_agent   TEXT
) STRICT;
CREATE INDEX sessions_user ON sessions(user_id);
CREATE INDEX sessions_expiry ON sessions(expires_at);

CREATE TABLE api_tokens (
    id           TEXT PRIMARY KEY,               -- t-...
    user_id      TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    name         TEXT NOT NULL,
    hash         TEXT NOT NULL UNIQUE,           -- sha256 of the secret, hex
    prefix       TEXT NOT NULL,                  -- its first characters, for display
    scopes       TEXT NOT NULL,                  -- [Scope]
    created_at   INTEGER NOT NULL,
    expires_at   INTEGER,
    last_used_at INTEGER,
    UNIQUE (user_id, name)
) STRICT;

CREATE TABLE invites (
    id          TEXT PRIMARY KEY,                -- inv-...
    user_id     TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    hash        TEXT NOT NULL UNIQUE,            -- sha256 of the invite token, hex
    created_by  TEXT NOT NULL,                   -- username
    created_at  INTEGER NOT NULL,
    expires_at  INTEGER NOT NULL,
    accepted_at INTEGER
) STRICT;
CREATE INDEX invites_user ON invites(user_id);

-- Sign-in from the command line: the CLI holds the device code, a person confirms the user code.
CREATE TABLE device_codes (
    hash        TEXT PRIMARY KEY,                -- sha256 of the device code, hex
    user_code   TEXT NOT NULL UNIQUE,
    client_name TEXT NOT NULL,
    scopes      TEXT NOT NULL,                   -- [Scope]
    status      TEXT NOT NULL DEFAULT 'pending', -- pending | approved | denied | used
    user_id     TEXT REFERENCES users(id) ON DELETE CASCADE, -- who approved or denied it
    created_at  INTEGER NOT NULL,
    expires_at  INTEGER NOT NULL,
    decided_at  INTEGER,
    polled_at   INTEGER                          -- the last poll, to refuse clients that poll too fast
) STRICT;
CREATE INDEX device_codes_expiry ON device_codes(expires_at);

-- Platform --------------------------------------------------------------------------------------

-- Documents people edit: 'platform' holds Settings.
CREATE TABLE settings (
    key        TEXT PRIMARY KEY,
    value      TEXT NOT NULL,
    updated_at INTEGER NOT NULL
) STRICT;

-- State the server keeps for itself: the setup token's hash, key checks, schedules.
CREATE TABLE kv (
    key        TEXT PRIMARY KEY,
    value      TEXT NOT NULL,
    updated_at INTEGER NOT NULL
) STRICT;

CREATE TABLE audit_log (
    id      INTEGER PRIMARY KEY AUTOINCREMENT,
    at      INTEGER NOT NULL,
    actor   TEXT NOT NULL,                       -- username, or 'system'
    token   TEXT,
    agent   TEXT,
    action  TEXT NOT NULL,
    target  TEXT,
    outcome TEXT NOT NULL,                       -- ok | denied | error
    summary TEXT NOT NULL,
    ip      TEXT
) STRICT;
CREATE INDEX audit_actor ON audit_log(actor, id DESC);
CREATE INDEX audit_target ON audit_log(target, id DESC);
CREATE INDEX audit_action ON audit_log(action, id DESC);
CREATE INDEX audit_at ON audit_log(at);

-- A key is claimed before the request runs (status NULL) and completed with the response, so a
-- second request with the same key waits for the first instead of creating a second thing.
CREATE TABLE idempotency_keys (
    user_id      TEXT NOT NULL,
    key          TEXT NOT NULL,
    request_hash TEXT NOT NULL,                  -- sha256 of method, path, query and body, hex
    status       INTEGER,                        -- the response's HTTP status; NULL while in flight
    response     BLOB,                           -- the response, sealed by the server: it can hold a secret shown once
    created_at   INTEGER NOT NULL,
    PRIMARY KEY (user_id, key)
) STRICT;
CREATE INDEX idempotency_age ON idempotency_keys(created_at);

-- Compute ---------------------------------------------------------------------------------------

CREATE TABLE nodes (
    name          TEXT PRIMARY KEY,
    pool          TEXT NOT NULL DEFAULT 'default',
    schedulable   INTEGER NOT NULL DEFAULT 1,    -- Quark's own switch, apart from the cluster's cordon
    reserve       TEXT,                          -- Resources; NULL uses Settings.defaults.node_reserve
    ready         INTEGER NOT NULL DEFAULT 0,
    cordoned      INTEGER NOT NULL DEFAULT 0,    -- the cluster says not to schedule here
    capacity      TEXT NOT NULL,                 -- Resources
    allocatable   TEXT NOT NULL,                 -- Resources
    other         TEXT NOT NULL,                 -- Resources requested by pods Quark does not manage
    runtimes      TEXT NOT NULL DEFAULT '[]',    -- [Runtime]
    labels        TEXT NOT NULL DEFAULT '{}',
    info          TEXT NOT NULL DEFAULT '{}',    -- NodeInfo
    first_seen_at INTEGER NOT NULL,
    last_seen_at  INTEGER NOT NULL,
    gone_at       INTEGER                        -- it left the cluster
) STRICT;

CREATE TABLE jobs (
    id            TEXT PRIMARY KEY,              -- j-...
    user_id       TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    name          TEXT NOT NULL,
    pipeline      TEXT,
    spec          TEXT NOT NULL,                 -- JobSpec, with defaults filled in
    state         TEXT NOT NULL,                 -- JobState
    reason        TEXT NOT NULL DEFAULT 'pending',
    message       TEXT NOT NULL DEFAULT '',
    held          INTEGER NOT NULL DEFAULT 0,
    priority      INTEGER NOT NULL,              -- Priority::rank, so the queue sorts in SQL
    resources     TEXT NOT NULL,                 -- Resources of all workers together
    cu_rate       REAL NOT NULL,                 -- units per hour while it runs
    cu_used       REAL NOT NULL DEFAULT 0,       -- settled when an attempt ends; live usage is in the ledger
    max_runtime   INTEGER NOT NULL,
    image         TEXT NOT NULL DEFAULT '',      -- the reference the cluster pulls
    attempt       INTEGER NOT NULL DEFAULT 0,
    retries_left  INTEGER NOT NULL DEFAULT 0,
    infra_retries INTEGER NOT NULL DEFAULT 0,    -- attempts lost to nodes, which do not spend retries
    exit_code     INTEGER,
    placement     TEXT NOT NULL DEFAULT '[]',    -- node of each worker of the current attempt, by index
    submitted_at  INTEGER NOT NULL,
    admitted_at   INTEGER,
    started_at    INTEGER,
    finished_at   INTEGER,
    deadline_at   INTEGER,
    cancel        INTEGER NOT NULL DEFAULT 0     -- cancellation was asked for and is in progress
) STRICT;
CREATE INDEX jobs_user ON jobs(user_id, submitted_at DESC);
CREATE INDEX jobs_queue ON jobs(state, priority DESC, submitted_at);
CREATE INDEX jobs_name ON jobs(user_id, name, submitted_at DESC);
CREATE INDEX jobs_pipeline ON jobs(user_id, pipeline) WHERE pipeline IS NOT NULL;

CREATE TABLE job_deps (
    job_id   TEXT NOT NULL REFERENCES jobs(id) ON DELETE CASCADE,
    after_id TEXT NOT NULL,
    PRIMARY KEY (job_id, after_id)
) STRICT;
CREATE INDEX job_deps_after ON job_deps(after_id);

CREATE TABLE services (
    id             TEXT PRIMARY KEY,             -- s-...
    user_id        TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    name           TEXT NOT NULL,
    pipeline       TEXT,
    spec           TEXT NOT NULL,                -- ServiceSpec
    state          TEXT NOT NULL,                -- ServiceState
    reason         TEXT NOT NULL DEFAULT '',
    message        TEXT NOT NULL DEFAULT '',
    desired        TEXT NOT NULL DEFAULT 'running', -- running | stopped
    generation     INTEGER NOT NULL DEFAULT 1,   -- goes up with every change that rolls the replicas
    ready_replicas INTEGER NOT NULL DEFAULT 0,
    resources      TEXT NOT NULL,                -- Resources of all replicas together
    cu_rate        REAL NOT NULL,
    image          TEXT NOT NULL DEFAULT '',
    created_at     INTEGER NOT NULL,
    updated_at     INTEGER NOT NULL,
    started_at     INTEGER,
    stopped_at     INTEGER,
    expires_at     INTEGER,                      -- NULL for a persistent service
    deleted_at     INTEGER
) STRICT;
CREATE UNIQUE INDEX services_live_name ON services(user_id, name) WHERE deleted_at IS NULL;
CREATE INDEX services_expiry ON services(expires_at) WHERE expires_at IS NOT NULL AND deleted_at IS NULL;

-- The timeline of a job or a service.
CREATE TABLE workload_events (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    workload_id TEXT NOT NULL,
    at          INTEGER NOT NULL,
    kind        TEXT NOT NULL,
    message     TEXT NOT NULL
) STRICT;
CREATE INDEX workload_events_of ON workload_events(workload_id, id);

-- The ledger: one row per run of a pod. Usage in a window is the sum of rate times overlap.
CREATE TABLE usage_intervals (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    pod_uid      TEXT NOT NULL UNIQUE,
    user_id      TEXT NOT NULL,
    kind         TEXT NOT NULL,                  -- job | service
    workload_id  TEXT NOT NULL,
    node         TEXT NOT NULL,
    resources    TEXT NOT NULL,                  -- Resources the pod was admitted with
    cu_rate      REAL NOT NULL,                  -- fixed at admission
    started_at   INTEGER NOT NULL,
    ended_at     INTEGER,                        -- NULL while it runs
    last_seen_at INTEGER NOT NULL                -- closes the interval if the server was away when the pod ended
) STRICT;
CREATE INDEX usage_user ON usage_intervals(user_id, started_at);
CREATE INDEX usage_node ON usage_intervals(node, started_at);
CREATE INDEX usage_workload ON usage_intervals(workload_id);
CREATE INDEX usage_open ON usage_intervals(workload_id) WHERE ended_at IS NULL;

-- Things workloads use ----------------------------------------------------------------------------

CREATE TABLE secrets (
    user_id    TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    name       TEXT NOT NULL,
    value_enc  BLOB NOT NULL,                    -- nonce, then ciphertext
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (user_id, name)
) STRICT;

CREATE TABLE volumes (
    id         TEXT PRIMARY KEY,                 -- v-...
    user_id    TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    name       TEXT NOT NULL,
    size_mib   INTEGER NOT NULL,
    node       TEXT,                             -- where its data lives, once bound
    created_at INTEGER NOT NULL,
    UNIQUE (user_id, name)
) STRICT;

-- Exposure ----------------------------------------------------------------------------------------

CREATE TABLE integrations (
    id         TEXT PRIMARY KEY,                 -- int-...
    kind       TEXT NOT NULL,                    -- cloudflare
    scope      TEXT NOT NULL,                    -- platform | user
    user_id    TEXT REFERENCES users(id) ON DELETE CASCADE,
    name       TEXT NOT NULL,
    config     TEXT NOT NULL,                    -- account, zone, domain, tunnel id: nothing secret
    secret_enc BLOB NOT NULL,                    -- the API token and the tunnel's token
    status     TEXT NOT NULL,                    -- IntegrationStatus
    message    TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
) STRICT;
CREATE UNIQUE INDEX integrations_name ON integrations(coalesce(user_id, ''), name);

-- Hostnames the gateway answers.
CREATE TABLE routes (
    hostname       TEXT PRIMARY KEY,             -- lower case
    kind           TEXT NOT NULL,                -- service | control
    target_id      TEXT NOT NULL,
    user_id        TEXT NOT NULL,
    public         INTEGER NOT NULL DEFAULT 0,
    integration_id TEXT REFERENCES integrations(id),
    dns_record_id  TEXT,                         -- at the DNS provider, once created
    created_at     INTEGER NOT NULL
) STRICT;
CREATE INDEX routes_target ON routes(target_id);

CREATE TABLE controls (
    id         TEXT PRIMARY KEY,                 -- c-...
    user_id    TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    name       TEXT NOT NULL,
    spec       TEXT NOT NULL,                    -- ControlSpec, with names swapped for ids
    expires_at INTEGER,
    created_at INTEGER NOT NULL,
    UNIQUE (user_id, name)
) STRICT;

CREATE TABLE dashboards (
    id          TEXT PRIMARY KEY,                -- d-...
    user_id     TEXT REFERENCES users(id) ON DELETE CASCADE, -- NULL for the built-in ones
    name        TEXT NOT NULL,
    spec        TEXT NOT NULL,                   -- DashboardSpec
    builtin     INTEGER NOT NULL DEFAULT 0,
    grafana_uid TEXT,
    created_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL
) STRICT;
CREATE UNIQUE INDEX dashboards_name ON dashboards(coalesce(user_id, ''), name);
