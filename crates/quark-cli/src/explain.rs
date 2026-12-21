//! Reference text built into the command: `quark explain <topic>`.
//!
//! The topics answer what an agent or a person would otherwise look up: spec fields, what a
//! queue reason means and what to do about it, exit codes, environment variables. They are
//! plain text so they read the same on a terminal and in an agent's context.

/// One topic: its name, aliases, a one-line summary and the text.
pub struct Topic {
    pub name: &'static str,
    pub aliases: &'static [&'static str],
    pub summary: &'static str,
    pub body: &'static str,
}

/// Every topic, in the order `quark explain` lists them.
pub const TOPICS: &[Topic] = &[
    Topic {
        name: "job-spec",
        aliases: &["job", "jobs", "spec"],
        summary: "Every field of a job spec, and the flag that sets it.",
        body: JOB_SPEC,
    },
    Topic {
        name: "service-spec",
        aliases: &["service", "services", "access", "expose"],
        summary: "Every field of a service spec, access modes and lifetimes.",
        body: SERVICE_SPEC,
    },
    Topic {
        name: "manifest",
        aliases: &["apply", "pipeline", "pipelines"],
        summary: "Manifests for quark apply: pipelines of jobs, services, dashboards and controls.",
        body: MANIFEST,
    },
    Topic {
        name: "compute-units",
        aliases: &["cu", "estimate", "units", "quota"],
        summary: "How compute units are charged and reserved, and how to read an estimate.",
        body: COMPUTE_UNITS,
    },
    Topic {
        name: "queue",
        aliases: &["reasons", "queue-reasons", "states"],
        summary: "Job states, why a job waits or failed, and what to do about each reason.",
        body: QUEUE,
    },
    Topic {
        name: "exit-codes",
        aliases: &["exit", "errors"],
        summary: "Exit codes, the error document on stderr, and which errors to retry.",
        body: EXIT_CODES,
    },
    Topic {
        name: "environment",
        aliases: &["env", "config", "profiles", "profile", "contexts"],
        summary: "Environment variables, profiles and the configuration file.",
        body: ENVIRONMENT,
    },
    Topic {
        name: "output",
        aliases: &["json", "format", "agents"],
        summary: "Output formats, JSON for programs, waiting, retries and idempotency.",
        body: OUTPUT,
    },
    Topic {
        name: "policy",
        aliases: &["policies", "roles", "permissions", "settings", "limits"],
        summary: "Roles, permissions and limits, how overrides work, and the platform settings.",
        body: POLICY,
    },
    Topic {
        name: "email",
        aliases: &["mail", "smtp", "ses", "invites", "password-reset"],
        summary: "How the server sends email: invites, password resets, confirmed addresses.",
        body: EMAIL,
    },
    Topic {
        name: "images",
        aliases: &["image", "registry", "push"],
        summary: "Pushing images without Docker, references, platforms and retention.",
        body: IMAGES,
    },
    Topic {
        name: "dashboards",
        aliases: &["dashboard", "metrics", "charts"],
        summary: "Exposing or pushing your own metrics, the labels Quark adds, queries and dashboards.",
        body: DASHBOARDS,
    },
    Topic {
        name: "workflows",
        aliases: &["examples", "recipes"],
        summary: "Worked examples: from an image to a finished job, sweeps, demos.",
        body: WORKFLOWS,
    },
];

/// Finds a topic by name or alias, ignoring case.
pub fn find(name: &str) -> Option<&'static Topic> {
    let n = name.trim().to_ascii_lowercase();
    TOPICS
        .iter()
        .find(|t| t.name == n || t.aliases.contains(&n.as_str()))
}

/// The list printed by a bare `quark explain`.
pub fn index() -> String {
    let width = TOPICS.iter().map(|t| t.name.len()).max().unwrap_or(0);
    let mut s = String::from("Topics (quark explain <topic>):\n\n");
    for t in TOPICS {
        s.push_str(&format!("  {:width$}   {}\n", t.name, t.summary));
    }
    s
}

const JOB_SPEC: &str = "\
JOB SPECS

