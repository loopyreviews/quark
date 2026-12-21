//! The command line: every command, flag, help text and example.
//!
//! Help is written for a reader who cannot see a screen and learns the command from `--help`:
//! each command has a one-line summary, a paragraph, and examples that work as written.

// Subcommand enums hold their arguments inline, so the variant with the most flags (submit,
// create) makes each enum large. The value is parsed once per process; boxing would only make
// every match noisier.
#![allow(clippy::large_enum_variant)]

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};
use quark_model::{Cpu, DurationSecs, JobState, Memory, Priority, Role, Scope};

use crate::output::Format;

const EXIT_CODES: &str = "\
Exit codes:
  0    it worked (a submission was accepted; that is not the job succeeding)
  1    the thing asked about failed: a job that `wait` watched ended badly
  2    the command line or a spec is wrong; fix the input
  3    not allowed by role or policy; ask an admin, do not look for a way round
  4    the server could not be reached or failed; for a write, the outcome may be unknown
  5    not signed in, or the token expired: run quark auth login
  6    no such job, service, user or other target
  7    it clashes with the current state; fetch the state and decide again
  8    a compute-unit limit, quota or rate limit stands in the way
  9    a wait reached its --timeout; nothing was cancelled
  130  interrupted; nothing was cancelled
More: quark explain exit-codes";

const MAIN_AFTER: &str = "\
Examples:
  quark auth login --server https://quark.example.com
  quark estimate --name train --image ada/train:1 --cpu 4 --memory 16Gi --max-runtime 2h \\
      --compare workers=1 --compare workers=2 --compare cpu=8,memory=32Gi
  quark job submit --name train --image ada/train:1 --cpu 4 --memory 16Gi --priority high -- python train.py
  quark job wait train --timeout 2h
  quark apply -f pipeline.yaml --dry-run
  quark service create --name demo --image ada/demo:1 --port 8080 --cpu 1 --memory 1Gi --ttl 2h
  quark explain            # reference: specs, compute units, queue reasons, exit codes

Exit codes:
  0 ok · 1 failed · 2 usage · 3 forbidden · 4 unavailable / outcome unknown · 5 not signed in
  6 not found · 7 conflict · 8 limit · 9 timeout · 130 interrupted
  Details: quark explain exit-codes";

/// Drive Quark: queue jobs, run services, push images, and see what they cost.
///
/// quark is the command people and coding agents use to work with Quark, a compute and job
/// manager on Kubernetes. Jobs wait in a priority queue and are charged in compute units (CU)
/// for the resources they hold; services keep running behind Quark's gateway; images go to
/// Quark's own registry.
///
/// Output: on a terminal you get tables. Anywhere else (a pipe, a script, a coding agent),
/// stdout normally carries JSON. URL commands print one address per line. Choose a format with `-o table` or
/// `--json`. Errors go to stderr, as {"error": {...}} in the API's shape whenever the output is
/// not a table. Every command that creates something is safe to retry: it sends an
/// Idempotency-Key, and `--idempotency-key` makes a retried command safe too. `--dry-run` shows
/// the estimate or plan before anything is created. Nothing prompts unless a person is at a
/// terminal; destructive commands need `--yes` otherwise.
///
/// Reference text is built in: `quark explain` lists the topics.
#[derive(Parser, Debug)]
#[command(
    name = "quark",
    version,
    propagate_version = true,
    max_term_width = 100,
    after_help = MAIN_AFTER,
    subcommand_required = true,
    arg_required_else_help = true
)]
pub struct Cli {
    #[command(flatten)]
    pub global: Global,
    #[command(subcommand)]
    pub command: Command,
}

/// Flags every command takes.
#[derive(Args, Debug, Clone, Default)]
pub struct Global {
    /// Output format: table, json, yaml or name (ids, one per line).
    ///
    /// The default is table on a terminal and json anywhere else. JSON is exactly what the API
    /// returned; its shapes are a compatibility promise.
    #[arg(short = 'o', long, global = true, value_enum, value_name = "FORMAT")]
    pub output: Option<Format>,
    /// Shorthand for --output json.
    #[arg(long, global = true)]
    pub json: bool,
    /// Use this profile (a server and the sign-in to it) instead of the current one.
    ///
    /// Also QUARK_PROFILE. `quark profile list` shows the profiles.
    // `--context` is the flag's older name: still read, no longer shown.
    #[arg(long, global = true, value_name = "NAME", alias = "context")]
    pub profile: Option<String>,
    /// Name the coding agent running this command, for the audit log. Detected when left out.
    ///
    /// Also QUARK_AGENT. Claude Code, Codex and Muse are detected from the variables they set.
    /// It is attribution only and grants nothing.
    #[arg(long, global = true, value_name = "NAME")]
    pub agent: Option<String>,
    /// No colour, even on a terminal. NO_COLOR does the same.
    #[arg(long, global = true)]
    pub no_color: bool,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    Auth(AuthCmd),
    Whoami(WhoamiArgs),
    Token(TokenCmd),
    // `context` is what a profile was called before 0.2; scripts written then keep working.
    #[command(alias = "context")]
    Profile(ProfileCmd),
    Job(JobCmd),
    /// List jobs: the same as `quark job list`.
    ///
    /// A shortcut for `quark job list`, with the same flags.
    #[command(
        after_help = "Examples:\n  quark jobs\n  quark jobs --state active\n  quark jobs --pipeline nightly -o name"
    )]
    Jobs(JobListArgs),
    Queue(QueueArgs),
    Estimate(EstimateArgs),
    Service(ServiceCmd),
    Apply(ApplyArgs),
    Pipeline(PipelineCmd),
    Image(ImageCmd),
    Registry(RegistryCmd),
    Secret(SecretCmd),
    Volume(VolumeCmd),
    Dashboard(DashboardCmd),
    Metrics(MetricsCmd),
    Control(ControlCmd),
    Integration(IntegrationCmd),
    Node(NodeCmd),
    Capacity(CapacityArgs),
    Usage(UsageArgs),
    User(UserCmd),
    Settings(SettingsCmd),
    Audit(AuditArgs),
    Events(EventsArgs),
    Api(ApiArgs),
    Doctor(DoctorArgs),
    Version(VersionArgs),
    Update(UpdateArgs),
    Completion(CompletionArgs),
    Explain(ExplainArgs),
    Skills(SkillsCmd),
}

// ---------------------------------------------------------------------------------------------
// Shared pieces
// ---------------------------------------------------------------------------------------------

// Paging of list commands. (A plain comment: a doc comment here would become the summary of
// every command that takes only these arguments.)
#[derive(Args, Debug, Clone, Default)]
pub struct ListArgs {
    /// Return at most this many items. 0 means all.
    ///
    /// Without it, a terminal shows the first 50 and the rest are fetched only when asked for;
    /// anywhere else every page is fetched, so nothing is cut off silently. When items are left
    /// behind, the JSON output carries next_cursor.
    #[arg(long, value_name = "N")]
    pub limit: Option<usize>,
    /// Start after this cursor, from the next_cursor of an earlier list.
    #[arg(long, value_name = "CURSOR")]
    pub cursor: Option<String>,
}

/// Flags of commands that create something.
#[derive(Args, Debug, Clone, Default)]
pub struct WriteArgs {
    /// Make a retried command safe: the server answers a repeat with what the first one did.
    ///
    /// The command always sends an Idempotency-Key and reuses it across its own retries. Pass
    /// your own stable key (any string up to 128 characters) when you may run the whole command
    /// again, for example after exit 4. Keys are kept for 24 hours.
    #[arg(long, value_name = "KEY")]
    pub idempotency_key: Option<String>,
}

// Confirmation of a destructive command. (A plain comment, for the same reason as ListArgs.)
#[derive(Args, Debug, Clone, Default)]
pub struct YesArgs {
    /// Do it without asking. Required when no one is at a terminal to answer.
    #[arg(short = 'y', long)]
    pub yes: bool,
}

/// How long a wait may take.
#[derive(Args, Debug, Clone, Default)]
pub struct WaitArgs {
    /// Give up after this long (30s, 10m, 2h) and exit 9. Nothing is cancelled. Default: no limit.
    #[arg(long, value_name = "DURATION")]
    pub timeout: Option<DurationSecs>,
    /// How often to check, like 5s. Default 2s.
    #[arg(
        long,
        value_name = "DURATION",
        default_value = "2s",
        hide_default_value = false
    )]
    pub interval: DurationSecs,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum AfterPolicyArg {
    /// Start once every job it waits on succeeded.
    Succeeded,
    /// Start once every job it waits on finished, however it ended.
    Finished,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum RuntimeArg {
    /// A container from an image. The default.
    Container,
    /// A process directly on the node. Needs the native_runtime permission.
    Native,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum AccessArg {
    /// Signed-in Quark users: the owner, admins and --allow-user names.
    Quark,
    /// Anyone with the password kept in one of your secrets.
    Password,
    /// Anyone who can reach the URL. Needs the public_services permission.
    Open,
}

// ---------------------------------------------------------------------------------------------
// auth, whoami, token, profile
// ---------------------------------------------------------------------------------------------

/// Sign in and out, and show who you are.
///
/// Credentials are API tokens kept per profile in the configuration file (mode 0600): one
/// profile for each server you sign in to. QUARK_SERVER and QUARK_TOKEN override the file for
/// one command.
#[derive(Args, Debug)]
#[command(
    after_help = "Examples:\n  quark auth login --server https://quark.example.com\n  printf '%s' \"$TOKEN\" | quark auth login --server https://quark.example.com --token-stdin\n  quark auth status\n  quark auth token | docker login quark.example.com -u ada --password-stdin"
)]
pub struct AuthCmd {
    #[command(subcommand)]
    pub command: AuthSub,
}

#[derive(Subcommand, Debug)]
pub enum AuthSub {
    Login(LoginArgs),
    Logout(LogoutArgs),
    Status(AuthStatusArgs),
    Token(AuthTokenArgs),
    Setup(SetupArgs),
}

/// Sign in to a server and save the token in a profile.
///
/// By default this is the device flow: it prints a short code and a URL, opens the browser when
/// a person is at a terminal, and waits while you confirm the code there. Without a terminal it
/// prints the same and waits, so an agent can pass the URL to its person. `--token-stdin` saves
/// an existing API token instead; `--username` with `--password-stdin` signs in with a password
/// and mints a token. The token is checked against the server before it is saved.
///
/// Each server gets its own profile, so signing in to a second server never replaces the first.
/// A server you have signed in to before keeps its profile. A new server gets a new profile
/// named after its host (https://quark.example.com becomes example; a taken name gets -2), and
/// it becomes the current profile unless `--no-use`. `--profile NAME` saves under a name of your
/// choosing instead, replacing what that profile held. A line on stderr says which profile the
/// sign-in went to.
#[derive(Args, Debug)]
#[command(
    after_help = "Examples:\n  quark auth login --server https://quark.example.com\n  quark auth login --server http://localhost:8080 --profile local --no-browser\n  printf '%s' \"$QUARK_TOKEN\" | quark auth login --server https://quark.example.com --token-stdin\n  printf '%s' \"$PASSWORD\" | quark auth login --server https://quark.example.com --username ada --password-stdin"
)]
pub struct LoginArgs {
    /// The server's address. Default: the profile's server.
    #[arg(long, value_name = "URL")]
    pub server: Option<String>,
    // The older spelling of --profile on this command. (A plain comment: it is hidden.)
    #[arg(long = "name", value_name = "PROFILE", hide = true)]
    pub profile_name: Option<String>,
    /// Read an API token from stdin instead of signing in.
    #[arg(long, conflicts_with_all = ["username", "password_stdin"])]
    pub token_stdin: bool,
    /// Sign in with this username (or email) and a password from stdin.
    #[arg(long, value_name = "LOGIN", requires = "password_stdin")]
    pub username: Option<String>,
    /// Read the password for --username from stdin.
    #[arg(long, requires = "username")]
    pub password_stdin: bool,
    /// Scopes of the new token. Default: read, write and registry.
    #[arg(long = "scope", value_name = "SCOPE")]
    pub scopes: Vec<Scope>,
    /// Do not open a browser; print the URL only.
    #[arg(long)]
    pub no_browser: bool,
    /// What to call the token, shown in the dashboard. Default: quark on <hostname>.
    #[arg(long, value_name = "NAME")]
    pub client_name: Option<String>,
    /// Do not make this the current profile.
    #[arg(long)]
    pub no_use: bool,
}

/// Forget the token of a profile and revoke it on the server.
///
/// The token is revoked first; if the server cannot be reached it is still forgotten here and a
/// warning says it was not revoked. The profile stays, signed out, so quark auth login signs in
/// to the same server again; quark profile remove forgets the server too.
#[derive(Args, Debug)]
#[command(after_help = "Examples:\n  quark auth logout\n  quark auth logout --profile staging")]
pub struct LogoutArgs {}

/// Show the server, the profile and who the token belongs to.
#[derive(Args, Debug)]
#[command(after_help = "Examples:\n  quark auth status\n  quark auth status --json")]
pub struct AuthStatusArgs {}

/// Print the current token on stdout, for piping into another tool.
#[derive(Args, Debug)]
#[command(
    after_help = "Examples:\n  quark auth token | docker login quark.example.com -u ada --password-stdin\n  curl -H \"Authorization: Bearer $(quark auth token)\" https://quark.example.com/api/v1/queue"
)]
pub struct AuthTokenArgs {}

/// Create the first admin on a fresh server and sign in as them.
///
/// Only works while the server says setup is required. The setup token is in the server's log
/// at first start, or in the quark-setup secret of the Helm chart. Neither it nor the password
/// is ever read from the command line. The sign-in is saved as a profile and made current, as
/// quark auth login does: named after the server's host, or by --profile.
#[derive(Args, Debug)]
#[command(
    after_help = "Examples:\n  printf '%s' \"$ADMIN_PASSWORD\" | quark auth setup --server http://localhost:8080 \\\n      --username ada --setup-token-file ./setup-token --password-stdin"
)]
pub struct SetupArgs {
    /// The new server's address.
    #[arg(long, value_name = "URL")]
    pub server: Option<String>,
    // The older spelling of --profile on this command. (A plain comment: it is hidden.)
    #[arg(long = "name", value_name = "PROFILE", hide = true)]
    pub profile_name: Option<String>,
    /// The admin's username.
    #[arg(long)]
    pub username: String,
    /// The admin's email address.
    #[arg(long)]
    pub email: Option<String>,
    /// The admin's name as people see it.
    #[arg(long)]
    pub display_name: Option<String>,
    /// A file holding the setup token.
    #[arg(long, value_name = "PATH", conflicts_with = "setup_token_env")]
    pub setup_token_file: Option<PathBuf>,
    /// An environment variable holding the setup token.
    #[arg(long, value_name = "VAR")]
    pub setup_token_env: Option<String>,
    /// Read the admin's password from stdin.
    #[arg(long)]
    pub password_stdin: bool,
    /// A file holding the admin's password.
    #[arg(long, value_name = "PATH", conflicts_with = "password_stdin")]
    pub password_file: Option<PathBuf>,
}

/// Show the signed-in user, their policy and what they have used.
#[derive(Args, Debug)]
#[command(after_help = "Examples:\n  quark whoami\n  quark whoami --json")]
pub struct WhoamiArgs {}

/// Manage API tokens.
///
/// Tokens carry scopes (read, write, admin, registry) and never grant more than their user may
/// do. Creating a token needs a token with the admin scope (or the dashboard); the secret is
/// shown once.
#[derive(Args, Debug)]
#[command(
    after_help = "Examples:\n  quark token list\n  quark token create --name ci --scope read --scope write --expires-in 30d\n  quark token delete t-4kz7n2qf8m --yes"
)]
pub struct TokenCmd {
    #[command(subcommand)]
    pub command: TokenSub,
}

#[derive(Subcommand, Debug)]
pub enum TokenSub {
    /// List your tokens.
    #[command(visible_alias = "ls")]
    List(ListArgs),
    /// Create a token and print its secret once.
    Create(TokenCreateArgs),
    /// Revoke a token.
    #[command(visible_alias = "rm")]
    Delete(TokenDeleteArgs),
}

#[derive(Args, Debug)]
pub struct TokenCreateArgs {
    /// What to call the token, shown in lists and the audit log.
    #[arg(long)]
    pub name: String,
    /// read, write, admin or registry. Repeat for several. Default: read and write.
    #[arg(long = "scope", value_name = "SCOPE")]
    pub scopes: Vec<Scope>,
    /// How long it lasts, like 30d. Default: it does not expire.
    #[arg(long, value_name = "DURATION")]
    pub expires_in: Option<DurationSecs>,
    #[command(flatten)]
    pub write: WriteArgs,
}

#[derive(Args, Debug)]
pub struct TokenDeleteArgs {
    /// The token's id (t-...).
    pub id: String,
    #[command(flatten)]
    pub yes: YesArgs,
}

/// Manage profiles: the servers this machine is signed in to.
///
/// A profile is a server and the token for it. quark auth login makes one for each server,
/// named after the server's host, and one of them is the current profile: the one commands use.
/// --profile (or QUARK_PROFILE) picks another for a single command or shell; QUARK_SERVER and
/// QUARK_TOKEN override both. Profiles live in the platform's config directory (QUARK_CONFIG_DIR
/// overrides it), readable by you alone. `quark context` is the older name of this command and
/// still works.
#[derive(Args, Debug)]
#[command(
    after_help = "Examples:\n  quark profile list\n  quark profile use staging\n  quark job list --profile example\n  quark profile add staging --server https://quark.staging.example.com\n  quark profile rename staging lab\n  quark profile remove lab"
)]
pub struct ProfileCmd {
    #[command(subcommand)]
    pub command: ProfileSub,
}

#[derive(Subcommand, Debug)]
pub enum ProfileSub {
    /// List profiles. Tokens are never shown.
    #[command(visible_alias = "ls")]
    List,
    /// Print the name of the profile in use.
    Current,
    /// Make a profile the current one.
    Use(ProfileNameArg),
    /// Add or change a profile.
    Add(ProfileAddArgs),
    /// Give a profile another name.
    Rename(ProfileRenameArgs),
    /// Remove a profile and the token stored with it.
    #[command(visible_alias = "rm")]
    Remove(ProfileNameArg),
}

#[derive(Args, Debug)]
pub struct ProfileNameArg {
    pub name: String,
}

#[derive(Args, Debug)]
pub struct ProfileAddArgs {
    pub name: String,
    /// The server's address, like https://quark.example.com.
    #[arg(long, value_name = "URL")]
    pub server: String,
    /// Read an API token for this profile from stdin.
    #[arg(long)]
    pub token_stdin: bool,
    /// Also make it the current profile.
    #[arg(long = "use")]
    pub use_it: bool,
}

#[derive(Args, Debug)]
pub struct ProfileRenameArgs {
    /// The profile's name now.
    pub old: String,
    /// The name to give it.
    pub new: String,
}

// ---------------------------------------------------------------------------------------------
// Jobs
// ---------------------------------------------------------------------------------------------

/// Submit, watch and change jobs: work that runs to completion.
///
/// A job waits in the queue (priority, then submission time), starts when there is room and its
/// owner's compute-unit limits allow, and is charged its rate for as long as it holds its
/// resources. Use a job id (j-...), a unique name or PIPELINE/STAGE for the current job of a
/// stage. A bare stage name works across retries if no other job or pipeline shares the name.
#[derive(Args, Debug)]
#[command(
    after_help = "Examples:\n  quark job submit --name train --image ada/train:1 --cpu 4 --memory 16Gi -- python train.py --epochs 10\n  quark job submit -f train.yaml --priority high --wait\n  quark job list --state active\n  quark job logs train --follow\n  quark job wait j-4kz7n2qf8m --timeout 2h\n  quark job cancel train --yes\n\nSpec fields: quark explain job-spec"
)]
pub struct JobCmd {
    #[command(subcommand)]
    pub command: JobSub,
}

#[derive(Subcommand, Debug)]
pub enum JobSub {
    Estimate(EstimateArgs),
    Submit(JobSubmitArgs),
    #[command(visible_alias = "ls")]
    List(JobListArgs),
    Get(JobGetArgs),
    Logs(JobLogsArgs),
    Events(JobRefArg),
    Cancel(JobCancelArgs),
    Retry(JobRetryArgs),
    Hold(JobRefArg),
    Release(JobRefArg),
    Priority(JobPriorityArgs),
    After(JobAfterArgs),
    #[command(visible_alias = "rm")]
    Delete(JobDeleteArgs),
    Wait(JobWaitArgs),
}

/// Every field of a job spec, as flags.
///
/// `-f` reads a whole spec from YAML or JSON (`-` is stdin); flags given as well override its
/// fields: maps (--env, --label) are merged key by key, lists (--secret, --volume, --after,
/// --arg) replace the file's list, and the command after `--` replaces its command.
#[derive(Args, Debug, Clone, Default)]
pub struct JobSpecArgs {
    /// Read the spec from a YAML or JSON file; `-` reads stdin.
    #[arg(short = 'f', long = "file", value_name = "FILE")]
    pub file: Option<String>,
    /// A name for people. Lowercase letters, digits and hyphens. Many jobs may share one.
    #[arg(long)]
    pub name: Option<String>,
    /// The image: ada/train:1 is in Quark's registry; ghcr.io/org/app:1 is pulled from there.
    #[arg(long)]
    pub image: Option<String>,
    /// CPU per worker: cores (2, 0.5) or millicores (500m).
    #[arg(long, value_name = "CPU")]
    pub cpu: Option<Cpu>,
    /// Memory per worker: 512Mi, 16Gi.
    #[arg(long, value_name = "SIZE")]
    pub memory: Option<Memory>,
    /// GPUs per worker.
    #[arg(long, value_name = "N")]
    pub gpu: Option<u32>,
    /// Identical workers that run in parallel; each gets QUARK_WORKER_INDEX. Default 1.
    #[arg(long, value_name = "N")]
    pub workers: Option<u32>,
    /// The longest it may run (30m, 2h, 1d). Also sizes the compute units reserved. Default: the platform's.
    #[arg(long, value_name = "DURATION")]
    pub max_runtime: Option<DurationSecs>,
    /// Retries of a failed attempt. Default: the platform's.
    #[arg(long, value_name = "N")]
    pub retries: Option<u32>,
    /// low, normal, high or urgent. Default normal; your policy caps it.
    #[arg(long, value_name = "PRIORITY")]
    pub priority: Option<Priority>,
    /// A job that must finish first, by id or name. Repeat for several.
    #[arg(long, value_name = "JOB")]
    pub after: Vec<String>,
    /// Start after the --after jobs succeeded (default) or merely finished.
    #[arg(long, value_enum, value_name = "POLICY")]
    pub after_policy: Option<AfterPolicyArg>,
    /// container (default) or native.
    #[arg(long, value_enum)]
    pub runtime: Option<RuntimeArg>,
    /// Run only on this node.
    #[arg(long)]
    pub node: Option<String>,
    /// Run only on nodes of this pool.
    #[arg(long)]
    pub pool: Option<String>,
    /// The working directory in the container. An absolute path.
    #[arg(long, value_name = "PATH")]
    pub working_dir: Option<String>,
    /// An environment variable, KEY=VALUE. Repeat for several. Not for secrets: use --secret.
    #[arg(long = "env", value_name = "KEY=VALUE")]
    pub env: Vec<String>,
    /// Read KEY=VALUE lines from a file (# comments allowed).
    #[arg(long = "env-file", value_name = "PATH")]
    pub env_file: Vec<PathBuf>,
    /// One of your secrets as an environment variable: NAME, or NAME:ENV_VAR.
    #[arg(long = "secret", value_name = "NAME[:ENV]")]
    pub secrets: Vec<String>,
    /// Mount a volume: NAME:/path, with :SIZE to create it at that size and :ro for read-only.
    #[arg(long = "volume", value_name = "NAME:PATH[:SIZE][:ro]")]
    pub volumes: Vec<String>,
    /// A label, KEY=VALUE. Repeat for several.
    #[arg(long = "label", value_name = "KEY=VALUE")]
    pub labels: Vec<String>,
    /// Quark scrapes Prometheus metrics from this port.
    #[arg(long, value_name = "PORT")]
    pub metrics_port: Option<u16>,
    /// The metrics path. Default /metrics.
    #[arg(long, value_name = "PATH", requires = "metrics_port")]
    pub metrics_path: Option<String>,
    /// Time between scrapes. Default 15s.
    #[arg(long, value_name = "DURATION", requires = "metrics_port")]
    pub metrics_interval: Option<DurationSecs>,
    /// An urgent job may stop this one; it then goes back in the queue.
    #[arg(long)]
    pub preemptible: bool,
    /// Group it under this pipeline name.
    #[arg(long)]
    pub pipeline: Option<String>,
    /// An argument for the image's entrypoint (replaces its default arguments). Repeat for several.
    #[arg(long = "arg", value_name = "ARG", allow_hyphen_values = true)]
    pub args: Vec<String>,
    /// The command to run, after `--`. Replaces the image's entrypoint.
    #[arg(last = true, value_name = "COMMAND")]
    pub command: Vec<String>,
}