A job is work that runs to completion. Give the spec as flags, as a file (-f job.yaml, YAML or
JSON), or both: flags override the file. Maps (env, labels) merge; lists replace.

  name            required   --name          A name for people. Several jobs may share one.
  image                      --image         ada/train:1 is in Quark's registry; ghcr.io/... is
                                             pulled from there. Required for container jobs.
  command                    -- CMD ARGS...  Replaces the image's entrypoint.
  args                       --arg           Replaces the image's default arguments.
  env                        --env K=V       Also --env-file FILE (KEY=VALUE lines).
  secrets                    --secret NAME[:ENV]
                                             One of your secrets as an environment variable.
  resources.cpu   required   --cpu           Per worker: 4, 0.5 or 500m.
  resources.memory required  --memory        Per worker: 16Gi, 512Mi.
  resources.gpu              --gpu           Whole GPUs per worker.
  workers                    --workers       Identical workers in parallel; each gets
                                             QUARK_WORKER_INDEX and QUARK_WORKERS.
  max_runtime                --max-runtime   2h, 30m, 1d. Stopped after this. Also sizes the
                                             compute units reserved at start.
  retries                    --retries       Failed attempts retried this many times.
  priority                   --priority      low, normal (default), high, urgent.
  after                      --after         Jobs that must finish first (id, name or
                                             PIPELINE/STAGE). Inside a manifest use local names
                                             or qualify an existing stage.
  after_policy               --after-policy  succeeded (default) or finished.
  runtime                    --runtime       container (default) or native.
  node / pool                --node, --pool  Pin to a node or a pool.
  working_dir                --working-dir
  volumes                    --volume NAME:/path[:SIZE][:ro]
                                             A named volume of yours; created on first use and
                                             kept after the job, so pipeline stages can share it.
                                             In a file: {name, path, size, read_only}.
  labels                     --label K=V
  metrics                    --metrics-port, --metrics-path, --metrics-interval
                                             A Prometheus endpoint Quark scrapes.
  preemptible                --preemptible   An urgent job may stop it; it is queued again.