/// Submit a job to the queue.
///
/// Prints the job: its id, its place in the queue and its compute-unit rate. Exit 0 means the
/// job was accepted, not that it succeeded; add --wait to wait for the outcome (exit 1 if it
/// fails) or --follow to stream its logs until it ends. --dry-run prints the estimate (rate,
/// most it can cost, both windows afterwards, when it would start, violations and suggestions)
/// and creates nothing.
#[derive(Args, Debug)]
#[command(
    after_help = "Examples:\n  quark job submit --name train --image ada/train:1 --cpu 4 --memory 16Gi --max-runtime 2h -- python train.py\n  quark job submit --name sweep --image ada/train:1 --cpu 2 --memory 8Gi --workers 4 --priority high\n  quark job submit --name eval --image ada/eval:1 --cpu 1 --memory 2Gi --after train --secret hf-token\n  quark job submit -f train.yaml --dry-run\n  quark job submit -f train.yaml --wait --timeout 3h\n\nSpec fields: quark explain job-spec · Exit codes: quark explain exit-codes"
)]
pub struct JobSubmitArgs {
    #[command(flatten)]
    pub spec: JobSpecArgs,
    /// Validate and estimate only; create nothing.
    #[arg(long)]
    pub dry_run: bool,
    /// Wait for the job to finish; exit 1 if it fails.
    #[arg(long, conflicts_with = "follow")]
    pub wait: bool,
    /// Stream the job's logs until it finishes; exit 1 if it fails.
    #[arg(long)]
    pub follow: bool,
    /// With --wait or --follow: give up after this long (exit 9).
    #[arg(long, value_name = "DURATION")]
    pub timeout: Option<DurationSecs>,
    #[command(flatten)]
    pub write: WriteArgs,
}

/// List jobs, newest first.
///
/// Your own jobs by default; --all shows everyone's (other people's come back without their
/// environment, secrets and command).
#[derive(Args, Debug, Clone, Default)]
#[command(
    after_help = "Examples:\n  quark job list\n  quark job list --state queued --state running\n  quark job list --state finished --limit 20\n  quark job list --name train -o name"
)]
pub struct JobListArgs {
    /// queued, starting, running, succeeded, failed, cancelled, timed_out, or active / finished. Repeat for several.
    #[arg(long, value_name = "STATE")]
    pub state: Vec<String>,
    /// Only jobs with this name.
    #[arg(long)]
    pub name: Option<String>,
    /// Only jobs of this pipeline.
    #[arg(long)]
    pub pipeline: Option<String>,
    /// Another user's jobs (admins).
    #[arg(long)]
    pub user: Option<String>,
    /// Everyone's jobs.
    #[arg(long)]
    pub all: bool,
    #[command(flatten)]
    pub list: ListArgs,
}

/// Show one job.
#[derive(Args, Debug)]
#[command(after_help = "Examples:\n  quark job get j-4kz7n2qf8m\n  quark job get train --json")]
pub struct JobGetArgs {
    /// The job's id, or a name only one of your jobs has.
    pub job: String,
}

#[derive(Args, Debug, Clone)]
pub struct JobRefArg {
    /// The job's id, or a name only one of your jobs has.
    pub job: String,
}

/// Print a job's logs.
///
/// Logs are text and stay text with --json. With more than one worker each line starts with
/// [w0], [w1], ... --follow keeps the stream open until the job ends, then exits with the job's
/// outcome (1 if it failed).
#[derive(Args, Debug)]
#[command(
    after_help = "Examples:\n  quark job logs train\n  quark job logs j-4kz7n2qf8m --tail 200 --since 15m\n  quark job logs train --follow\n  quark job logs train --worker 1 --attempt 2 --timestamps"
)]
pub struct JobLogsArgs {
    pub job: String,
    /// Keep streaming until the job ends.
    #[arg(short = 'f', long)]
    pub follow: bool,
    /// Only the last N lines.
    #[arg(long, value_name = "N")]
    pub tail: Option<u64>,
    /// Only lines from this long ago, like 15m.
    #[arg(long, value_name = "DURATION")]
    pub since: Option<DurationSecs>,
    /// Only this worker (0, 1, ...). Default: all.
    #[arg(long, value_name = "N")]
    pub worker: Option<u32>,
    /// This attempt (1, 2, ...). Default: the latest.
    #[arg(long, value_name = "N")]
    pub attempt: Option<u32>,
    /// Prefix each line with its time.
    #[arg(long)]
    pub timestamps: bool,
}

/// Cancel a job. Its pods stop; what it used so far is charged.
///
/// Cancelling a job that already finished changes nothing and is not an error.
#[derive(Args, Debug)]
#[command(after_help = "Examples:\n  quark job cancel j-4kz7n2qf8m --yes")]
pub struct JobCancelArgs {
    pub job: String,
    #[command(flatten)]
    pub yes: YesArgs,
}

/// Submit a finished job again as a new job with the same spec.
#[derive(Args, Debug)]
#[command(after_help = "Examples:\n  quark job retry j-4kz7n2qf8m\n  quark job retry train --wait")]
pub struct JobRetryArgs {
    pub job: String,
    /// Estimate the new attempt without submitting it.
    #[arg(long, conflicts_with = "wait")]
    pub dry_run: bool,
    /// Wait for the new job to finish; exit 1 if it fails.
    #[arg(long)]
    pub wait: bool,
    /// With --wait: give up after this long (exit 9).
    #[arg(long, value_name = "DURATION")]
    pub timeout: Option<DurationSecs>,
    #[command(flatten)]
    pub write: WriteArgs,
}

/// Change a queued job's priority. Raising it is checked against your policy.
#[derive(Args, Debug)]
#[command(
    after_help = "Examples:\n  quark job priority train high\n  quark job priority j-4kz7n2qf8m urgent"
)]
pub struct JobPriorityArgs {
    pub job: String,
    /// low, normal, high or urgent.
    pub priority: Priority,
}

/// Set which jobs a queued job waits for. Replaces the list.
#[derive(Args, Debug)]
#[command(
    after_help = "Examples:\n  quark job after eval j-4kz7n2qf8m j-7mmq2c0dx1\n  quark job after eval --clear"
)]
pub struct JobAfterArgs {
    pub job: String,
    /// Jobs to wait for, by id or name.
    #[arg(required_unless_present = "clear")]
    pub after: Vec<String>,
    /// Wait for nothing.
    #[arg(long, conflicts_with = "after")]
    pub clear: bool,
}

/// Delete a finished job's record and its logs.
#[derive(Args, Debug)]
#[command(after_help = "Examples:\n  quark job delete j-4kz7n2qf8m --yes")]
pub struct JobDeleteArgs {
    pub job: String,
    #[command(flatten)]
    pub yes: YesArgs,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum JobWaitTarget {
    /// Admitted: resources and compute units reserved.
    Starting,
    /// Its workers started.
    Running,
    /// Ended, however (the default).
    Finished,
}

/// Wait until a job finishes, or reaches a given state.
///
/// Exit 0 when it succeeded (or reached --until), 1 when it ended badly (the reason is on
/// stderr, the job on stdout), 9 when --timeout passed first. Waiting never cancels anything.
#[derive(Args, Debug)]
#[command(
    after_help = "Examples:\n  quark job wait j-4kz7n2qf8m\n  quark job wait train --until running --timeout 30m\n  quark job wait train --timeout 2h --json"
)]
pub struct JobWaitArgs {
    pub job: String,
    /// starting, running or finished (default).
    #[arg(long, value_enum, value_name = "STATE")]
    pub until: Option<JobWaitTarget>,
    #[command(flatten)]
    pub wait: WaitArgs,
}

/// Show the queue: what runs, and what waits in the order it will start.
///
/// Each waiting job has a reason code (capacity, quota, dependency, concurrency, behind, held,
/// preempted, node_lost) and, when it can be worked out, an estimated start.
/// `quark explain queue` says what each reason means and what to do about it.
#[derive(Args, Debug)]
#[command(after_help = "Examples:\n  quark queue\n  quark queue --pool gpu --json")]
pub struct QueueArgs {
    /// Only this node pool.
    #[arg(long)]
    pub pool: Option<String>,
}

/// Estimate what a job would cost and when it would start, without submitting it.
///
/// Takes the same flags as `quark job submit`. --compare tries several shapes at once and puts
/// them side by side (rate, most it can cost, estimated start, whether it fits now and within
/// your limits): this is how to pick a shape. Each --compare is a comma-separated list of
/// overrides of the base spec: cpu, memory, gpu, workers, max_runtime, priority, pool, node.
#[derive(Args, Debug)]
#[command(
    after_help = "Examples:\n  quark estimate --name train --image ada/train:1 --cpu 4 --memory 16Gi --max-runtime 2h\n  quark estimate -f train.yaml --compare cpu=2,memory=8Gi --compare cpu=4,memory=16Gi --compare cpu=8,memory=32Gi\n  quark estimate -f train.yaml --compare workers=1 --compare workers=2 --compare workers=4 --json\n\nHow estimates work: quark explain compute-units"
)]
pub struct EstimateArgs {
    #[command(flatten)]
    pub spec: JobSpecArgs,
    /// A shape to compare, like cpu=4,memory=16Gi,workers=2. Repeat for several.
    #[arg(long, value_name = "OVERRIDES")]
    pub compare: Vec<String>,
}

// ---------------------------------------------------------------------------------------------
// Services
// ---------------------------------------------------------------------------------------------

/// Create, expose and run services: workloads that keep running and answer HTTP.
///
/// A service is temporary unless --persistent: it gets a lifetime (--ttl, default the
/// platform's, one hour) and is removed when it runs out; extend it with `quark service extend`.
/// A private URL needs a gateway address pattern or free port. `expose --public` publishes on a
/// public hostname. Access is quark (signed-in users), password (from one of your secrets) or
/// open. A service is named by its id (s-...) or its name.
#[derive(Args, Debug)]
#[command(
    after_help = "Examples:\n  quark service create --name demo --image ada/demo:1 --port 8080 --cpu 1 --memory 1Gi --ttl 2h --wait\n  printf '%s' \"$PW\" | quark service expose demo --public --access password --password-stdin\n  quark service url demo\n  quark service stop demo\n  quark service delete demo --yes\n\nSpec fields: quark explain service-spec · Access modes: quark explain access"
)]
pub struct ServiceCmd {
    #[command(subcommand)]
    pub command: ServiceSub,
}

#[derive(Subcommand, Debug)]
pub enum ServiceSub {
    Create(ServiceCreateArgs),
    #[command(visible_alias = "ls")]
    List(ServiceListArgs),
    Get(ServiceRefArg),
    Logs(ServiceLogsArgs),
    Events(ServiceRefArg),
    Update(ServiceUpdateArgs),
    Scale(ServiceScaleArgs),
    Stop(ServiceRefArg),
    Start(ServiceRefArg),
    Restart(ServiceRefArg),
    Extend(ServiceExtendArgs),
    Expose(ServiceExposeArgs),
    Url(ServiceUrlArgs),
    Wait(ServiceWaitArgs),
    #[command(visible_alias = "rm")]
    Delete(ServiceDeleteArgs),
}

/// Every field of a service spec, as flags. `-f` and flags combine as for jobs.
#[derive(Args, Debug, Clone, Default)]
pub struct ServiceSpecArgs {
    /// Read the spec from a YAML or JSON file; `-` reads stdin.
    #[arg(short = 'f', long = "file", value_name = "FILE")]
    pub file: Option<String>,
    /// Unique among your services; part of its hostname, <name>-<you>.
    #[arg(long)]
    pub name: Option<String>,
    /// The image: ada/demo:1 is in Quark's registry; ghcr.io/org/app:1 is pulled from there.
    #[arg(long)]
    pub image: Option<String>,
    /// The port the container serves HTTP on.
    #[arg(long)]
    pub port: Option<u16>,
    /// Replicas. Default 1.
    #[arg(long, value_name = "N")]
    pub replicas: Option<u32>,
    /// CPU per replica.
    #[arg(long, value_name = "CPU")]
    pub cpu: Option<Cpu>,
    /// Memory per replica.
    #[arg(long, value_name = "SIZE")]
    pub memory: Option<Memory>,
    /// GPUs per replica.
    #[arg(long, value_name = "N")]
    pub gpu: Option<u32>,
    /// Keep it until deleted. Needs the persistent_services permission.
    #[arg(long, conflicts_with = "ttl")]
    pub persistent: bool,
    /// How long a temporary service lives, like 2h. Default: the platform's (1h).
    #[arg(long, value_name = "DURATION")]
    pub ttl: Option<DurationSecs>,
    /// Also publish it on a public hostname under an integration's domain.
    #[arg(long)]
    pub public: bool,
    /// The public hostname to use instead of <name>-<you>.<domain>.
    #[arg(long, requires = "public")]
    pub hostname: Option<String>,
    /// Who may open it: quark (default), password or open.
    #[arg(long, value_enum)]
    pub access: Option<AccessArg>,
    /// With --access quark: another user who may open it. Repeat for several.
    #[arg(long = "allow-user", value_name = "USERNAME")]
    pub allow_users: Vec<String>,
    /// With --access password: the secret that holds the password.
    #[arg(long, value_name = "SECRET")]
    pub password_secret: Option<String>,
    /// A path that answers 2xx when a replica is ready, like /healthz.
    #[arg(long, value_name = "PATH")]
    pub health_path: Option<String>,
    /// An environment variable, KEY=VALUE. Repeat for several. Not for secrets: use --secret.
    #[arg(long = "env", value_name = "KEY=VALUE")]
    pub env: Vec<String>,
    /// Read KEY=VALUE lines from a file (# comments allowed).
    #[arg(long = "env-file", value_name = "PATH")]
    pub env_file: Vec<PathBuf>,
    /// One of your secrets as an environment variable: NAME, or NAME:ENV_VAR.
    #[arg(long = "secret", value_name = "NAME[:ENV]")]
    pub secrets: Vec<String>,
    /// Mount a volume: NAME:/path, with :SIZE to create it at that size and :ro for read-only.
    #[arg(long = "volume", value_name = "NAME:PATH[:SIZE][:ro]")]
    pub volumes: Vec<String>,
    /// A label, KEY=VALUE. Repeat for several.
    #[arg(long = "label", value_name = "KEY=VALUE")]
    pub labels: Vec<String>,
    /// Quark scrapes Prometheus metrics from this port.
    #[arg(long, value_name = "PORT")]
    pub metrics_port: Option<u16>,
    /// The metrics path. Default /metrics.
    #[arg(long, value_name = "PATH", requires = "metrics_port")]
    pub metrics_path: Option<String>,
    /// Time between scrapes. Default 15s.
    #[arg(long, value_name = "DURATION", requires = "metrics_port")]
    pub metrics_interval: Option<DurationSecs>,
    /// Run only on this node.
    #[arg(long)]
    pub node: Option<String>,
    /// Run only on nodes of this pool.
    #[arg(long)]
    pub pool: Option<String>,
    /// Group it under this pipeline name.
    #[arg(long)]
    pub pipeline: Option<String>,
    /// An argument for the image's entrypoint (replaces its default arguments). Repeat for several.
    #[arg(long = "arg", value_name = "ARG", allow_hyphen_values = true)]
    pub args: Vec<String>,
    /// The command to run, after `--`. Replaces the image's entrypoint.
    #[arg(last = true, value_name = "COMMAND")]
    pub command: Vec<String>,
}

/// Create a service.
///
/// Prints the service with its URLs. --dry-run prints the estimate and creates nothing. --wait
/// waits until every replica is ready (exit 1 if it fails).
#[derive(Args, Debug)]
#[command(
    after_help = "Examples:\n  quark service create --name demo --image ada/demo:1 --port 8080 --cpu 1 --memory 1Gi\n  quark service create --name api --image ada/api:3 --port 8000 --cpu 2 --memory 4Gi --persistent --health-path /healthz\n  quark service create -f service.yaml --dry-run"
)]
pub struct ServiceCreateArgs {
    #[command(flatten)]
    pub spec: ServiceSpecArgs,
    /// Validate and estimate only; create nothing.
    #[arg(long)]
    pub dry_run: bool,
    /// Wait until it is running.
    #[arg(long)]
    pub wait: bool,
    /// With --wait: give up after this long (exit 9).
    #[arg(long, value_name = "DURATION")]
    pub timeout: Option<DurationSecs>,
    #[command(flatten)]
    pub write: WriteArgs,
}

/// List services.
#[derive(Args, Debug, Clone)]
#[command(
    after_help = "Examples:\n  quark service list\n  quark service list --state running -o name"
)]
pub struct ServiceListArgs {
    /// deploying, running, degraded, stopped, suspended, expired or failed.
    #[arg(long, value_name = "STATE")]
    pub state: Vec<String>,
    /// Only services of this pipeline.
    #[arg(long)]
    pub pipeline: Option<String>,
    /// Another user's services (admins).
    #[arg(long)]
    pub user: Option<String>,
    /// Everyone's services.
    #[arg(long)]
    pub all: bool,
    #[command(flatten)]
    pub list: ListArgs,
}

#[derive(Args, Debug, Clone)]
pub struct ServiceRefArg {
    /// The service's id or name.
    pub service: String,
}

/// Print a service's logs.
#[derive(Args, Debug)]
#[command(
    after_help = "Examples:\n  quark service logs demo --tail 100\n  quark service logs demo --follow --replica 0"
)]
pub struct ServiceLogsArgs {
    pub service: String,
    /// Keep streaming until interrupted.
    #[arg(short = 'f', long)]
    pub follow: bool,
    /// Only the last N lines.
    #[arg(long, value_name = "N")]
    pub tail: Option<u64>,
    /// Only lines from this long ago, like 15m.
    #[arg(long, value_name = "DURATION")]
    pub since: Option<DurationSecs>,
    /// Only this replica (0, 1, ...).
    #[arg(long, value_name = "N")]
    pub replica: Option<u32>,
    /// Prefix each line with its time.
    #[arg(long)]
    pub timestamps: bool,
}

/// Change a service. A new image, resources or environment rolls the replicas.
///
/// --env adds or changes variables and keeps the others; --unset-env removes one. Resources not
/// given keep their current value.
#[derive(Args, Debug)]
#[command(
    after_help = "Examples:\n  quark service update demo --image ada/demo:2\n  quark service update demo --memory 2Gi --env LOG_LEVEL=debug\n  quark service update demo --persistent"
)]
pub struct ServiceUpdateArgs {
    pub service: String,
    /// A new image; rolls the replicas.
    #[arg(long)]
    pub image: Option<String>,
    /// Replicas.
    #[arg(long, value_name = "N")]
    pub replicas: Option<u32>,
    /// CPU per replica.
    #[arg(long, value_name = "CPU")]
    pub cpu: Option<Cpu>,
    /// Memory per replica.
    #[arg(long, value_name = "SIZE")]
    pub memory: Option<Memory>,
    /// GPUs per replica.
    #[arg(long, value_name = "N")]
    pub gpu: Option<u32>,
    /// Add or change an environment variable, KEY=VALUE. Repeat for several.
    #[arg(long = "env", value_name = "KEY=VALUE")]
    pub env: Vec<String>,
    /// Remove an environment variable. Repeat for several.
    #[arg(long = "unset-env", value_name = "KEY")]
    pub unset_env: Vec<String>,
    /// Push the expiry this far from now.
    #[arg(long, value_name = "DURATION")]
    pub extend: Option<DurationSecs>,
    /// Keep it until deleted.
    #[arg(long, conflicts_with = "temporary")]
    pub persistent: bool,
    /// Make it temporary again.
    #[arg(long)]
    pub temporary: bool,
    /// Show the change and its estimate without making it.
    #[arg(long)]
    pub dry_run: bool,
}

/// Set a service's replica count.
#[derive(Args, Debug)]
#[command(after_help = "Examples:\n  quark service scale demo 3")]
pub struct ServiceScaleArgs {
    pub service: String,
    pub replicas: u32,
    /// Show the change and its estimate without making it.
    #[arg(long)]
    pub dry_run: bool,
}

/// Push a temporary service's expiry this far from now.
#[derive(Args, Debug)]
#[command(after_help = "Examples:\n  quark service extend demo 4h")]
pub struct ServiceExtendArgs {
    pub service: String,
    pub duration: DurationSecs,
}

/// Change how a service is reached: public or private, and who may open it.
///
/// With --access password the password lives in one of your secrets: name it with
/// --password-secret, or give the password on stdin with --password-stdin and it is stored in
/// the secret <service>-password (or --password-secret) first. It never touches the command
/// line.
#[derive(Args, Debug)]
#[command(
    after_help = "Examples:\n  quark service expose demo --public\n  printf '%s' \"$PW\" | quark service expose demo --public --access password --password-stdin\n  quark service expose demo --access quark --allow-user grace --allow-user linus\n  quark service expose demo --private"
)]
pub struct ServiceExposeArgs {
    pub service: String,
    /// Publish it on a public hostname.
    #[arg(long, conflicts_with = "private")]
    pub public: bool,
    /// Take it off its public hostname; it stays on the private gateway.
    #[arg(long)]
    pub private: bool,
    /// The public hostname to use instead of <name>-<you>.<domain>.
    #[arg(long, conflicts_with = "private")]
    pub hostname: Option<String>,
    /// Who may open it: quark, password or open.
    #[arg(long, value_enum)]
    pub access: Option<AccessArg>,
    /// With --access quark: another user who may open it. Repeat for several.
    #[arg(long = "allow-user", value_name = "USERNAME")]
    pub allow_users: Vec<String>,
    /// With --access password: the secret that holds the password.
    #[arg(long, value_name = "SECRET")]
    pub password_secret: Option<String>,
    /// Read the password from stdin and store it in a secret.
    #[arg(long)]
    pub password_stdin: bool,
    /// Show the change without making it.
    #[arg(long)]
    pub dry_run: bool,
}

/// Print a service's URLs, one per line.
#[derive(Args, Debug)]
#[command(after_help = "Examples:\n  quark service url demo\n  quark service url demo --public")]
pub struct ServiceUrlArgs {
    pub service: String,
    /// Only the public URL.
    #[arg(long, conflicts_with = "private")]
    pub public: bool,
    /// Only the private URL.
    #[arg(long)]
    pub private: bool,
}

/// Wait until a service is running (every replica ready).
///
/// Exit 0 when running, 1 when it failed, expired or was stopped, 9 on --timeout.
#[derive(Args, Debug)]
#[command(after_help = "Examples:\n  quark service wait demo --timeout 5m")]
pub struct ServiceWaitArgs {
    pub service: String,
    #[command(flatten)]
    pub wait: WaitArgs,
}

/// Delete a service.
#[derive(Args, Debug)]
#[command(after_help = "Examples:\n  quark service delete demo --yes")]
pub struct ServiceDeleteArgs {
    pub service: String,
    #[command(flatten)]
    pub yes: YesArgs,
}

// ---------------------------------------------------------------------------------------------
// Manifests and pipelines
// ---------------------------------------------------------------------------------------------

/// Apply a manifest: jobs, services, dashboards and controls, all or nothing.
///
/// In a manifest, jobs name each other in `after`, and dashboards and controls name its jobs and
/// services, by name. --dry-run prints the plan: each item's estimate, the total most it can
/// cost, the services' rate, and every violation with its field. --replace first cancels and
/// removes what an earlier apply of the same pipeline left unfinished. --wait waits for the
/// pipeline to finish (exit 1 if it fails).
#[derive(Args, Debug)]
#[command(
    after_help = "Examples:\n  quark apply -f pipeline.yaml --dry-run\n  quark apply -f pipeline.yaml\n  quark apply -f pipeline.yaml --replace --wait --timeout 6h\n  cat pipeline.json | quark apply -f -\n\nManifest fields: quark explain manifest"
)]
pub struct ApplyArgs {
    /// The manifest, YAML or JSON; `-` reads stdin.
    #[arg(short = 'f', long = "file", value_name = "FILE")]
    pub file: String,
    /// Validate and print the plan; create nothing.
    #[arg(long)]
    pub dry_run: bool,
    /// First cancel and remove what an earlier apply of this pipeline left unfinished.
    #[arg(long)]
    pub replace: bool,
    /// Wait for the pipeline to finish; exit 1 if it fails.
    #[arg(long)]
    pub wait: bool,
    /// With --wait: give up after this long (exit 9).
    #[arg(long, value_name = "DURATION")]
    pub timeout: Option<DurationSecs>,
    #[command(flatten)]
    pub write: WriteArgs,
}

/// List, watch and stop pipelines: what one manifest created.
#[derive(Args, Debug)]
#[command(
    after_help = "Examples:\n  quark pipeline list\n  quark pipeline get nightly\n  quark pipeline wait nightly --timeout 6h\n  quark pipeline cancel nightly --yes"
)]
pub struct PipelineCmd {
    #[command(subcommand)]
    pub command: PipelineSub,
}