A file:

  name: train
  image: ada/train:1
  command: [python, train.py]
  args: [--epochs, \"10\"]
  resources: {cpu: \"4\", memory: 16Gi, gpu: 1}
  max_runtime: 2h
  priority: high
  env: {WANDB_MODE: offline}
  secrets: [{name: hf-token, env: HF_TOKEN}]
  volumes: [{name: data, path: /data, size: 50Gi}]

Before submitting, `quark estimate` (same flags) says whether it can run, where, when and what
it costs. `--dry-run` on submit does the same and creates nothing.
";

const SERVICE_SPEC: &str = "\
SERVICE SPECS

A service is long-running HTTP behind Quark's gateway. Flags, a file (-f), or both.

  name        required  --name       Unique among your services. Part of the address:
                                      <name>-<you>.
  image       required  --image
  port        required  --port       The port the container serves HTTP on.
  command / args        -- CMD..., --arg
  env, secrets          --env, --env-file, --secret NAME[:ENV]
  resources   required  --cpu, --memory, --gpu   Per replica.
  replicas              --replicas   Default 1.
  persistent            --persistent Keep until deleted (needs the persistent_services
                                     permission). Otherwise it is temporary:
  ttl                   --ttl        How long a temporary service lives (default 1h). It is
                                     deleted when the time is up; `service extend` adds time.
  expose.public         --public     Publish on a public hostname under an
                                     integration's domain (needs public_services).
  expose.hostname       --hostname   A full hostname under an integration's domain.
  expose.access         --access     Who gets in; see below.
  health.path           --health-path  Ready when it answers 2xx or 3xx.
  metrics, volumes, node, pool, labels: as for jobs.

For services and controls, check `quark version --json` under .server.gateway. A private
address needs a private_url pattern or a free port in ports. Without either, urls is empty
unless published. Only when asked to share, use --public (expose.public: true) with password
access. This needs .user.policy.public_services in `quark whoami --json` and a ready domain
in .server.gateway.public_domains. Check the planned addresses with `quark apply --dry-run`.

Access (expose.access in a file):
  quark      {mode: quark, users: [grace]}   The default. Signed-in Quark users: you, admins and
                                             the users listed (--allow-user).
  password   {mode: password, secret: NAME}  Anyone with the password, which lives in your
                                             secret NAME and never in a spec or command line.
                                             Set it first: quark secret set NAME --from-file F,
                                             or give it on stdin to quark service expose
                                             --password-stdin.
  open       {mode: open}                    Anyone who can reach the URL. Needs the
                                             public_services permission.
Control pages take quark or password, never open.

A running service is charged its rate for as long as its replicas hold their resources, so a
temporary service with a ttl is the cheap way to demo something. `service stop` keeps the spec and
stops the charge; `service start` brings it back.
";

const MANIFEST: &str = "\
MANIFESTS AND PIPELINES

`quark apply -f pipeline.yaml` creates several things at once. Jobs may wait on each other by
name, and dashboards and controls may point at the manifest's jobs and services by name.

  pipeline: sweep
  jobs:
    - name: prep
      image: ada/prep:1
      resources: {cpu: \"2\", memory: 4Gi}
      volumes: [{name: data, path: /data, size: 20Gi}]
    - name: train
      image: ada/train:1
      after: [prep]
      resources: {cpu: \"8\", memory: 32Gi, gpu: 1}
      volumes: [{name: data, path: /data}]
  services:
    - name: board
      image: ada/board:1
      port: 6006
      resources: {cpu: \"1\", memory: 1Gi}
      ttl: 4h
  dashboards:
    - name: sweep
      target: {job: train, pipeline: sweep}
      charts:
        - {title: Loss, query: 'loss{quark_id=\"$job\"}'}
  controls:
    - name: sweep
      jobs: [train]
      services: [board]
      actions: [start, stop, restart, logs]
      expose: {access: {mode: password, secret: sweep-password}}
      ttl: 1d

Every job and service field is the same as in its own spec (quark explain job-spec,
service-spec); a dashboard is a DashboardSpec (quark explain dashboards) and a control has
name, title, jobs, services, actions (start, stop, restart, logs), expose and ttl. A volume
mounted by several jobs pins them all to the node where it was created.

  --dry-run    Prints the plan and creates nothing. Exit 2 if the plan is not ok. Its JSON:
                 ok            false when anything would be refused
                 jobs[], services[]   name and estimate per item, in manifest order
                 dashboards[], controls[]   name and action (create or replace)
                 services[].urls, controls[].urls   {url, public} entries, [] if no address
                 missing_secrets   names to set before applying
                 max_cost      the most the jobs can cost together, in CU, one attempt each
                 service_rate  CU per hour the services hold while they run; each service's
                               own estimate has what it can cost over its ttl
                 violations    {field, code, message}, field like jobs[1].resources.cpu
                 warnings      worth knowing; nothing is refused for them
  --replace    Applying a pipeline name again is refused while its earlier work is unfinished;
               --replace cancels that work first.
  --wait       Waits until every job finished (exit 1 if one failed).

On apply without --wait, read .jobs[].spec.name and .jobs[].id, .dashboards[].url,
.services[].urls and .controls[].urls. The plan is in .plan. A dry run returns the plan
itself, with .jobs[].name. `quark pipeline list|get|wait|cancel|delete` work on what was applied.

A pipeline is its newest work, one job per stage. Applying its name again with jobs, or
`quark job retry` on one of its jobs, puts the new job in the old one's place: a pipeline that
failed, was fixed and applied again succeeds when the new jobs do. Control pages and the
dashboards a manifest made follow the new job. Start on a control page works like retry.
After a stop or failure, stages that failed waiting for that run or still need its success
are submitted again after it. Held or cancelled stages stay put. After success, Start reruns
that stage alone. Later successes stand. To evaluate again, retry the evaluation stage itself
(`quark job retry moons/evaluate`). A stage still blocked on an older failure can also return.
The jobs that were replaced stay jobs, with their logs:
`quark job list --pipeline NAME`. `quark pipeline delete` removes them too.
";

const COMPUTE_UNITS: &str = "\
COMPUTE UNITS

A compute unit (CU) is one hour of one unit of rate. A workload's rate comes from the resources
it was admitted with, never from what it actually used. By default the rate of one worker or
replica is the largest of: cores x 1, GiB of memory x 0.5, GPUs x 10 (an admin can change the
weights; quark settings get shows them). Multiply by workers or replicas.

  4 cores, 16Gi       -> max(4, 8, 0)  = 8 CU/h
  8 cores, 32Gi, 1 GPU -> max(8, 16, 10) = 16 CU/h

A job reserves rate x max_runtime against your weekly and monthly limits when it starts, and
gives back what it did not use when it ends. A job that would take you past a limit waits with
reason quota. Weeks start Monday 00:00 UTC; months are calendar months in UTC.

`quark estimate` (or submit --dry-run) answers before you submit. Its JSON:
  rate            CU per hour, all workers together
  max_cost        the most it can cost: rate x max_runtime. Reserved when it starts.
  max_runtime     the runtime it is held to, in seconds
  schedulable     false: no node could ever run it as asked; change the spec
  fits_now        true: it would start now
  estimated_start when it should start, if that can be worked out
  queue_ahead     jobs that would be ahead of it
  week, month     your windows after reserving it: used, reserved, limit, remaining
  within_limits   false: it would wait with reason quota
  violations      problems as {field, code, message} (exit 2 if unschedulable, else 3)
  warnings        why it would wait, and what the start estimate assumes
  suggestions     how to start sooner or pay less: a shorter max_runtime that starts now,
                  memory or CPU that costs nothing extra, a worker count that fits
A service's estimate is of its ttl, or for a persistent one of the rest of the month.

`quark estimate` with a job's flags (or -f) and `--compare cpu=8,memory=32Gi --compare workers=2`
estimates other shapes side by side. `quark usage` shows your windows; `quark usage --by kind --from ...` a series.
";

const QUEUE: &str = "\
THE QUEUE: STATES AND REASONS

States: queued -> starting -> running -> succeeded | failed | cancelled | timed_out.
`quark job get` and `quark queue` show a reason for every queued or ended job:

  pending            Just submitted. Wait.
  capacity           No node has room now. Wait, or ask for less (quark estimate --compare).
  quota              It would pass your weekly or monthly CU limit; it starts when the window
                     rolls over. Ask for less runtime, or ask an admin for more units.
  dependency         Jobs in `after` have not finished. Wait.
  concurrency        You run as many jobs as your policy allows. Wait, or cancel one.
  held               Held. `quark job release` it.
  behind             Jobs ahead need the same room and it may not jump them. Wait, or raise
                     its priority if your policy allows (quark job priority).
  preempted          An urgent job displaced it; it is queued again and starts over with
                     QUARK_ATTEMPT one higher (resume from a checkpoint if it writes one).
  node_lost          Its node went away; it is queued again.
  unschedulable      No node can ever run it (too big, missing pool or GPU). Change the spec.
  exit_code          A worker exited non-zero. Read quark job logs; retry with quark job retry.
  out_of_memory      A worker used more memory than it asked for. Ask for more --memory.
  image_pull         The image could not be pulled. Check the reference (quark image tags).
  dependency_failed  A job it waited on did not succeed (use --after-policy finished to run
                     anyway). In a pipeline, retrying that job runs this one again after it.
  cancelled          Cancelled by a person or a token.
  deadline           It ran past max_runtime. Raise --max-runtime if your policy allows.
  cluster_error      The cluster refused or lost it. Retry; tell an admin if it repeats.

`quark job events <job>` shows what happened, with timestamps.
";

const EXIT_CODES: &str = "\
EXIT CODES AND ERRORS

  0    It worked. For submit, the job was accepted; that is not the job succeeding.
  1    The thing asked about failed: a waited-on job ended badly, a check failed.
  2    The command line or a spec is wrong (invalid_request, validation_failed,
       unschedulable). Fix the input; retrying will not help.
  3    Not allowed by role or policy (forbidden, policy_denied). Ask an admin; do not look
       for a way round.
  4    The server could not be reached or failed (unavailable, internal, outcome_unknown).
       Retry later. For a write, outcome_unknown means it may or may not have happened:
       look before you repeat it, or repeat it with the same --idempotency-key.
  5    Not signed in, token expired, or setup required. Run quark auth login.
  6    No such job, service, user or other thing (not_found).
  7    It clashes with the current state (conflict, already_exists, idempotency_conflict).
       Fetch the state and decide again.
  8    A compute-unit limit, a quota or a rate limit (quota_exceeded, rate_limited).
  9    A wait reached --timeout. Nothing was cancelled; wait again or look at it.
  10   This server runs without the part that was asked for (not_configured): the registry,
       metrics, dashboards, integrations or control pages. Nothing happened and retrying
       will not help; plan without that part, or ask whoever runs the server.
  130  Interrupted (Ctrl-C). Nothing was cancelled.

With JSON output (any time stdout is not a terminal, or --json), stderr carries one line:

  {\"error\": {\"code\": \"quota_exceeded\", \"message\": \"...\", \"hint\": \"...\",
              \"retryable\": false, \"violations\": [{\"field\": \"...\", \"message\": \"...\"}],
              \"request_id\": \"...\"}}

`retryable: true` means the same request may succeed later unchanged. The command already
retries those itself (QUARK_RETRIES times, honouring Retry-After) before giving up.
";

const ENVIRONMENT: &str = "\
ENVIRONMENT AND PROFILES

A profile is a server and the token for it, saved by quark auth login in config.json under the
configuration directory (~/.config/quark on Linux, ~/Library/Application Support/quark on
macOS), readable by you alone. Each server you sign in to gets a profile of its own, named
after its host (https://quark.example.com is example), and one profile is the current one.
`quark profile list|current|use|add|rename|remove` manage them.

Which profile a command uses: --profile, then QUARK_PROFILE, then the current profile.
QUARK_SERVER and QUARK_TOKEN override the profile's server and token for one command.

  QUARK_SERVER           Server address for this command; wins over the profile.
  QUARK_TOKEN            API token for this command. A profile's token is never sent to a
                         different QUARK_SERVER.
  QUARK_TOKEN_FILE       Read the token from this file instead.
  QUARK_PROFILE          Profile to use (like --profile).
  QUARK_CONFIG_DIR       Directory for config.json, skills.json, push state and update state.
  QUARK_AGENT            The coding agent running the command (like --agent). Detected for
                         Claude Code, Codex and Muse; sent as X-Quark-Agent for the audit log.
  QUARK_RETRIES          How many times to retry a transient failure. Default 3.
  QUARK_RETRY_BASE_MS    First retry delay; it doubles up to 8 s. Default 500.
  QUARK_REQUEST_TIMEOUT  Seconds before one request gives up. Default 60.
  QUARK_NO_UPDATE        Set to 1 and quark never updates itself in the background. A set CI
                         does the same, and so does `quark update --auto off`. `quark update`
                         by hand still works.
  QUARK_UPDATE_FEED      Address of the release feed `quark update` reads, for a mirror.
  NO_COLOR               No colour.

Secrets are never read from the command line: tokens, passwords and secret values come from
stdin, a file, or a named environment variable.

Profiles were called contexts before 0.2. `quark context`, --context and QUARK_CONTEXT still
work (QUARK_PROFILE wins when both variables are set), config.json keeps its `contexts` key so
an older quark can read it, and JSON output that had a `context` field still has it beside
`profile`.
";

const OUTPUT: &str = "\
OUTPUT, WAITING AND RETRIES

On a terminal commands print tables with relative times. When stdout is not a terminal, or with
--json / -o json, commands normally print JSON. -o yaml prints YAML and -o name prints ids.
Service, control and dashboard url commands print one address per line even through a pipe.
Ask for JSON explicitly for the dashboard string or the service and control arrays.
A create or apply with no gateway address adds a warnings array to the result. Notes and
progress go to stderr.

Lists: off a terminal, list commands page through everything; --limit N caps them and
--cursor continues from a next_cursor.

Name a job by id, by name or as PIPELINE/STAGE (moons/train) for the current stage.
Earlier runs of one stage share its bare name. Other clashes are refused (exit 2,
invalid_request, violations with code ambiguous_name). Use a qualified stage or an id.

Writes: every creating command sends an Idempotency-Key and reuses it on its own retries, so a
retry never creates twice. Pass --idempotency-key to make a whole command safe to repeat.

Waiting: `job wait`, `service wait`, `pipeline wait` and --wait on submit/create/apply poll
until the target is reached. --timeout bounds them (exit 9; nothing is cancelled).

Dry runs: --dry-run on submit, create, update, scale, apply, retry and policy set shows what
would happen and changes nothing.

Confirmations: destructive commands ask on a terminal. Without one they need --yes.
";

const POLICY: &str = "\
ROLES, PERMISSIONS AND LIMITS

Every user has a role: admin, member or viewer. Each role has a default policy, kept in the
platform settings (quark settings get, roles.*). A user may carry overrides of single fields.

Permissions: submit_jobs, preempt, native_runtime, create_services, persistent_services,
public_services, push_images, manage_dashboards, own_integrations.

Limits: max_priority, max_cpu, max_memory, max_gpu (per worker or replica), max_workers,
max_replicas, max_runtime, max_temporary_ttl, max_running_jobs, max_queued_jobs, max_services,
pools (null = every pool), cu_weekly, cu_monthly, registry_quota (null = unlimited).

  quark whoami                                   your effective policy and usage
  quark user policy get grace                    a user's policy, with what is overridden
  quark user policy set grace --max-priority urgent --cu-weekly 1000
  quark user policy set grace --allow public-services --deny native-runtime
  quark user policy set grace --unlimited cu-monthly
  quark user policy set grace --inherit max-cpu  back to the role default
  quark user policy set grace --reset --dry-run  preview dropping every override

A request beyond policy is refused with exit 3 and code policy_denied, listing each violation.

PLATFORM SETTINGS (admins change them: quark settings set PATH=VALUE, --dry-run first)

  cu.cpu_core, cu.memory_gib, cu.gpu   CU per core-hour, GiB-hour, GPU-hour (1, 0.5, 10)
  cu.mode                              max (the largest of the three, default) or sum
  queue.backfill                       let small jobs start early when that delays no one (true)
  queue.preemption                     let urgent jobs stop preemptible ones (false)
  defaults.job_max_runtime             a job's max_runtime when it names none (4h)
  defaults.job_retries                 a job's retries when it names none (0)
  defaults.service_ttl                 a temporary service's ttl when it names none (1h)
  defaults.node_reserve                held back on nodes without their own ({cpu: 1, memory: 2Gi})
  defaults.log_retention               how long finished jobs' logs are kept (30d)
  roles.<admin|member|viewer>.<field>  each role's default policy, fields as above
";

const EMAIL: &str = "\
EMAIL

When the server sends email it mails invite links, links to reset a forgotten password, and
links that confirm a new address. Without email, admins pass links on by hand.

Who configures it: the server's environment (QUARK_MAIL_*, read-only from here), or an admin:

  quark settings email                          on or off, the provider, the from address
  quark settings email set ses --from 'Quark <noreply@example.com>' --region eu-west-1 \\
      --access-key-id AKIAIOSFODNN7EXAMPLE --secret-file ses.key
  quark settings email set smtp --from noreply@example.com --host smtp.example.com \\
      --username quark --password-stdin
  quark settings email test                     a test email to your own address
  quark settings email off --yes

Secrets come from --secret-file/--password-file, --secret-env/--password-env or stdin, are
sealed under the master key, and are never shown again. Leaving one out keeps the saved one.

Invites: quark user create (with --email and no password) and quark user invite email the link
and say how it went: sent, failed (with the mail server's answer), or not sent (email off, no
address, --no-email). The link is printed either way. JSON: invite_email / email, with a
status of sent, failed, off, no_address or skipped.

Forgotten passwords: the sign-in page asks for a username or address and mails a reset link,
valid 1 hour, to a confirmed address only. Using it signs the person out everywhere else.

A new address of one's own takes effect from a link mailed to it (30 minutes), after giving
the current password; the old address is told. An admin's change is immediate and confirmed.
";

const IMAGES: &str = "\
IMAGES

Quark's registry holds <user>/<repo>:<tag>. In a spec, image: ada/train:1 means that repository;
anything with a registry host (ghcr.io/..., docker.io/...) is pulled from there.

`quark image push ada/train:1 --docker train:latest` saves a local Docker image and pushes it.
`--from` takes a docker save or podman save archive, an OCI layout directory, or an OCI archive
(optionally gzipped). The bytes never go through a Docker daemon: the command checks which blobs
the registry has, mounts shared layers from your other repositories, uploads the rest in chunks
(resuming after a failure, also across runs) and verifies every digest.

Before uploading it compares the image's platforms with the cluster's node architectures; an
arm64-only image on amd64 nodes is refused (exit 2) unless --force. Build for the cluster with
docker buildx build --platform linux/amd64,linux/arm64.

  quark image list | get | tags | delete
  quark image retention ada/train --keep-last 5 --keep-within 14d --keep-tag 'release-*'
  quark registry login       docker login with your token, passed on stdin
  quark registry status      storage used
";

const DASHBOARDS: &str = "\
METRICS AND DASHBOARDS

A workload gets its metrics to Quark in one of two ways:
  scrape  It serves the Prometheus text format; metrics.port (--metrics-port), metrics.path
          (default /metrics) and metrics.interval (default 15s, 5s to 1h) in its spec.
  push    It POSTs the text format to $QUARK_METRICS_URL with the header
          Authorization: Bearer $QUARK_METRICS_TOKEN. Quark sets both in every workload. Send
          every series in each push: a series not pushed for 5 minutes is dropped. At most
          1 MiB and 5000 series per push.

Quark adds quark_owner, quark_kind (job or service), quark_id, quark_name and quark_pipeline
to every series, replacing any a workload sends. Select your workload by these:
  train_loss{quark_id=\"j-4kz7n2qf8m\"}     train_loss{quark_pipeline=\"nightly\"}
Your queries only see your own series.

The platform adds figures about your work itself:
  pod_cpu_usage_seconds_total, pod_memory_working_set_bytes
          Measured by the node, per pod. They carry quark_owner, quark_kind, quark_id and
          pod, but not the name or the pipeline: select them by quark_id.
          rate(pod_cpu_usage_seconds_total[5m]) is cores in use.
  quark_workload_cu_used
          Compute units a running workload has used so far. Every label.
  quark_owner_cu_rate, quark_cu_used{window=\"week\"|\"month\"}
          CU per hour you hold now, and what you have used in the window.

--job, --service and --pipeline take your name for a thing and let the query say $job,
$service (the id) and $pipeline:

  quark metrics query 'train_loss{quark_name=\"train\"}' --since 1h
  quark metrics query 'rate(pod_cpu_usage_seconds_total{quark_id=\"$job\"}[5m])' --job train

A workload's series end with it: its last pushed values are read once more as it ends. An
instant query about a finished job is therefore empty; ask over a range (--since 2h) or for
last_over_time(train_loss{quark_id=\"$job\"}[2h]). Pushed values are read every 15 seconds.

A dashboard needs a name and at least one chart. Title and target are optional. The target is {job, service, pipeline}
(ids, or names in a manifest); $job, $service and $pipeline in queries become the target's
id or pipeline name. A chart is title, query, kind (timeseries, the default, stat, gauge,
bar or table), unit (a Grafana unit: short, percentunit, bytes, s, reqps), legend (like
{{quark_name}}) and width (columns out of 24, default 12). At most 48 charts.

  quark dashboard create --name train --job train \\
      --chart 'title=Loss;query=train_loss{quark_id=\"$job\"}' \\
      --chart 'title=Accuracy;query=train_accuracy{quark_id=\"$job\"};kind=stat;unit=percentunit'
  quark dashboard url train                            # the link to send
  quark dashboard get train --json | jq .spec > train.json
  quark dashboard update train -f train.json           # after editing the spec

In a manifest, dashboards: [{name, title, target, charts}] (quark explain manifest). One made
that way follows its stage: when the stage is run again, its job is the new one.

The page of a job's or a pipeline's dashboard opens on that work's own run and refreshes while
it runs. stat, gauge, bar and table show the latest values in the range on screen: on the run,
the last value of every series in it, so work that is over keeps its final numbers; on a range
that ends now, what reports now, or what last reported in it when nothing does.
";

const WORKFLOWS: &str = "\
WORKFLOWS

From a local image to a finished job:
  quark image push ada/train:1 --docker train:latest
  quark estimate --name train --image ada/train:1 --cpu 4 --memory 16Gi --max-runtime 2h
  quark job submit --name train --image ada/train:1 --cpu 4 --memory 16Gi --max-runtime 2h \\
      -- python train.py
  quark job wait train --timeout 3h; echo $?      # 0 succeeded, 1 failed, 9 timed out
  quark job logs train --tail 100

Choosing a shape:
  quark estimate -f train.yaml --compare workers=2 --compare cpu=8,memory=32Gi --compare gpu=1

A sweep that runs after a shared preparation step: write a manifest (quark explain manifest),
then quark apply -f sweep.yaml --dry-run, and quark apply -f sweep.yaml --wait.

A temporary demo with a password, when asked to share it publicly:
  printf '%s' \"$PASSWORD\" | quark secret set demo-password
  quark service create --name demo --image ada/demo:1 --port 8080 --cpu 1 --memory 1Gi \\
      --ttl 2h --public --access password --password-secret demo-password --wait
  quark service url demo

In scripts and agents: use --json, check the exit code (quark explain exit-codes), pass
--idempotency-key for writes you may repeat, and --yes where a confirmation would be asked.
";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_aliases_are_unique() {
        let mut seen = std::collections::HashSet::new();
        for t in TOPICS {
            assert!(seen.insert(t.name), "{}", t.name);
            for a in t.aliases {
                assert!(seen.insert(a), "{a}");
            }
            assert!(t.body.ends_with('\n'));
        }
        assert_eq!(find("CU").unwrap().name, "compute-units");
        assert!(find("nothing").is_none());
        assert!(index().contains("job-spec"));
    }
}