#[derive(Subcommand, Debug)]
pub enum PipelineSub {
    /// List pipelines.
    #[command(visible_alias = "ls")]
    List(ListArgs),
    /// Show a pipeline with its jobs, services, dashboards and controls.
    Get(PipelineNameArg),
    /// Cancel a pipeline's unfinished jobs and stop its services.
    Cancel(PipelineYesArgs),
    /// Remove everything a pipeline created.
    #[command(visible_alias = "rm")]
    Delete(PipelineYesArgs),
    /// Wait until a pipeline finishes. Exit 0 succeeded, 1 failed or cancelled, 9 timeout.
    Wait(PipelineWaitArgs),
}

#[derive(Args, Debug)]
pub struct PipelineNameArg {
    pub name: String,
}

#[derive(Args, Debug)]
pub struct PipelineYesArgs {
    pub name: String,
    #[command(flatten)]
    pub yes: YesArgs,
}

#[derive(Args, Debug)]
pub struct PipelineWaitArgs {
    pub name: String,
    #[command(flatten)]
    pub wait: WaitArgs,
}

// ---------------------------------------------------------------------------------------------
// Images and the registry
// ---------------------------------------------------------------------------------------------

/// Push and manage images in Quark's registry.
///
/// Repositories are <owner>/<name>; you push to your own. In a spec, `image: ada/train:1` names
/// a tag here.
#[derive(Args, Debug)]
#[command(
    after_help = "Examples:\n  quark image push ada/train:1 --docker train:latest\n  quark image push ada/train:1 --from train.tar\n  quark image list\n  quark image tags ada/train\n  quark image retention ada/train --keep-last 5\n  quark image delete ada/train:old --yes"
)]
pub struct ImageCmd {
    #[command(subcommand)]
    pub command: ImageSub,
}

#[derive(Subcommand, Debug)]
pub enum ImageSub {
    Push(ImagePushArgs),
    #[command(visible_alias = "ls")]
    List(ImageListArgs),
    /// Show a repository.
    Get(ImageRepoArg),
    /// List a repository's tags, newest first.
    Tags(ImageRepoArg),
    /// Delete a tag (owner/name:tag) or a whole repository (owner/name).
    #[command(visible_alias = "rm")]
    Delete(ImageDeleteArgs),
    Retention(ImageRetentionArgs),
}

/// Push an image to Quark's registry, with no Docker daemon in the path of the bytes.
///
/// The source is a `docker save` or `podman save` archive, an OCI layout directory or archive
/// (--from), or a local Docker image (--docker, which runs `docker save` for you and streams it
/// to a temporary file). The command speaks the registry protocol itself: it checks which blobs
/// the registry has, mounts them from your other repositories when it can, uploads the rest in
/// chunks that resume after a failure (also across runs), verifies every digest, and pushes the
/// manifest and, for a multi-platform image, the index.
///
/// Before anything is uploaded, the image's platforms are compared with the cluster's node
/// architectures; an image no node can run is refused unless --force.
#[derive(Args, Debug)]
#[command(
    after_help = "Examples:\n  quark image push ada/train:1 --docker train:latest\n  docker save train:latest -o train.tar && quark image push ada/train:1 --from train.tar\n  quark image push ada/train:1 --from ./oci-layout\n  podman save --format oci-archive train -o train.tar && quark image push ada/train:1 --from train.tar\n\nThe JSON result: {\"reference\", \"repository\", \"tag\", \"digest\", \"media_type\", \"platforms\", \"size_bytes\", \"blobs\": {\"uploaded\", \"mounted\", \"existing\"}}"
)]
pub struct ImagePushArgs {
    /// Where to push: owner/name:tag (the tag defaults to latest). A registry host in front is allowed.
    pub reference: String,
    /// An image archive (docker save, podman save, OCI tar, optionally gzipped) or an OCI layout directory.
    #[arg(
        long,
        value_name = "PATH",
        conflicts_with = "docker",
        required_unless_present = "docker"
    )]
    pub from: Option<PathBuf>,
    /// A local Docker image to save and push, like train:latest.
    #[arg(long, value_name = "IMAGE")]
    pub docker: Option<String>,
    /// Push even if no node of the cluster can run the image's platforms.
    #[arg(long)]
    pub force: bool,
    /// Push to this registry address instead of the server's own (/v2/ on the server).
    #[arg(long, value_name = "URL")]
    pub registry: Option<String>,
    /// Also try to mount existing blobs from this repository. Repeat for several.
    #[arg(long = "mount-from", value_name = "REPOSITORY")]
    pub mount_from: Vec<String>,
    /// Upload chunk size. Default 16Mi.
    #[arg(long, value_name = "SIZE")]
    pub chunk_size: Option<Memory>,
}

/// List repositories.
#[derive(Args, Debug)]
#[command(after_help = "Examples:\n  quark image list\n  quark image list --user grace")]
pub struct ImageListArgs {
    /// Only this user's repositories.
    #[arg(long)]
    pub user: Option<String>,
    #[command(flatten)]
    pub list: ListArgs,
}

#[derive(Args, Debug)]
pub struct ImageRepoArg {
    /// owner/name
    pub repository: String,
}

#[derive(Args, Debug)]
pub struct ImageDeleteArgs {
    /// owner/name:tag, or owner/name for the whole repository.
    pub reference: String,
    #[command(flatten)]
    pub yes: YesArgs,
}

/// Show or set which tags of a repository are kept.
///
/// A tag is kept if any rule keeps it: the newest --keep-last, those pushed or pulled within
/// --keep-within, and those matching a --keep-tag pattern (* matches anything). Untagged images
/// go after --untagged-after. Tags in use are never removed. With no flags, prints the rule.
#[derive(Args, Debug)]
#[command(
    after_help = "Examples:\n  quark image retention ada/train\n  quark image retention ada/train --keep-last 5 --keep-within 14d --keep-tag 'release-*'\n  quark image retention ada/train --clear"
)]
pub struct ImageRetentionArgs {
    pub repository: String,
    /// Keep the N most recently pushed tags.
    #[arg(long, value_name = "N")]
    pub keep_last: Option<u32>,
    /// Keep tags pushed or pulled within this long, like 14d.
    #[arg(long, value_name = "DURATION")]
    pub keep_within: Option<DurationSecs>,
    /// Always keep tags matching this pattern (`*` matches anything). Repeat for several.
    #[arg(long = "keep-tag", value_name = "PATTERN")]
    pub keep_tags: Vec<String>,
    /// Remove images no tag points to after this long. Default 24h.
    #[arg(long, value_name = "DURATION")]
    pub untagged_after: Option<DurationSecs>,
    /// Remove the repository's own rule; the platform default applies.
    #[arg(long, conflicts_with_all = ["keep_last", "keep_within", "keep_tags", "untagged_after"])]
    pub clear: bool,
}

/// Registry storage, garbage collection, and docker login.
#[derive(Args, Debug)]
#[command(
    after_help = "Examples:\n  quark registry status\n  quark registry login\n  quark registry gc"
)]
pub struct RegistryCmd {
    #[command(subcommand)]
    pub command: RegistrySub,
}

#[derive(Subcommand, Debug)]
pub enum RegistrySub {
    /// Storage used, repositories, tags, and the last garbage collection.
    Status,
    /// Run garbage collection now (admins).
    Gc,
    Login(RegistryLoginArgs),
}

/// Configure `docker login` for Quark's registry with your token.
///
/// Runs `docker login <push host> --username <you> --password-stdin` and passes the token on
/// stdin, so it never appears in a process list. The token needs the registry scope.
#[derive(Args, Debug)]
#[command(after_help = "Examples:\n  quark registry login\n  quark registry login --dry-run")]
pub struct RegistryLoginArgs {
    /// Print the docker command instead of running it (the token is not printed).
    #[arg(long)]
    pub dry_run: bool,
}

// ---------------------------------------------------------------------------------------------
// Secrets and volumes
// ---------------------------------------------------------------------------------------------

/// Manage secrets: values workloads get as environment variables.
///
/// Values are write-only: set here, used by workloads, never read back. A value is read from
/// stdin (the default), a file, or an environment variable, never from the command line.
#[derive(Args, Debug)]
#[command(
    after_help = "Examples:\n  printf '%s' \"$HF_TOKEN\" | quark secret set hf-token\n  quark secret set tls-key --from-file key.pem\n  quark secret set api-key --from-env API_KEY\n  quark secret list\n  quark secret delete hf-token --yes"
)]
pub struct SecretCmd {
    #[command(subcommand)]
    pub command: SecretSub,
}

#[derive(Subcommand, Debug)]
pub enum SecretSub {
    /// Set a secret's value, creating it if needed.
    Set(SecretSetArgs),
    /// List secrets (names only) and what uses them.
    #[command(visible_alias = "ls")]
    List,
    #[command(visible_alias = "rm")]
    Delete(SecretDeleteArgs),
}

#[derive(Args, Debug)]
pub struct SecretSetArgs {
    pub name: String,
    /// Read the value from this file.
    #[arg(long, value_name = "PATH", conflicts_with = "from_env")]
    pub from_file: Option<PathBuf>,
    /// Read the value from this environment variable.
    #[arg(long, value_name = "VAR")]
    pub from_env: Option<String>,
    /// Keep a trailing newline read from stdin or a file (it is dropped by default).
    #[arg(long)]
    pub keep_newline: bool,
}

#[derive(Args, Debug)]
pub struct SecretDeleteArgs {
    pub name: String,
    #[command(flatten)]
    pub yes: YesArgs,
}

/// List and delete volumes. A volume is created the first time a spec mounts it.
#[derive(Args, Debug)]
#[command(after_help = "Examples:\n  quark volume list\n  quark volume delete scratch --yes")]
pub struct VolumeCmd {
    #[command(subcommand)]
    pub command: VolumeSub,
}

#[derive(Subcommand, Debug)]
pub enum VolumeSub {
    #[command(visible_alias = "ls")]
    List,
    /// Delete a volume and its data. Refused while it is mounted.
    #[command(visible_alias = "rm")]
    Delete(VolumeDeleteArgs),
}

#[derive(Args, Debug)]
pub struct VolumeDeleteArgs {
    pub name: String,
    #[command(flatten)]
    pub yes: YesArgs,
}

// ---------------------------------------------------------------------------------------------
// Dashboards, metrics, controls
// ---------------------------------------------------------------------------------------------

/// Create and open metrics dashboards.
///
/// A dashboard is a list of charts, each a PromQL query. $job, $service and $pipeline in a query
/// are replaced by the dashboard's target. Members' queries only see their own series.
#[derive(Args, Debug)]
#[command(
    after_help = "Examples:\n  quark dashboard create --name train --job train \\\n      --chart 'title=Loss;query=train_loss{quark_id=\"$job\"}' \\\n      --chart 'title=GPU;query=avg(gpu_utilization{quark_id=\"$job\"});kind=gauge;unit=percentunit'\n  quark dashboard create -f dashboard.yaml\n  quark dashboard url train\n\nFields: quark explain dashboards"
)]
pub struct DashboardCmd {
    #[command(subcommand)]
    pub command: DashboardSub,
}

#[derive(Subcommand, Debug)]
pub enum DashboardSub {
    Create(DashboardCreateArgs),
    #[command(visible_alias = "ls")]
    List,
    Get(DashboardRefArg),
    /// Replace a dashboard's spec from a file.
    Update(DashboardUpdateArgs),
    #[command(visible_alias = "rm")]
    Delete(DashboardDeleteArgs),
    /// Print the dashboard's address.
    Url(DashboardUrlArgs),
}

/// Create a dashboard from flags or a file.
#[derive(Args, Debug)]
pub struct DashboardCreateArgs {
    /// A DashboardSpec in YAML or JSON; `-` reads stdin.
    #[arg(short = 'f', long = "file", value_name = "FILE")]
    pub file: Option<String>,
    /// Unique among your dashboards.
    #[arg(long)]
    pub name: Option<String>,
    /// The heading people see. Default: the name.
    #[arg(long)]
    pub title: Option<String>,
    /// The job its $job stands for, by id or name.
    #[arg(long)]
    pub job: Option<String>,
    /// The service its $service stands for.
    #[arg(long)]
    pub service: Option<String>,
    /// The pipeline its $pipeline stands for.
    #[arg(long)]
    pub pipeline: Option<String>,
    /// A chart: title=...;query=...[;kind=timeseries|stat|gauge|bar|table][;unit=...][;legend=...][;width=1-24].
    #[arg(long = "chart", value_name = "CHART")]
    pub charts: Vec<String>,
    #[command(flatten)]
    pub write: WriteArgs,
}

#[derive(Args, Debug)]
pub struct DashboardRefArg {
    /// The dashboard's id or name.
    pub dashboard: String,
}

#[derive(Args, Debug)]
pub struct DashboardUpdateArgs {
    pub dashboard: String,
    /// The whole DashboardSpec in YAML or JSON; `-` reads stdin. It replaces the current one.
    #[arg(short = 'f', long = "file", value_name = "FILE")]
    pub file: String,
}

#[derive(Args, Debug)]
pub struct DashboardDeleteArgs {
    pub dashboard: String,
    #[command(flatten)]
    pub yes: YesArgs,
}

#[derive(Args, Debug)]
pub struct DashboardUrlArgs {
    pub dashboard: String,
    /// The embedded Grafana view instead of the dashboard page.
    #[arg(long)]
    pub embed: bool,
}

/// Query metrics with PromQL.
#[derive(Args, Debug)]
#[command(
    after_help = "Examples:\n  quark metrics query 'train_loss'\n  quark metrics query 'rate(requests_total[5m])' --since 1h --step 1m\n  quark metrics query 'up' --start 2026-01-01T00:00:00Z --end 2026-01-01T06:00:00Z --step 5m --json"
)]
pub struct MetricsCmd {
    #[command(subcommand)]
    pub command: MetricsSub,
}

#[derive(Subcommand, Debug)]
pub enum MetricsSub {
    Query(MetricsQueryArgs),
}

/// Run an instant query, or a range query with --since or --start/--end.
#[derive(Args, Debug)]
pub struct MetricsQueryArgs {
    pub query: String,
    /// A range query over the last DURATION.
    #[arg(long, value_name = "DURATION", conflicts_with_all = ["start", "end"])]
    pub since: Option<DurationSecs>,
    /// Range start, RFC 3339.
    #[arg(long, value_name = "TIME", requires = "end")]
    pub start: Option<chrono::DateTime<chrono::Utc>>,
    /// Range end, RFC 3339.
    #[arg(long, value_name = "TIME", requires = "start")]
    pub end: Option<chrono::DateTime<chrono::Utc>>,
    /// Seconds between points of a range query. Default: about 100 points.
    #[arg(long, value_name = "DURATION")]
    pub step: Option<DurationSecs>,
    /// The job that `$job` in the query stands for: its id, or your name for it.
    #[arg(long, value_name = "JOB")]
    pub job: Option<String>,
    /// The service that `$service` in the query stands for: its id, or your name for it.
    #[arg(long, value_name = "SERVICE")]
    pub service: Option<String>,
    /// The pipeline that `$pipeline` in the query stands for.
    #[arg(long, value_name = "PIPELINE")]
    pub pipeline: Option<String>,
}

/// Create control pages: buttons that start, stop or restart chosen jobs and services.
///
/// A control lets someone without a Quark account act on exactly those workloads and nothing
/// else. It is always behind Quark sign-in or a password.
#[derive(Args, Debug)]
#[command(
    after_help = "Examples:\n  quark control create --name demo-ctl --service demo --access password --password-secret demo-pw --public\n  quark control create --name train-ctl --job train --action start --action stop --action logs --ttl 1d\n  quark control url demo-ctl"
)]
pub struct ControlCmd {
    #[command(subcommand)]
    pub command: ControlSub,
}

#[derive(Subcommand, Debug)]
pub enum ControlSub {
    Create(ControlCreateArgs),
    #[command(visible_alias = "ls")]
    List(ControlListArgs),
    Get(ControlRefArg),
    #[command(visible_alias = "rm")]
    Delete(ControlDeleteArgs),
    /// Print the control page's URLs.
    Url(ControlRefArg),
}

#[derive(Args, Debug)]
pub struct ControlListArgs {
    /// Everyone's control pages (admins).
    #[arg(long)]
    pub all: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum ControlActionArg {
    Start,
    Stop,
    Restart,
    Logs,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum ControlAccessArg {
    Quark,
    Password,
}

/// Create a control page from flags or a file.
#[derive(Args, Debug)]
pub struct ControlCreateArgs {
    /// A ControlSpec in YAML or JSON; `-` reads stdin.
    #[arg(short = 'f', long = "file", value_name = "FILE")]
    pub file: Option<String>,
    /// Unique among your control pages.
    #[arg(long)]
    pub name: Option<String>,
    /// The heading people see. Default: the name.
    #[arg(long)]
    pub title: Option<String>,
    /// A job it acts on, by id or name. Repeat for several.
    #[arg(long = "job", value_name = "JOB")]
    pub jobs: Vec<String>,
    /// A service it acts on, by id or name. Repeat for several.
    #[arg(long = "service", value_name = "SERVICE")]
    pub services: Vec<String>,
    /// What its buttons may do. Default: everything that applies.
    #[arg(long = "action", value_enum, value_name = "ACTION")]
    pub actions: Vec<ControlActionArg>,
    /// quark (default) or password.
    #[arg(long, value_enum)]
    pub access: Option<ControlAccessArg>,
    /// With --access quark: another user who may use it. Repeat for several.
    #[arg(long = "allow-user", value_name = "USERNAME")]
    pub allow_users: Vec<String>,
    /// With --access password: the secret that holds the password.
    #[arg(long, value_name = "SECRET")]
    pub password_secret: Option<String>,
    /// Also publish it on a public hostname under an integration's domain.
    #[arg(long)]
    pub public: bool,
    /// The public hostname to use instead of the default.
    #[arg(long, requires = "public")]
    pub hostname: Option<String>,
    /// Remove the page after this long.
    #[arg(long, value_name = "DURATION")]
    pub ttl: Option<DurationSecs>,
    #[command(flatten)]
    pub write: WriteArgs,
}

#[derive(Args, Debug)]
pub struct ControlRefArg {
    /// The control's id or name.
    pub control: String,
}

#[derive(Args, Debug)]
pub struct ControlDeleteArgs {
    pub control: String,
    #[command(flatten)]
    pub yes: YesArgs,
}

// ---------------------------------------------------------------------------------------------
// Integrations, nodes, capacity, usage
// ---------------------------------------------------------------------------------------------

/// Connect domains so services can be published on public hostnames.
#[derive(Args, Debug)]
#[command(
    after_help = "Examples:\n  quark integration cloudflare add --name main --account-id 0123abcd --zone example.com --token-file cf.token\n  quark integration domain add --name main --domain apps.example.com --tunnel-token-file tunnel.token --platform\n  quark integration list\n  quark integration check int-4kz7n2qf8m\n  quark integration remove int-4kz7n2qf8m --yes"
)]
pub struct IntegrationCmd {
    #[command(subcommand)]
    pub command: IntegrationSub,
}

#[derive(Subcommand, Debug)]
pub enum IntegrationSub {
    #[command(visible_alias = "ls")]
    List,
    Get(IntegrationRefArg),
    /// Test it again: the token, the zone and the tunnel, or that the domain leads to Quark.
    Check(IntegrationRefArg),
    /// Remove an integration. A tunnel and DNS records Quark made for it go with it.
    #[command(visible_alias = "rm")]
    Remove(IntegrationRemoveArgs),
    Cloudflare(CloudflareCmd),
    Domain(DomainCmd),
}

#[derive(Args, Debug)]
pub struct IntegrationRefArg {
    pub id: String,
}

#[derive(Args, Debug)]
pub struct IntegrationRemoveArgs {
    pub id: String,
    #[command(flatten)]
    pub yes: YesArgs,
}

/// Cloudflare integrations.
#[derive(Args, Debug)]
pub struct CloudflareCmd {
    #[command(subcommand)]
    pub command: CloudflareSub,
}

#[derive(Subcommand, Debug)]
pub enum CloudflareSub {
    Add(CloudflareAddArgs),
}

/// Connect a Cloudflare zone. The API token is read from stdin, a file or a variable.
///
/// The token needs Cloudflare Tunnel edit for the account, and DNS edit and Zone read for the
/// zone. It is stored encrypted and never returned. Quark makes the tunnel, its routes and its
/// DNS records, and runs the tunnel's connector.
#[derive(Args, Debug)]
#[command(
    after_help = "Examples:\n  quark integration cloudflare add --name main --account-id 0123abcd --zone example.com --token-file cf.token\n  printf '%s' \"$CF_TOKEN\" | quark integration cloudflare add --name main --account-id 0123abcd --zone example.com --domain apps.example.com --platform"
)]
pub struct CloudflareAddArgs {
    /// What to call the integration.
    #[arg(long)]
    pub name: String,
    /// The Cloudflare account id (on the account's overview page).
    #[arg(long)]
    pub account_id: String,
    /// The zone (domain) its DNS records go in, like example.com.
    #[arg(long)]
    pub zone: String,
    /// Publish under this domain (the zone or a subdomain). Default: the zone.
    #[arg(long)]
    pub domain: Option<String>,
    /// For every user (admins). Default: your own.
    #[arg(long)]
    pub platform: bool,
    /// A file holding the API token. Without it or --token-env the token is read from stdin.
    #[arg(long, value_name = "PATH", conflicts_with = "token_env")]
    pub token_file: Option<PathBuf>,
    /// An environment variable holding the API token.
    #[arg(long, value_name = "VAR")]
    pub token_env: Option<String>,
    #[command(flatten)]
    pub write: WriteArgs,
}

/// Domains whose route to Quark is made outside it.
#[derive(Args, Debug)]
pub struct DomainCmd {
    #[command(subcommand)]
    pub command: DomainSub,
}

#[derive(Subcommand, Debug)]
pub enum DomainSub {
    Add(DomainAddArgs),
}

/// Publish services under a domain that already leads to Quark's public gateway.
///
/// For a tunnel, or any proxy, whose routes and DNS records are kept outside Quark: a wildcard
/// for the domain must lead to the gateway, and Quark changes nothing outside the cluster. Given
/// the tunnel's token, Quark runs the tunnel's connector itself. The token is stored encrypted
/// and never returned.
#[derive(Args, Debug)]
#[command(
    after_help = "Examples:\n  quark integration domain add --name main --domain apps.example.com --platform\n  quark integration domain add --name main --domain apps.example.com --tunnel-token-file tunnel.token --platform\n  printf '%s' \"$TUNNEL_TOKEN\" | quark integration domain add --name mine --domain ada.example.com --tunnel-token-stdin"
)]
pub struct DomainAddArgs {
    /// What to call the integration.
    #[arg(long)]
    pub name: String,
    /// The domain to publish under, like apps.example.com.
    #[arg(long)]
    pub domain: String,
    /// For every user (admins). Default: your own.
    #[arg(long)]
    pub platform: bool,
    /// A file holding the tunnel's token, for Quark to run the tunnel's connector.
    #[arg(long, value_name = "PATH", conflicts_with_all = ["tunnel_token_env", "tunnel_token_stdin"])]
    pub tunnel_token_file: Option<PathBuf>,
    /// An environment variable holding the tunnel's token.
    #[arg(long, value_name = "VAR", conflicts_with = "tunnel_token_stdin")]
    pub tunnel_token_env: Option<String>,
    /// Read the tunnel's token from stdin.
    #[arg(long)]
    pub tunnel_token_stdin: bool,
    #[command(flatten)]
    pub write: WriteArgs,
}

/// See and adjust the cluster's nodes.
#[derive(Args, Debug)]
#[command(
    after_help = "Examples:\n  quark node list\n  quark node get gpu-1\n  quark node set gpu-1 --pool gpu --reserve-cpu 2 --reserve-memory 4Gi\n  quark node set cpu-3 --schedulable false"
)]
pub struct NodeCmd {
    #[command(subcommand)]
    pub command: NodeSub,
}

#[derive(Subcommand, Debug)]
pub enum NodeSub {
    #[command(visible_alias = "ls")]
    List,
    Get(NodeRefArg),
    Set(NodeSetArgs),
}

#[derive(Args, Debug)]
pub struct NodeRefArg {
    pub name: String,
}

/// Change a node's pool, reserve, or whether Quark places new work there (admins).
#[derive(Args, Debug)]
pub struct NodeSetArgs {
    pub name: String,
    /// Put it in this pool. Policies can limit who uses a pool.
    #[arg(long)]
    pub pool: Option<String>,
    /// false drains it: running work stays, new work goes elsewhere.
    #[arg(long, value_name = "BOOL")]
    pub schedulable: Option<bool>,
    /// CPU held back from Quark on this node.
    #[arg(long, value_name = "CPU")]
    pub reserve_cpu: Option<Cpu>,
    /// Memory held back from Quark on this node.
    #[arg(long, value_name = "SIZE")]
    pub reserve_memory: Option<Memory>,
    /// GPUs held back from Quark on this node.
    #[arg(long, value_name = "N")]
    pub reserve_gpu: Option<u32>,
}

/// Show the platform's capacity: what is free, held and queued.
#[derive(Args, Debug)]
#[command(after_help = "Examples:\n  quark capacity\n  quark capacity --json")]
pub struct CapacityArgs {}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum UsageGroupArg {
    Total,
    User,
    Node,
    Kind,
    Workload,
}

/// Show compute-unit usage: yours, a user's, every user's or every node's.
///
/// Usage is the rate each workload was admitted with times how long it ran; reservations are
/// what running work has set aside. --by breaks usage down over time.
#[derive(Args, Debug)]
#[command(
    after_help = "Examples:\n  quark usage\n  quark usage --by kind --from 2026-01-01T00:00:00Z --step 1d\n  quark usage --users\n  quark usage --nodes\n  quark usage --user grace"
)]
pub struct UsageArgs {
    /// Another user's usage (admins).
    #[arg(long, conflicts_with_all = ["users", "nodes"])]
    pub user: Option<String>,
    /// Every user's usage (admins).
    #[arg(long, conflicts_with = "nodes")]
    pub users: bool,
    /// Every node's usage.
    #[arg(long)]
    pub nodes: bool,
    /// A time series grouped by total, user, node, kind or workload.
    #[arg(long, value_enum, value_name = "GROUP", conflicts_with_all = ["users", "nodes"])]
    pub by: Option<UsageGroupArg>,
    /// Series start, RFC 3339. Default: 7 days ago.
    #[arg(long, value_name = "TIME", requires = "by")]
    pub from: Option<chrono::DateTime<chrono::Utc>>,
    /// Series end, RFC 3339. Default: now.
    #[arg(long, value_name = "TIME", requires = "by")]
    pub to: Option<chrono::DateTime<chrono::Utc>>,
    /// Bucket size, at least 1h. Default 1d.
    #[arg(long, value_name = "DURATION", requires = "by")]
    pub step: Option<DurationSecs>,
}

// ---------------------------------------------------------------------------------------------
// Users, settings, audit
// ---------------------------------------------------------------------------------------------

/// Manage users and their policies (admins).
#[derive(Args, Debug)]
#[command(
    after_help = "Examples:\n  quark user create grace --role member\n  quark user policy set grace --max-priority urgent --cu-weekly 1000\n  quark user policy set linus --unlimited cu-monthly --allow native-runtime\n  quark user disable linus --yes\n\nPolicy fields: quark explain policy"
)]
pub struct UserCmd {
    #[command(subcommand)]
    pub command: UserSub,
}

#[derive(Subcommand, Debug)]
pub enum UserSub {
    #[command(visible_alias = "ls")]
    List(ListArgs),
    Create(UserCreateArgs),
    Get(UserRefArg),
    Update(UserUpdateArgs),
    /// Sign a user out everywhere and stop their work. Reversible with enable.
    Disable(UserYesArgs),
    Enable(UserRefArg),
    /// Delete a user. Refused while they have unfinished work unless --force.
    #[command(visible_alias = "rm")]
    Delete(UserDeleteArgs),
    /// Make a fresh invite link, ending earlier ones, and email it.
    Invite(UserInviteArgs),
    /// Every active user's name and role (anyone may read it).
    Directory,
    Policy(PolicyCmd),
    Avatar(AvatarCmd),
}

/// Set or remove a profile picture: your own, or anyone's for an admin.
#[derive(Args, Debug)]
#[command(
    after_help = "Examples:\n  quark user avatar set ./me.png\n  quark user avatar remove --yes\n  quark user avatar remove --user grace --yes"
)]
pub struct AvatarCmd {
    #[command(subcommand)]
    pub command: AvatarSub,
}

#[derive(Subcommand, Debug)]
pub enum AvatarSub {
    Set(AvatarSetArgs),
    #[command(visible_alias = "rm")]
    Remove(AvatarRemoveArgs),
}

#[derive(Args, Debug)]
pub struct AvatarSetArgs {
    /// A PNG, JPEG or WebP file of at most 512 KiB. A square picture shows best.
    pub file: PathBuf,
    /// Whose picture to set. Default: yours. Someone else's needs an admin.
    #[arg(long, value_name = "USERNAME")]
    pub user: Option<String>,
}

#[derive(Args, Debug)]
pub struct AvatarRemoveArgs {
    /// Whose picture to remove. Default: yours. Someone else's needs an admin.
    #[arg(long, value_name = "USERNAME")]
    pub user: Option<String>,
    #[command(flatten)]
    pub yes: YesArgs,
}

/// Create a user. Without a password the answer carries an invite link valid for 7 days.
#[derive(Args, Debug)]
pub struct UserCreateArgs {
    pub username: String,
    /// Their email address.
    #[arg(long)]
    pub email: Option<String>,
    /// Their name as people see it.
    #[arg(long)]
    pub display_name: Option<String>,
    /// admin, member (default) or viewer.
    #[arg(long, value_name = "ROLE")]
    pub role: Option<Role>,
    /// Read a password from stdin instead of sending an invite.
    #[arg(long)]
    pub password_stdin: bool,
    /// Do not email the invite link, even when the server sends email.
    #[arg(long)]
    pub no_email: bool,
    #[command(flatten)]
    pub write: WriteArgs,
}

#[derive(Args, Debug)]
pub struct UserInviteArgs {
    pub username: String,
    /// Do not email the link, even when the server sends email.
    #[arg(long)]
    pub no_email: bool,
}

#[derive(Args, Debug)]
pub struct UserRefArg {
    pub username: String,
}

#[derive(Args, Debug)]
pub struct UserYesArgs {
    pub username: String,
    #[command(flatten)]
    pub yes: YesArgs,
}

#[derive(Args, Debug)]
pub struct UserUpdateArgs {
    pub username: String,
    /// A new email address.
    #[arg(long)]
    pub email: Option<String>,
    /// A new display name.
    #[arg(long)]
    pub display_name: Option<String>,
    /// admin, member or viewer.
    #[arg(long, value_name = "ROLE")]
    pub role: Option<Role>,
}

#[derive(Args, Debug)]
pub struct UserDeleteArgs {
    pub username: String,
    /// Cancel and remove their unfinished jobs and live services first.
    #[arg(long)]
    pub force: bool,
    #[command(flatten)]
    pub yes: YesArgs,
}

/// A user's policy: their role's defaults with their own overrides.
#[derive(Args, Debug)]
pub struct PolicyCmd {
    #[command(subcommand)]
    pub command: PolicySub,
}

#[derive(Subcommand, Debug)]
pub enum PolicySub {
    /// Show the effective policy and which fields are overridden.
    Get(UserRefArg),
    Set(PolicySetArgs),
}

/// Override single policy fields for one user.
///
/// Fields not named keep their current override (or the role default). --unlimited lifts a
/// limit that can be lifted (cu-weekly, cu-monthly, registry-quota, pools); --inherit drops an
/// override so the role default applies again; --reset drops them all.
#[derive(Args, Debug, Clone, Default)]
#[command(
    after_help = "Examples:\n  quark user policy set grace --max-priority urgent --max-gpu 4 --cu-weekly 1000\n  quark user policy set grace --allow public-services --deny native-runtime\n  quark user policy set grace --unlimited cu-monthly --inherit max-cpu\n  quark user policy set grace --pools gpu,cpu"
)]
pub struct PolicySetArgs {
    pub username: String,
    /// Grant a permission: submit-jobs, preempt, native-runtime, create-services,
    /// persistent-services, public-services, push-images, manage-dashboards, own-integrations.
    #[arg(long = "allow", value_name = "PERMISSION")]
    pub allow: Vec<String>,
    /// Take a permission away. Same names as --allow.
    #[arg(long = "deny", value_name = "PERMISSION")]
    pub deny: Vec<String>,
    /// The highest priority they may use: low, normal, high or urgent.
    #[arg(long, value_name = "PRIORITY")]
    pub max_priority: Option<Priority>,
    /// CPU per worker or replica.
    #[arg(long, value_name = "CPU")]
    pub max_cpu: Option<Cpu>,
    /// Memory per worker or replica.
    #[arg(long, value_name = "SIZE")]
    pub max_memory: Option<Memory>,
    /// GPUs per worker or replica.
    #[arg(long, value_name = "N")]
    pub max_gpu: Option<u32>,
    /// Workers per job.
    #[arg(long, value_name = "N")]
    pub max_workers: Option<u32>,
    /// Replicas per service.
    #[arg(long, value_name = "N")]
    pub max_replicas: Option<u32>,
    /// A job's longest max_runtime.
    #[arg(long, value_name = "DURATION")]
    pub max_runtime: Option<DurationSecs>,
    /// A temporary service's longest ttl.
    #[arg(long, value_name = "DURATION")]
    pub max_temporary_ttl: Option<DurationSecs>,
    /// Jobs running at once.
    #[arg(long, value_name = "N")]
    pub max_running_jobs: Option<u32>,
    /// Jobs waiting in the queue at once.
    #[arg(long, value_name = "N")]
    pub max_queued_jobs: Option<u32>,
    /// Services at once.
    #[arg(long, value_name = "N")]
    pub max_services: Option<u32>,
    /// Node pools their work may use, comma-separated.
    #[arg(long, value_name = "POOLS", value_delimiter = ',')]
    pub pools: Option<Vec<String>>,
    /// Compute units per week.
    #[arg(long, value_name = "CU")]
    pub cu_weekly: Option<f64>,
    /// Compute units per month.
    #[arg(long, value_name = "CU")]
    pub cu_monthly: Option<f64>,
    /// Total size of their images.
    #[arg(long, value_name = "SIZE")]
    pub registry_quota: Option<Memory>,
    /// Lift a limit: cu-weekly, cu-monthly, registry-quota or pools.
    #[arg(long, value_name = "FIELD")]
    pub unlimited: Vec<String>,
    /// Drop an override so the role default applies. Any field name.
    #[arg(long, value_name = "FIELD")]
    pub inherit: Vec<String>,
    /// Drop every override first.
    #[arg(long)]
    pub reset: bool,
    /// Show the result without saving it.
    #[arg(long)]
    pub dry_run: bool,
}

/// Read and change platform settings (admins change them).
///
/// Settings hold the compute-unit weights, each role's default policy, the queue's behaviour
/// and the defaults for specs. `set` changes single fields by path; `edit` opens the whole
/// document in $EDITOR.
#[derive(Args, Debug)]
#[command(
    after_help = "Examples:\n  quark settings get\n  quark settings set queue.backfill=false defaults.job_max_runtime=8h\n  quark settings set roles.member.cu_weekly=800\n  quark settings set -f settings.yaml\n  quark settings edit\n\nFields: quark explain settings"
)]
pub struct SettingsCmd {
    #[command(subcommand)]
    pub command: SettingsSub,
}

#[derive(Subcommand, Debug)]
pub enum SettingsSub {
    Get,
    Set(SettingsSetArgs),
    Edit(SettingsEditArgs),
    Email(EmailCmd),
}

/// How the server sends email: show, set, test or turn off (admins only).
///
/// Email carries invite links, password resets and confirmations of a new address. When the
/// server's environment configures it (QUARK_MAIL_*), these settings are read-only. Secrets are
/// read from a file, a named environment variable or stdin, never from the command line, and
/// never shown again.
#[derive(Args, Debug)]
#[command(
    after_help = "Examples:\n  quark settings email\n  quark settings email set ses --from 'Quark <noreply@example.com>' --region eu-west-1 --access-key-id AKIAIOSFODNN7EXAMPLE --secret-file ses.key\n  printf '%s' \"$SMTP_PASSWORD\" | quark settings email set smtp --from noreply@example.com --host smtp.example.com --username quark --password-stdin\n  quark settings email test\n  quark settings email off --yes"
)]
pub struct EmailCmd {
    #[command(subcommand)]
    pub command: Option<EmailSub>,
}

#[derive(Subcommand, Debug)]
pub enum EmailSub {
    /// Show how email is sent, and who set it. Never a secret.
    Get,
    /// Send email through Amazon SES or an SMTP server.
    Set(EmailSetCmd),
    /// Send a test email to your own address.
    Test,
    /// Stop sending email. Links are still shown to copy by hand.
    Off(YesArgs),
}

#[derive(Args, Debug)]
pub struct EmailSetCmd {
    #[command(subcommand)]
    pub provider: EmailProvider,
}

#[derive(Subcommand, Debug)]
pub enum EmailProvider {
    /// Amazon SES, through its SMTP interface. Needs a verified identity and an IAM user allowed
    /// ses:SendRawEmail on it.
    Ses(EmailSesArgs),
    /// Any SMTP server.
    Smtp(EmailSmtpArgs),
}

/// Where a secret comes from. With none of these, the secret saved before is kept.
#[derive(Args, Debug, Default)]
pub struct SecretSource {
    /// A file holding the secret.
    #[arg(long = "secret-file", value_name = "PATH", conflicts_with_all = ["secret_env", "secret_stdin"])]
    pub secret_file: Option<PathBuf>,
    /// An environment variable holding the secret.
    #[arg(
        long = "secret-env",
        value_name = "VAR",
        conflicts_with = "secret_stdin"
    )]
    pub secret_env: Option<String>,
    /// Read the secret from stdin.
    #[arg(long = "secret-stdin")]
    pub secret_stdin: bool,
}

#[derive(Args, Debug)]
pub struct EmailSesArgs {
    /// The address mail comes from, which may carry a name: 'Quark <noreply@example.com>'.
    #[arg(long)]
    pub from: String,
    /// The region of the verified identity, like eu-west-1.
    #[arg(long)]
    pub region: String,
    /// The IAM user's access key ID.
    #[arg(long)]
    pub access_key_id: String,
    /// 465 (TLS, the default) or 587 (STARTTLS).
    #[arg(long, default_value_t = 465)]
    pub port: u16,
    #[command(flatten)]
    pub secret: SecretSource,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum SmtpSecurityArg {
    Tls,
    Starttls,
    None,
}

#[derive(Args, Debug)]
pub struct EmailSmtpArgs {
    /// The address mail comes from, which may carry a name: 'Quark <noreply@example.com>'.
    #[arg(long)]
    pub from: String,
    /// The SMTP server's host name.
    #[arg(long)]
    pub host: String,
    /// The port: 587 by default, 465 for --security tls.
    #[arg(long)]
    pub port: Option<u16>,
    /// starttls (default), tls, or none for a relay on a trusted network.
    #[arg(long, value_enum, default_value = "starttls")]
    pub security: SmtpSecurityArg,
    /// The login, if the server wants one.
    #[arg(long, default_value = "")]
    pub username: String,
    /// The password: --password-file, --password-env or --password-stdin.
    #[arg(long = "password-file", value_name = "PATH", conflicts_with_all = ["password_env", "password_stdin"])]
    pub password_file: Option<PathBuf>,
    /// An environment variable holding the password.
    #[arg(
        long = "password-env",
        value_name = "VAR",
        conflicts_with = "password_stdin"
    )]
    pub password_env: Option<String>,
    /// Read the password from stdin.
    #[arg(long = "password-stdin")]
    pub password_stdin: bool,
}

/// Change settings by path (KEY=VALUE, values read as YAML), or replace them from a file.
#[derive(Args, Debug)]
pub struct SettingsSetArgs {
    /// Like queue.backfill=false or cu.gpu=12.
    #[arg(value_name = "KEY=VALUE", required_unless_present = "file")]
    pub pairs: Vec<String>,
    /// Replace the whole document from YAML or JSON; `-` reads stdin.
    #[arg(
        short = 'f',
        long = "file",
        value_name = "FILE",
        conflicts_with = "pairs"
    )]
    pub file: Option<String>,
    /// Show the result without saving it.
    #[arg(long)]
    pub dry_run: bool,
}

/// Edit the settings in $EDITOR and save them. Needs a terminal.
#[derive(Args, Debug)]
pub struct SettingsEditArgs {}

/// Read the audit log: who did what to what.
///
/// Members see their own actions; admins see everyone's.
#[derive(Args, Debug)]
#[command(
    after_help = "Examples:\n  quark audit --limit 20\n  quark audit --actor grace --action job.submit --since 2026-01-01T00:00:00Z"
)]
pub struct AuditArgs {
    /// Only what this user did (`system` for the platform itself).
    #[arg(long)]
    pub actor: Option<String>,
    /// Only this action, like job.submit or user.policy.
    #[arg(long)]
    pub action: Option<String>,
    /// Only what was done to this, like j-4kz7n2qf8m or a username.
    #[arg(long)]
    pub target: Option<String>,
    /// From this time, RFC 3339 like 2026-01-01T00:00:00Z.
    #[arg(long, value_name = "TIME")]
    pub since: Option<chrono::DateTime<chrono::Utc>>,
    /// Up to this time, RFC 3339.
    #[arg(long, value_name = "TIME")]
    pub until: Option<chrono::DateTime<chrono::Utc>>,
    #[command(flatten)]
    pub list: ListArgs,
}

/// Follow the change stream: one JSON object per line, whatever the output format.
///
/// Each line says what changed ({"topic", "id", "owner"}), not its new state; fetch it again to
/// see that. Reconnects by itself until interrupted.
#[derive(Args, Debug)]
#[command(after_help = "Examples:\n  quark events\n  quark events --topic jobs --topic services")]
pub struct EventsArgs {
    /// Only these topics: jobs, services, pipelines, queue, nodes, users, images, registry,
    /// secrets, volumes, dashboards, integrations, controls, routes, settings.
    #[arg(long, value_name = "TOPIC")]
    pub topic: Vec<String>,
    /// Stop after this many events.
    #[arg(long, value_name = "N")]
    pub count: Option<u64>,
}

/// Send an authenticated request to any API route and print the answer, like `gh api`.
///
/// The path is under /api/v1 unless it starts with /api/, /v2/, /healthz or /readyz. The body
/// comes from --input (a file, or - for stdin) or from --field pairs. Failures exit like every
/// other command.
#[derive(Args, Debug)]
#[command(
    after_help = "Examples:\n  quark api GET /queue\n  quark api GET /jobs --query state=running --query limit=10\n  quark api POST /estimate --input spec.json\n  quark api PATCH /jobs/j-4kz7n2qf8m --field priority=high\n  quark api GET /healthz"
)]
pub struct ApiArgs {
    /// GET, POST, PUT, PATCH or DELETE.
    pub method: String,
    pub path: String,
    /// A query parameter, key=value. Repeat for several.
    #[arg(short = 'q', long = "query", value_name = "KEY=VALUE")]
    pub query: Vec<String>,
    /// A JSON body field, key=value (the value is read as YAML: numbers, true, null). Repeat for several.
    #[arg(
        short = 'F',
        long = "field",
        value_name = "KEY=VALUE",
        conflicts_with = "input"
    )]
    pub fields: Vec<String>,
    /// The body from a file, or - for stdin.
    #[arg(long, value_name = "FILE")]
    pub input: Option<String>,
    /// A header, Name: value. Repeat for several.
    #[arg(short = 'H', long = "header", value_name = "HEADER")]
    pub headers: Vec<String>,
    /// Print the status line and headers on stderr.
    #[arg(short = 'i', long)]
    pub include: bool,
    #[command(flatten)]
    pub write: WriteArgs,
}

/// Check that everything works: configuration, server, credentials, clock, versions, registry login.
///
/// Prints one line per check with what to do about each problem, and says when a newer release
/// of the command is known. Exit 0 when nothing failed, otherwise the exit code of the first
/// failure.
#[derive(Args, Debug)]
#[command(after_help = "Examples:\n  quark doctor\n  quark doctor --json")]
pub struct DoctorArgs {}

/// Print the command's version and the server's.
#[derive(Args, Debug)]
#[command(after_help = "Examples:\n  quark version\n  quark version --client --json")]
pub struct VersionArgs {
    /// Only the command's own version; do not ask the server.
    #[arg(long)]
    pub client: bool,
}

/// Update this command to the newest release, or say whether there is one.
///
/// Reads the feed of the newest release and, when it names a newer version than this one,
/// installs it the way this copy was installed. A Homebrew installation is upgraded by
/// Homebrew (brew update, then brew upgrade). A release binary is replaced where it is, once the
/// download has the size and the SHA-256 the release names. A copy built from source is left
/// alone, and the command says how to build the new one. Nothing is ever replaced by an older
/// or an equal version.
///
/// quark also does this by itself: at most once a day a command starts the check in the
/// background, where it cannot slow the command down or print into its output, and the next
/// command says `quark updated itself: 0.2.0 -> 0.2.1.` on stderr when a person is at a
/// terminal. That is off with --auto off, with QUARK_NO_UPDATE=1, whenever CI is set, for a
/// Homebrew installation under HOMEBREW_NO_AUTO_UPDATE, and for a copy that cannot replace
/// itself; `quark update` by hand works in every case.
///
/// Exit 0 when this is the newest version or the update went through, 4 when the feed or the
/// download could not be reached, 1 when the download was refused or this copy has to be
/// updated another way.
#[derive(Args, Debug)]
#[command(
    after_help = "Examples:\n  quark update\n  quark update --check\n  quark update --check --json\n  quark update --auto off"
)]
pub struct UpdateArgs {
    /// Only report: this version, the newest, how this copy was installed, and whether it
    /// updates itself. Changes nothing.
    #[arg(long, conflicts_with = "auto")]
    pub check: bool,
    /// Turn automatic updates on or off for this user on this machine. They start out on.
    #[arg(long, value_enum, value_name = "on|off")]
    pub auto: Option<OnOff>,
    // The check a command starts once a day, in a process of its own. Not for people.
    #[arg(long, hide = true, conflicts_with_all = ["check", "auto"])]
    pub background: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum OnOff {
    /// Check once a day and update without being asked.
    On,
    /// Update only when asked to, with quark update.
    Off,
}

/// Print a shell completion script.
#[derive(Args, Debug)]
#[command(
    after_help = "Examples:\n  quark completion zsh > \"${fpath[1]}/_quark\"\n  quark completion bash > /etc/bash_completion.d/quark\n  quark completion fish > ~/.config/fish/completions/quark.fish"
)]
pub struct CompletionArgs {
    pub shell: clap_complete::Shell,
}

/// Print reference text built into the command. Without a topic, list the topics.
#[derive(Args, Debug)]
#[command(
    after_help = "Examples:\n  quark explain\n  quark explain job-spec\n  quark explain exit-codes\n  quark explain queue"
)]
pub struct ExplainArgs {
    pub topic: Option<String>,
}

// ---------------------------------------------------------------------------------------------
// Skills
// ---------------------------------------------------------------------------------------------

/// Install the agent skills that ship with this command into Claude Code, Codex and Muse.
///
/// A skill teaches a coding agent how to use Quark. `install` writes the skills this binary
/// carries into each agent's skills directory, at user scope (the default) or project scope;
/// running it again changes nothing unless the shipped skill changed. A skill you edited after
/// it was installed is kept unless --force. Every command reports what it wrote.
#[derive(Args, Debug)]
#[command(
    after_help = "Examples:\n  quark skills list\n  quark skills show quark\n  quark skills install\n  quark skills install claude codex --scope project\n  quark skills uninstall claude"
)]
pub struct SkillsCmd {
    #[command(subcommand)]
    pub command: SkillsSub,
}

#[derive(Subcommand, Debug)]
pub enum SkillsSub {
    /// The shipped skills, and where each agent has them.
    #[command(visible_alias = "ls")]
    List(SkillsTargetArgs),
    /// Print a shipped skill's SKILL.md (or another of its files).
    Show(SkillsShowArgs),
    /// Install or update skills. Idempotent.
    Install(SkillsInstallArgs),
    /// Remove skills this command installed.
    Uninstall(SkillsInstallArgs),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum SkillScope {
    /// The agent's directory in your home.
    User,
    /// The project's directory (.claude/skills, .codex/skills, .muse/skills).
    Project,
}

#[derive(Args, Debug, Clone)]
pub struct SkillsTargetArgs {
    /// Agents: claude, codex, muse. Default: those found on this machine.
    #[arg(value_name = "AGENT")]
    pub agents: Vec<String>,
    #[arg(long, value_enum, default_value = "user")]
    pub scope: SkillScope,
    /// The project root for --scope project. Default: the current directory.
    #[arg(long, value_name = "DIR")]
    pub project_dir: Option<PathBuf>,
}

#[derive(Args, Debug)]
pub struct SkillsShowArgs {
    pub name: String,
    /// A file of the skill other than SKILL.md.
    pub file: Option<String>,
}

#[derive(Args, Debug)]
pub struct SkillsInstallArgs {
    #[command(flatten)]
    pub target: SkillsTargetArgs,
    /// Only this skill. Repeat for several. Default: all.
    #[arg(long = "skill", value_name = "NAME")]
    pub skills: Vec<String>,
    /// Overwrite (or remove) copies that were edited after they were installed.
    #[arg(long)]
    pub force: bool,
    /// Report what would change without changing it.
    #[arg(long)]
    pub dry_run: bool,
}

/// Parses `active`, `finished` or a job state.
pub fn check_job_states(states: &[String]) -> Result<(), String> {
    for s in states {
        if s != "active" && s != "finished" {
            s.parse::<JobState>()?;
        }
    }
    Ok(())
}

/// The clap command, for help rendering, completions and tests.
pub fn command() -> clap::Command {
    use clap::CommandFactory;
    crate::help::apply(Cli::command())
}

/// The exit-code table printed in help and by `quark explain exit-codes`.
pub fn exit_code_table() -> &'static str {
    EXIT_CODES
}
