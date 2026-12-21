# CLI reference

Every `quark` command and its options, generated from the command's own help: `quark <command> --help` prints the same text. The options under `quark` work with every command.

## quark

Drive Quark: queue jobs, run services, push images, and see what they cost.

quark is the command people and coding agents use to work with Quark, a compute and job manager on
Kubernetes. Jobs wait in a priority queue and are charged in compute units (CU) for the resources
they hold; services keep running behind Quark's gateway; images go to Quark's own registry.

Output: on a terminal you get tables. Anywhere else (a pipe, a script, a coding agent), stdout
normally carries JSON. URL commands print one address per line. Choose a format with `-o table` or
`--json`. Errors go to stderr, as {"error": {...}} in the API's shape whenever the output is not a
table. Every command that creates something is safe to retry: it sends an Idempotency-Key, and
`--idempotency-key` makes a retried command safe too. `--dry-run` shows the estimate or plan before
anything is created. Nothing prompts unless a person is at a terminal; destructive commands need
`--yes` otherwise.

Reference text is built in: `quark explain` lists the topics.

```text
Usage: quark [OPTIONS] <COMMAND>

Commands:
  auth         Sign in and out, and show who you are
  whoami       Show the signed-in user, their policy and what they have used
  token        Manage API tokens
  profile      Manage profiles: the servers this machine is signed in to
  job          Submit, watch and change jobs: work that runs to completion
  jobs         List jobs: the same as `quark job list`
  queue        Show the queue: what runs, and what waits in the order it will start
  estimate     Estimate what a job would cost and when it would start, without submitting it
  service      Create, expose and run services: workloads that keep running and answer HTTP
  apply        Apply a manifest: jobs, services, dashboards and controls, all or nothing
  pipeline     List, watch and stop pipelines: what one manifest created
  image        Push and manage images in Quark's registry
  registry     Registry storage, garbage collection, and docker login
  secret       Manage secrets: values workloads get as environment variables
  volume       List and delete volumes. A volume is created the first time a spec mounts it
  dashboard    Create and open metrics dashboards
  metrics      Query metrics with PromQL
  control      Create control pages: buttons that start, stop or restart chosen jobs and services
  integration  Connect domains so services can be published on public hostnames
  node         See and adjust the cluster's nodes
  capacity     Show the platform's capacity: what is free, held and queued
  usage        Show compute-unit usage: yours, a user's, every user's or every node's
  user         Manage users and their policies (admins)
  settings     Read and change platform settings (admins change them)
  audit        Read the audit log: who did what to what
  events       Follow the change stream: one JSON object per line, whatever the output format
  api          Send an authenticated request to any API route and print the answer, like `gh api`
  doctor       Check that everything works: configuration, server, credentials, clock, versions,
               registry login
  version      Print the command's version and the server's
  update       Update this command to the newest release, or say whether there is one
  completion   Print a shell completion script
  explain      Print reference text built into the command. Without a topic, list the topics
  skills       Install the agent skills that ship with this command into Claude Code, Codex and Muse
  help         Print this message or the help of the given subcommand(s)

Options:
  -o, --output <FORMAT>
          Output format: table, json, yaml or name (ids, one per line).

          The default is table on a terminal and json anywhere else. JSON is exactly what the API
          returned; its shapes are a compatibility promise.

          Possible values:
          - table: Aligned columns for people. The default on a terminal
          - json:  The API's JSON, unchanged. The default when stdout is not a terminal
          - yaml:  The same document as YAML
          - name:  Ids (or names) only, one per line

      --json
          Shorthand for --output json

      --profile <NAME>
          Use this profile (a server and the sign-in to it) instead of the current one.

          Also QUARK_PROFILE. `quark profile list` shows the profiles.

      --agent <NAME>
          Name the coding agent running this command, for the audit log. Detected when left out.

          Also QUARK_AGENT. Claude Code, Codex and Muse are detected from the variables they set. It
          is attribution only and grants nothing.

      --no-color
          No colour, even on a terminal. NO_COLOR does the same

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark auth login --server https://quark.example.com
  quark estimate --name train --image ada/train:1 --cpu 4 --memory 16Gi --max-runtime 2h \
      --compare workers=1 --compare workers=2 --compare cpu=8,memory=32Gi
  quark job submit --name train --image ada/train:1 --cpu 4 --memory 16Gi --priority high -- python
  train.py
  quark job wait train --timeout 2h
  quark apply -f pipeline.yaml --dry-run
  quark service create --name demo --image ada/demo:1 --port 8080 --cpu 1 --memory 1Gi --ttl 2h
  quark explain            # reference: specs, compute units, queue reasons, exit codes

Exit codes:
  0 ok · 1 failed · 2 usage · 3 forbidden · 4 unavailable / outcome unknown · 5 not signed in
  6 not found · 7 conflict · 8 limit · 9 timeout · 130 interrupted
  Details: quark explain exit-codes
```

## quark auth

Sign in and out, and show who you are.

Credentials are API tokens kept per profile in the configuration file (mode 0600): one profile for
each server you sign in to. QUARK_SERVER and QUARK_TOKEN override the file for one command.

```text
Usage: quark auth <COMMAND>

Commands:
  login   Sign in to a server and save the token in a profile
  logout  Forget the token of a profile and revoke it on the server
  status  Show the server, the profile and who the token belongs to
  token   Print the current token on stdout, for piping into another tool
  setup   Create the first admin on a fresh server and sign in as them
  help    Print this message or the help of the given subcommand(s)

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark auth login --server https://quark.example.com
  printf '%s' "$TOKEN" | quark auth login --server https://quark.example.com --token-stdin
  quark auth status
  quark auth token | docker login quark.example.com -u ada --password-stdin
```

### quark auth login

Sign in to a server and save the token in a profile.

By default this is the device flow: it prints a short code and a URL, opens the browser when a
person is at a terminal, and waits while you confirm the code there. Without a terminal it prints
the same and waits, so an agent can pass the URL to its person. `--token-stdin` saves an existing
API token instead; `--username` with `--password-stdin` signs in with a password and mints a token.
The token is checked against the server before it is saved.

Each server gets its own profile, so signing in to a second server never replaces the first. A
server you have signed in to before keeps its profile. A new server gets a new profile named after
its host (https://quark.example.com becomes example; a taken name gets -2), and it becomes the
current profile unless `--no-use`. `--profile NAME` saves under a name of your choosing instead,
replacing what that profile held. A line on stderr says which profile the sign-in went to.

```text
Usage: quark auth login [OPTIONS]

Options:
      --server <URL>
          The server's address. Default: the profile's server

      --token-stdin
          Read an API token from stdin instead of signing in

      --username <LOGIN>
          Sign in with this username (or email) and a password from stdin

      --password-stdin
          Read the password for --username from stdin

      --scope <SCOPE>
          Scopes of the new token. Default: read, write and registry

      --no-browser
          Do not open a browser; print the URL only

      --client-name <NAME>
          What to call the token, shown in the dashboard. Default: quark on <hostname>

      --no-use
          Do not make this the current profile

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark auth login --server https://quark.example.com
  quark auth login --server http://localhost:8080 --profile local --no-browser
  printf '%s' "$QUARK_TOKEN" | quark auth login --server https://quark.example.com --token-stdin
  printf '%s' "$PASSWORD" | quark auth login --server https://quark.example.com --username ada
  --password-stdin
```

### quark auth logout

Forget the token of a profile and revoke it on the server.

The token is revoked first; if the server cannot be reached it is still forgotten here and a warning
says it was not revoked. The profile stays, signed out, so quark auth login signs in to the same
server again; quark profile remove forgets the server too.

```text
Usage: quark auth logout

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark auth logout
  quark auth logout --profile staging
```

### quark auth status

Show the server, the profile and who the token belongs to

Asks the server who the token belongs to, and says where the server address and the token came from
(a profile, QUARK_SERVER, QUARK_TOKEN). Exit 5 when no token is configured or the server refuses it.

```text
Usage: quark auth status

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark auth status
  quark auth status --json
```

### quark auth token

Print the current token on stdout, for piping into another tool

Prints the token of the current profile (or QUARK_TOKEN) and nothing else, so it can be piped into
another program. Exit 5 when there is none.

```text
Usage: quark auth token

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark auth token | docker login quark.example.com -u ada --password-stdin
  curl -H "Authorization: Bearer $(quark auth token)" https://quark.example.com/api/v1/queue
```

### quark auth setup

Create the first admin on a fresh server and sign in as them.

Only works while the server says setup is required. The setup token is in the server's log at first
start, or in the quark-setup secret of the Helm chart. Neither it nor the password is ever read from
the command line. The sign-in is saved as a profile and made current, as quark auth login does:
named after the server's host, or by --profile.

```text
Usage: quark auth setup [OPTIONS] --username <USERNAME>

Options:
      --server <URL>
          The new server's address

      --username <USERNAME>
          The admin's username

      --email <EMAIL>
          The admin's email address

      --display-name <DISPLAY_NAME>
          The admin's name as people see it

      --setup-token-file <PATH>
          A file holding the setup token

      --setup-token-env <VAR>
          An environment variable holding the setup token

      --password-stdin
          Read the admin's password from stdin

      --password-file <PATH>
          A file holding the admin's password

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  printf '%s' "$ADMIN_PASSWORD" | quark auth setup --server http://localhost:8080 \
      --username ada --setup-token-file ./setup-token --password-stdin
```

## quark whoami

Show the signed-in user, their policy and what they have used

Prints the server and the profile the answer is about, your username and role, the policy that
applies to you (role defaults with your overrides), what you have used this week and month against
your limits, and the token's scopes and expiry.

```text
Usage: quark whoami

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark whoami
  quark whoami --json
```

## quark token

Manage API tokens.

Tokens carry scopes (read, write, admin, registry) and never grant more than their user may do.
Creating a token needs a token with the admin scope (or the dashboard); the secret is shown once.

```text
Usage: quark token <COMMAND>

Commands:
  list    List your tokens [alias: ls]
  create  Create a token and print its secret once
  delete  Revoke a token [alias: rm]
  help    Print this message or the help of the given subcommand(s)

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark token list
  quark token create --name ci --scope read --scope write --expires-in 30d
  quark token delete t-4kz7n2qf8m --yes
```

### quark token list

List your tokens

Shows each token's id, name, first characters, scopes, and when it was created, expires and was last
used. Secrets are never shown again after a token is created.

```text
Usage: quark token list [OPTIONS]

Options:
      --limit <N>
          Return at most this many items. 0 means all.

          Without it, a terminal shows the first 50 and the rest are fetched only when asked for;
          anywhere else every page is fetched, so nothing is cut off silently. When items are left
          behind, the JSON output carries next_cursor.

      --cursor <CURSOR>
          Start after this cursor, from the next_cursor of an earlier list

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark token list
  quark token list --json
```

### quark token create

Create a token and print its secret once

The secret is printed once; store it straight away. Creating a token needs a token with the admin
scope, or the dashboard. A token never grants more than its user's policy.

```text
Usage: quark token create [OPTIONS] --name <NAME>

Options:
      --name <NAME>
          What to call the token, shown in lists and the audit log

      --scope <SCOPE>
          read, write, admin or registry. Repeat for several. Default: read and write

      --expires-in <DURATION>
          How long it lasts, like 30d. Default: it does not expire

      --idempotency-key <KEY>
          Make a retried command safe: the server answers a repeat with what the first one did.

          The command always sends an Idempotency-Key and reuses it across its own retries. Pass
          your own stable key (any string up to 128 characters) when you may run the whole command
          again, for example after exit 4. Keys are kept for 24 hours.

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark token create --name ci --scope read --scope write --expires-in 30d
  quark token create --name pusher --scope registry --json
```

### quark token delete

Revoke a token

Revoking takes effect at once: requests with the token are refused from then on. Revoking the token
this command is using signs this machine out.

```text
Usage: quark token delete [OPTIONS] <ID>

Arguments:
  <ID>
          The token's id (t-...)

Options:
  -y, --yes
          Do it without asking. Required when no one is at a terminal to answer

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark token delete t-4kz7n2qf8m --yes
```

## quark profile

Manage profiles: the servers this machine is signed in to.

A profile is a server and the token for it. quark auth login makes one for each server, named after
the server's host, and one of them is the current profile: the one commands use. --profile (or
QUARK_PROFILE) picks another for a single command or shell; QUARK_SERVER and QUARK_TOKEN override
both. Profiles live in the platform's config directory (QUARK_CONFIG_DIR overrides it), readable by
you alone. `quark context` is the older name of this command and still works.

```text
Usage: quark profile <COMMAND>

Commands:
  list     List profiles. Tokens are never shown [alias: ls]
  current  Print the name of the profile in use
  use      Make a profile the current one
  add      Add or change a profile
  rename   Give a profile another name
  remove   Remove a profile and the token stored with it [alias: rm]
  help     Print this message or the help of the given subcommand(s)

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark profile list
  quark profile use staging
  quark job list --profile example
  quark profile add staging --server https://quark.staging.example.com
  quark profile rename staging lab
  quark profile remove lab
```

### quark profile list

List profiles. Tokens are never shown

One row per profile: its name, its server, who it is signed in as and whether it holds a token. The
profile in use is marked with \*. Tokens are never printed. With --json: {current, items}, where
current is the name of the profile in use and each item is {name, server, username, current,
signed_in}.

```text
Usage: quark profile list

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark profile list
  quark profile list --json
```

### quark profile current

Print the name of the profile in use

Prints the name of the profile commands use right now: --profile, then QUARK_PROFILE, then the one
that quark profile use or the last sign-in made current. It is one bare line even through a pipe, to
fit a shell prompt or a script; --json adds the server and who is signed in. Exit 6 when no profile
is selected.

```text
Usage: quark profile current

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark profile current
  quark profile current --json
```

### quark profile use

Make a profile the current one

Later commands talk to this profile's server with its token, until another is chosen. --profile
picks one for a single command instead, and QUARK_PROFILE for a shell.

```text
Usage: quark profile use <NAME>

Arguments:
  <NAME>


Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark profile use staging
```

### quark profile add

Add or change a profile

Saves a server under a name without signing in. Sign in to it with quark auth login --profile NAME,
or give an existing token on stdin with --token-stdin (it is checked before it is saved). Changing a
profile's server forgets its token, since a token belongs to the server that issued it. quark auth
login adds a profile by itself; this is for setting one up from a script, or under a name of your
choosing.

```text
Usage: quark profile add [OPTIONS] --server <URL> <NAME>

Arguments:
  <NAME>


Options:
      --server <URL>
          The server's address, like https://quark.example.com

      --token-stdin
          Read an API token for this profile from stdin

      --use
          Also make it the current profile

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark profile add staging --server https://quark.staging.example.com
  printf '%s' "$TOKEN" | quark profile add ci --server https://quark.example.com --token-stdin --use
```

### quark profile rename

Give a profile another name

The profile keeps its server and its token. If it was the current profile it still is, under the new
name. Refused with exit 7 when the new name is taken.

```text
Usage: quark profile rename <OLD> <NEW>

Arguments:
  <OLD>
          The profile's name now

  <NEW>
          The name to give it

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark profile rename example work
```

### quark profile remove

Remove a profile and the token stored with it

Removes the profile and the token saved with it from this machine. The token keeps working on the
server; sign out with quark auth logout first, or revoke it with quark token delete, if it should
not. Removing the current profile leaves no profile current, rather than moving you to another
server: choose one with quark profile use.

```text
Usage: quark profile remove <NAME>

Arguments:
  <NAME>


Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark profile remove staging
```

## quark job

Submit, watch and change jobs: work that runs to completion.

A job waits in the queue (priority, then submission time), starts when there is room and its owner's
compute-unit limits allow, and is charged its rate for as long as it holds its resources. Use a job
id (j-...), a unique name or PIPELINE/STAGE for the current job of a stage. A bare stage name works
across retries if no other job or pipeline shares the name.

```text
Usage: quark job <COMMAND>

Commands:
  estimate  Estimate what a job would cost and when it would start, without submitting it
  submit    Submit a job to the queue
  list      List jobs, newest first [alias: ls]
  get       Show one job
  logs      Print a job's logs
  events    What happened to a job, oldest first.
  cancel    Cancel a job. Its pods stop; what it used so far is charged
  retry     Submit a finished job again as a new job with the same spec
  hold      Keep a queued job from starting.
  release   Let a held job start again.
  priority  Change a queued job's priority. Raising it is checked against your policy
  after     Set which jobs a queued job waits for. Replaces the list
  delete    Delete a finished job's record and its logs [alias: rm]
  wait      Wait until a job finishes, or reaches a given state
  help      Print this message or the help of the given subcommand(s)

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark job submit --name train --image ada/train:1 --cpu 4 --memory 16Gi -- python train.py
  --epochs 10
  quark job submit -f train.yaml --priority high --wait
  quark job list --state active
  quark job logs train --follow
  quark job wait j-4kz7n2qf8m --timeout 2h
  quark job cancel train --yes

Spec fields: quark explain job-spec
```

### quark job estimate

Estimate what a job would cost and when it would start, without submitting it.

Takes the same flags as `quark job submit`. --compare tries several shapes at once and puts them
side by side (rate, most it can cost, estimated start, whether it fits now and within your limits):
this is how to pick a shape. Each --compare is a comma-separated list of overrides of the base spec:
cpu, memory, gpu, workers, max_runtime, priority, pool, node.

```text
Usage: quark job estimate [OPTIONS] [-- <COMMAND>...]

Arguments:
  [COMMAND]...
          The command to run, after `--`. Replaces the image's entrypoint

Options:
  -f, --file <FILE>
          Read the spec from a YAML or JSON file; `-` reads stdin

      --name <NAME>
          A name for people. Lowercase letters, digits and hyphens. Many jobs may share one

      --image <IMAGE>
          The image: ada/train:1 is in Quark's registry; ghcr.io/org/app:1 is pulled from there

      --cpu <CPU>
          CPU per worker: cores (2, 0.5) or millicores (500m)

      --memory <SIZE>
          Memory per worker: 512Mi, 16Gi

      --gpu <N>
          GPUs per worker

      --workers <N>
          Identical workers that run in parallel; each gets QUARK_WORKER_INDEX. Default 1

      --max-runtime <DURATION>
          The longest it may run (30m, 2h, 1d). Also sizes the compute units reserved. Default: the
          platform's

      --retries <N>
          Retries of a failed attempt. Default: the platform's

      --priority <PRIORITY>
          low, normal, high or urgent. Default normal; your policy caps it

      --after <JOB>
          A job that must finish first, by id or name. Repeat for several

      --after-policy <POLICY>
          Start after the --after jobs succeeded (default) or merely finished

          Possible values:
          - succeeded: Start once every job it waits on succeeded
          - finished:  Start once every job it waits on finished, however it ended

      --runtime <RUNTIME>
          container (default) or native

          Possible values:
          - container: A container from an image. The default
          - native:    A process directly on the node. Needs the native_runtime permission

      --node <NODE>
          Run only on this node

      --pool <POOL>
          Run only on nodes of this pool

      --working-dir <PATH>
          The working directory in the container. An absolute path

      --env <KEY=VALUE>
          An environment variable, KEY=VALUE. Repeat for several. Not for secrets: use --secret

      --env-file <PATH>
          Read KEY=VALUE lines from a file (# comments allowed)

      --secret <NAME[:ENV]>
          One of your secrets as an environment variable: NAME, or NAME:ENV_VAR

      --volume <NAME:PATH[:SIZE][:ro]>
          Mount a volume: NAME:/path, with :SIZE to create it at that size and :ro for read-only

      --label <KEY=VALUE>
          A label, KEY=VALUE. Repeat for several

      --metrics-port <PORT>
          Quark scrapes Prometheus metrics from this port

      --metrics-path <PATH>
          The metrics path. Default /metrics

      --metrics-interval <DURATION>
          Time between scrapes. Default 15s

      --preemptible
          An urgent job may stop this one; it then goes back in the queue

      --pipeline <PIPELINE>
          Group it under this pipeline name

      --arg <ARG>
          An argument for the image's entrypoint (replaces its default arguments). Repeat for
          several

      --compare <OVERRIDES>
          A shape to compare, like cpu=4,memory=16Gi,workers=2. Repeat for several

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark estimate --name train --image ada/train:1 --cpu 4 --memory 16Gi --max-runtime 2h
  quark estimate -f train.yaml --compare cpu=2,memory=8Gi --compare cpu=4,memory=16Gi --compare
  cpu=8,memory=32Gi
  quark estimate -f train.yaml --compare workers=1 --compare workers=2 --compare workers=4 --json

How estimates work: quark explain compute-units
```

### quark job submit

Submit a job to the queue.

Prints the job: its id, its place in the queue and its compute-unit rate. Exit 0 means the job was
accepted, not that it succeeded; add --wait to wait for the outcome (exit 1 if it fails) or --follow
to stream its logs until it ends. --dry-run prints the estimate (rate, most it can cost, both
windows afterwards, when it would start, violations and suggestions) and creates nothing.

```text
Usage: quark job submit [OPTIONS] [-- <COMMAND>...]

Arguments:
  [COMMAND]...
          The command to run, after `--`. Replaces the image's entrypoint

Options:
  -f, --file <FILE>
          Read the spec from a YAML or JSON file; `-` reads stdin

      --name <NAME>
          A name for people. Lowercase letters, digits and hyphens. Many jobs may share one

      --image <IMAGE>
          The image: ada/train:1 is in Quark's registry; ghcr.io/org/app:1 is pulled from there

      --cpu <CPU>
          CPU per worker: cores (2, 0.5) or millicores (500m)

      --memory <SIZE>
          Memory per worker: 512Mi, 16Gi

      --gpu <N>
          GPUs per worker

      --workers <N>
          Identical workers that run in parallel; each gets QUARK_WORKER_INDEX. Default 1

      --max-runtime <DURATION>
          The longest it may run (30m, 2h, 1d). Also sizes the compute units reserved. Default: the
          platform's

      --retries <N>
          Retries of a failed attempt. Default: the platform's

      --priority <PRIORITY>
          low, normal, high or urgent. Default normal; your policy caps it

      --after <JOB>
          A job that must finish first, by id or name. Repeat for several

      --after-policy <POLICY>
          Start after the --after jobs succeeded (default) or merely finished

          Possible values:
          - succeeded: Start once every job it waits on succeeded
          - finished:  Start once every job it waits on finished, however it ended

      --runtime <RUNTIME>
          container (default) or native

          Possible values:
          - container: A container from an image. The default
          - native:    A process directly on the node. Needs the native_runtime permission

      --node <NODE>
          Run only on this node

      --pool <POOL>
          Run only on nodes of this pool

      --working-dir <PATH>
          The working directory in the container. An absolute path

      --env <KEY=VALUE>
          An environment variable, KEY=VALUE. Repeat for several. Not for secrets: use --secret

      --env-file <PATH>
          Read KEY=VALUE lines from a file (# comments allowed)

      --secret <NAME[:ENV]>
          One of your secrets as an environment variable: NAME, or NAME:ENV_VAR

      --volume <NAME:PATH[:SIZE][:ro]>
          Mount a volume: NAME:/path, with :SIZE to create it at that size and :ro for read-only

      --label <KEY=VALUE>
          A label, KEY=VALUE. Repeat for several

      --metrics-port <PORT>
          Quark scrapes Prometheus metrics from this port

      --metrics-path <PATH>
          The metrics path. Default /metrics

      --metrics-interval <DURATION>
          Time between scrapes. Default 15s

      --preemptible
          An urgent job may stop this one; it then goes back in the queue

      --pipeline <PIPELINE>
          Group it under this pipeline name

      --arg <ARG>
          An argument for the image's entrypoint (replaces its default arguments). Repeat for
          several

      --dry-run
          Validate and estimate only; create nothing

      --wait
          Wait for the job to finish; exit 1 if it fails

      --follow
          Stream the job's logs until it finishes; exit 1 if it fails

      --timeout <DURATION>
          With --wait or --follow: give up after this long (exit 9)

      --idempotency-key <KEY>
          Make a retried command safe: the server answers a repeat with what the first one did.

          The command always sends an Idempotency-Key and reuses it across its own retries. Pass
          your own stable key (any string up to 128 characters) when you may run the whole command
          again, for example after exit 4. Keys are kept for 24 hours.

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark job submit --name train --image ada/train:1 --cpu 4 --memory 16Gi --max-runtime 2h -- python
  train.py
  quark job submit --name sweep --image ada/train:1 --cpu 2 --memory 8Gi --workers 4 --priority high
  quark job submit --name eval --image ada/eval:1 --cpu 1 --memory 2Gi --after train --secret
  hf-token
  quark job submit -f train.yaml --dry-run
  quark job submit -f train.yaml --wait --timeout 3h

Spec fields: quark explain job-spec · Exit codes: quark explain exit-codes
```

### quark job list

List jobs, newest first.

Your own jobs by default; --all shows everyone's (other people's come back without their
environment, secrets and command).

```text
Usage: quark job list [OPTIONS]

Options:
      --state <STATE>
          queued, starting, running, succeeded, failed, cancelled, timed_out, or active / finished.
          Repeat for several

      --name <NAME>
          Only jobs with this name

      --pipeline <PIPELINE>
          Only jobs of this pipeline

      --user <USER>
          Another user's jobs (admins)

      --all
          Everyone's jobs

      --limit <N>
          Return at most this many items. 0 means all.

          Without it, a terminal shows the first 50 and the rest are fetched only when asked for;
          anywhere else every page is fetched, so nothing is cut off silently. When items are left
          behind, the JSON output carries next_cursor.

      --cursor <CURSOR>
          Start after this cursor, from the next_cursor of an earlier list

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark job list
  quark job list --state queued --state running
  quark job list --state finished --limit 20
  quark job list --name train -o name
```

### quark job get

Show one job

Shows the job's state and why it is in it, its spec, where it runs, its attempts, its queue position
while queued, and what it has cost in compute units.

```text
Usage: quark job get <JOB>

Arguments:
  <JOB>
          The job's id, or a name only one of your jobs has

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark job get j-4kz7n2qf8m
  quark job get train --json
```

### quark job logs

Print a job's logs.

Logs are text and stay text with --json. With more than one worker each line starts with \[w0\], \[w1\],
... --follow keeps the stream open until the job ends, then exits with the job's outcome (1 if it
failed).

```text
Usage: quark job logs [OPTIONS] <JOB>

Arguments:
  <JOB>


Options:
  -f, --follow
          Keep streaming until the job ends

      --tail <N>
          Only the last N lines

      --since <DURATION>
          Only lines from this long ago, like 15m

      --worker <N>
          Only this worker (0, 1, ...). Default: all

      --attempt <N>
          This attempt (1, 2, ...). Default: the latest

      --timestamps
          Prefix each line with its time

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark job logs train
  quark job logs j-4kz7n2qf8m --tail 200 --since 15m
  quark job logs train --follow
  quark job logs train --worker 1 --attempt 2 --timestamps
```

### quark job events

What happened to a job, oldest first.

Queued, admitted, scheduled, pulled, started, retried, preempted, finished: each event with its time
and reason. Use it to see why a job waited or failed.

```text
Usage: quark job events <JOB>

Arguments:
  <JOB>
          The job's id, or a name only one of your jobs has

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark job events train
  quark job events j-4kz7n2qf8m --json
```

### quark job cancel

Cancel a job. Its pods stop; what it used so far is charged.

Cancelling a job that already finished changes nothing and is not an error.

```text
Usage: quark job cancel [OPTIONS] <JOB>

Arguments:
  <JOB>


Options:
  -y, --yes
          Do it without asking. Required when no one is at a terminal to answer

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark job cancel j-4kz7n2qf8m --yes
```

### quark job retry

Submit a finished job again as a new job with the same spec

Submits the job's spec again as a new job, which waits in the queue like any other. A failed or
stopped stage also brings back stages that failed waiting for it. After success, retry any later
successful stage separately. --dry-run estimates the new attempt instead; --wait waits for it to
finish.

```text
Usage: quark job retry [OPTIONS] <JOB>

Arguments:
  <JOB>


Options:
      --dry-run
          Estimate the new attempt without submitting it

      --wait
          Wait for the new job to finish; exit 1 if it fails

      --timeout <DURATION>
          With --wait: give up after this long (exit 9)

      --idempotency-key <KEY>
          Make a retried command safe: the server answers a repeat with what the first one did.

          The command always sends an Idempotency-Key and reuses it across its own retries. Pass
          your own stable key (any string up to 128 characters) when you may run the whole command
          again, for example after exit 4. Keys are kept for 24 hours.

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark job retry j-4kz7n2qf8m
  quark job retry train --wait
```

### quark job hold

Keep a queued job from starting.

A held job keeps its place in the queue but is skipped until it is released. Its reason becomes
held.

```text
Usage: quark job hold <JOB>

Arguments:
  <JOB>
          The job's id, or a name only one of your jobs has

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark job hold train
  quark job hold j-4kz7n2qf8m
```

### quark job release

Let a held job start again.

The job goes back to waiting its turn from the place it held.

```text
Usage: quark job release <JOB>

Arguments:
  <JOB>
          The job's id, or a name only one of your jobs has

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark job release train
```

### quark job priority

Change a queued job's priority. Raising it is checked against your policy

Only queued jobs can change priority. Raising it past your policy's max_priority is refused with
exit 3.

```text
Usage: quark job priority <JOB> <PRIORITY>

Arguments:
  <JOB>


  <PRIORITY>
          low, normal, high or urgent

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark job priority train high
  quark job priority j-4kz7n2qf8m urgent
```

### quark job after

Set which jobs a queued job waits for. Replaces the list

The job will not start until the jobs it comes after have finished (succeeded, unless its
after_policy is finished). --clear removes every dependency. Only queued jobs can change.

```text
Usage: quark job after [OPTIONS] <JOB> [AFTER]...

Arguments:
  <JOB>


  [AFTER]...
          Jobs to wait for, by id or name

Options:
      --clear
          Wait for nothing

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark job after eval j-4kz7n2qf8m j-7mmq2c0dx1
  quark job after eval --clear
```

### quark job delete

Delete a finished job's record and its logs

Removes a finished job's record and logs. An unfinished job must be cancelled first. Its compute
units stay in the usage figures.

```text
Usage: quark job delete [OPTIONS] <JOB>

Arguments:
  <JOB>


Options:
  -y, --yes
          Do it without asking. Required when no one is at a terminal to answer

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark job delete j-4kz7n2qf8m --yes
```

### quark job wait

Wait until a job finishes, or reaches a given state.

Exit 0 when it succeeded (or reached --until), 1 when it ended badly (the reason is on stderr, the
job on stdout), 9 when --timeout passed first. Waiting never cancels anything.

```text
Usage: quark job wait [OPTIONS] <JOB>

Arguments:
  <JOB>


Options:
      --until <STATE>
          starting, running or finished (default)

          Possible values:
          - starting: Admitted: resources and compute units reserved
          - running:  Its workers started
          - finished: Ended, however (the default)

      --timeout <DURATION>
          Give up after this long (30s, 10m, 2h) and exit 9. Nothing is cancelled. Default: no limit

      --interval <DURATION>
          How often to check, like 5s. Default 2s

          [default: 2s]

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark job wait j-4kz7n2qf8m
  quark job wait train --until running --timeout 30m
  quark job wait train --timeout 2h --json
```

## quark jobs

List jobs: the same as `quark job list`.

A shortcut for `quark job list`, with the same flags.

```text
Usage: quark jobs [OPTIONS]

Options:
      --state <STATE>
          queued, starting, running, succeeded, failed, cancelled, timed_out, or active / finished.
          Repeat for several

      --name <NAME>
          Only jobs with this name

      --pipeline <PIPELINE>
          Only jobs of this pipeline

      --user <USER>
          Another user's jobs (admins)

      --all
          Everyone's jobs

      --limit <N>
          Return at most this many items. 0 means all.

          Without it, a terminal shows the first 50 and the rest are fetched only when asked for;
          anywhere else every page is fetched, so nothing is cut off silently. When items are left
          behind, the JSON output carries next_cursor.

      --cursor <CURSOR>
          Start after this cursor, from the next_cursor of an earlier list

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark jobs
  quark jobs --state active
  quark jobs --pipeline nightly -o name
```

## quark queue

Show the queue: what runs, and what waits in the order it will start.

Each waiting job has a reason code (capacity, quota, dependency, concurrency, behind, held,
preempted, node_lost) and, when it can be worked out, an estimated start. `quark explain queue` says
what each reason means and what to do about it.

```text
Usage: quark queue [OPTIONS]

Options:
      --pool <POOL>
          Only this node pool

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark queue
  quark queue --pool gpu --json
```

## quark estimate

Estimate what a job would cost and when it would start, without submitting it.

Takes the same flags as `quark job submit`. --compare tries several shapes at once and puts them
side by side (rate, most it can cost, estimated start, whether it fits now and within your limits):
this is how to pick a shape. Each --compare is a comma-separated list of overrides of the base spec:
cpu, memory, gpu, workers, max_runtime, priority, pool, node.

```text
Usage: quark estimate [OPTIONS] [-- <COMMAND>...]

Arguments:
  [COMMAND]...
          The command to run, after `--`. Replaces the image's entrypoint

Options:
  -f, --file <FILE>
          Read the spec from a YAML or JSON file; `-` reads stdin

      --name <NAME>
          A name for people. Lowercase letters, digits and hyphens. Many jobs may share one

      --image <IMAGE>
          The image: ada/train:1 is in Quark's registry; ghcr.io/org/app:1 is pulled from there

      --cpu <CPU>
          CPU per worker: cores (2, 0.5) or millicores (500m)

      --memory <SIZE>
          Memory per worker: 512Mi, 16Gi

      --gpu <N>
          GPUs per worker

      --workers <N>
          Identical workers that run in parallel; each gets QUARK_WORKER_INDEX. Default 1

      --max-runtime <DURATION>
          The longest it may run (30m, 2h, 1d). Also sizes the compute units reserved. Default: the
          platform's

      --retries <N>
          Retries of a failed attempt. Default: the platform's

      --priority <PRIORITY>
          low, normal, high or urgent. Default normal; your policy caps it

      --after <JOB>
          A job that must finish first, by id or name. Repeat for several

      --after-policy <POLICY>
          Start after the --after jobs succeeded (default) or merely finished

          Possible values:
          - succeeded: Start once every job it waits on succeeded
          - finished:  Start once every job it waits on finished, however it ended

      --runtime <RUNTIME>
          container (default) or native

          Possible values:
          - container: A container from an image. The default
          - native:    A process directly on the node. Needs the native_runtime permission

      --node <NODE>
          Run only on this node

      --pool <POOL>
          Run only on nodes of this pool

      --working-dir <PATH>
          The working directory in the container. An absolute path

      --env <KEY=VALUE>
          An environment variable, KEY=VALUE. Repeat for several. Not for secrets: use --secret

      --env-file <PATH>
          Read KEY=VALUE lines from a file (# comments allowed)

      --secret <NAME[:ENV]>
          One of your secrets as an environment variable: NAME, or NAME:ENV_VAR

      --volume <NAME:PATH[:SIZE][:ro]>
          Mount a volume: NAME:/path, with :SIZE to create it at that size and :ro for read-only

      --label <KEY=VALUE>
          A label, KEY=VALUE. Repeat for several

      --metrics-port <PORT>
          Quark scrapes Prometheus metrics from this port

      --metrics-path <PATH>
          The metrics path. Default /metrics

      --metrics-interval <DURATION>
          Time between scrapes. Default 15s

      --preemptible
          An urgent job may stop this one; it then goes back in the queue

      --pipeline <PIPELINE>
          Group it under this pipeline name

      --arg <ARG>
          An argument for the image's entrypoint (replaces its default arguments). Repeat for
          several

      --compare <OVERRIDES>
          A shape to compare, like cpu=4,memory=16Gi,workers=2. Repeat for several

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark estimate --name train --image ada/train:1 --cpu 4 --memory 16Gi --max-runtime 2h
  quark estimate -f train.yaml --compare cpu=2,memory=8Gi --compare cpu=4,memory=16Gi --compare
  cpu=8,memory=32Gi
  quark estimate -f train.yaml --compare workers=1 --compare workers=2 --compare workers=4 --json

How estimates work: quark explain compute-units
```

## quark service

Create, expose and run services: workloads that keep running and answer HTTP.

A service is temporary unless --persistent: it gets a lifetime (--ttl, default the platform's, one
hour) and is removed when it runs out; extend it with `quark service extend`. A private URL needs a
gateway address pattern or free port. `expose --public` publishes on a public hostname. Access is
quark (signed-in users), password (from one of your secrets) or open. A service is named by its id
(s-...) or its name.

```text
Usage: quark service <COMMAND>

Commands:
  create   Create a service
  list     List services [alias: ls]
  get      Show a service: spec, state, addresses and cost.
  logs     Print a service's logs
  events   What happened to a service, oldest first.
  update   Change a service. A new image, resources or environment rolls the replicas
  scale    Set a service's replica count
  stop     Stop a service's replicas and its charge, keeping its spec.
  start    Start a stopped service again.
  restart  Restart a service's replicas one after another.
  extend   Push a temporary service's expiry this far from now
  expose   Change how a service is reached: public or private, and who may open it
  url      Print a service's URLs, one per line
  wait     Wait until a service is running (every replica ready)
  delete   Delete a service [alias: rm]
  help     Print this message or the help of the given subcommand(s)

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark service create --name demo --image ada/demo:1 --port 8080 --cpu 1 --memory 1Gi --ttl 2h
  --wait
  printf '%s' "$PW" | quark service expose demo --public --access password --password-stdin
  quark service url demo
  quark service stop demo
  quark service delete demo --yes

Spec fields: quark explain service-spec · Access modes: quark explain access
```

### quark service create

Create a service.

Prints the service with its URLs. --dry-run prints the estimate and creates nothing. --wait waits
until every replica is ready (exit 1 if it fails).

```text
Usage: quark service create [OPTIONS] [-- <COMMAND>...]

Arguments:
  [COMMAND]...
          The command to run, after `--`. Replaces the image's entrypoint

Options:
  -f, --file <FILE>
          Read the spec from a YAML or JSON file; `-` reads stdin

      --name <NAME>
          Unique among your services; part of its hostname, <name>-<you>

      --image <IMAGE>
          The image: ada/demo:1 is in Quark's registry; ghcr.io/org/app:1 is pulled from there

      --port <PORT>
          The port the container serves HTTP on

      --replicas <N>
          Replicas. Default 1

      --cpu <CPU>
          CPU per replica

      --memory <SIZE>
          Memory per replica

      --gpu <N>
          GPUs per replica

      --persistent
          Keep it until deleted. Needs the persistent_services permission

      --ttl <DURATION>
          How long a temporary service lives, like 2h. Default: the platform's (1h)

      --public
          Also publish it on a public hostname under an integration's domain

      --hostname <HOSTNAME>
          The public hostname to use instead of <name>-<you>.<domain>

      --access <ACCESS>
          Who may open it: quark (default), password or open

          Possible values:
          - quark:    Signed-in Quark users: the owner, admins and --allow-user names
          - password: Anyone with the password kept in one of your secrets
          - open:     Anyone who can reach the URL. Needs the public_services permission

      --allow-user <USERNAME>
          With --access quark: another user who may open it. Repeat for several

      --password-secret <SECRET>
          With --access password: the secret that holds the password

      --health-path <PATH>
          A path that answers 2xx when a replica is ready, like /healthz

      --env <KEY=VALUE>
          An environment variable, KEY=VALUE. Repeat for several. Not for secrets: use --secret

      --env-file <PATH>
          Read KEY=VALUE lines from a file (# comments allowed)

      --secret <NAME[:ENV]>
          One of your secrets as an environment variable: NAME, or NAME:ENV_VAR

      --volume <NAME:PATH[:SIZE][:ro]>
          Mount a volume: NAME:/path, with :SIZE to create it at that size and :ro for read-only

      --label <KEY=VALUE>
          A label, KEY=VALUE. Repeat for several

      --metrics-port <PORT>
          Quark scrapes Prometheus metrics from this port

      --metrics-path <PATH>
          The metrics path. Default /metrics

      --metrics-interval <DURATION>
          Time between scrapes. Default 15s

      --node <NODE>
          Run only on this node

      --pool <POOL>
          Run only on nodes of this pool

      --pipeline <PIPELINE>
          Group it under this pipeline name

      --arg <ARG>
          An argument for the image's entrypoint (replaces its default arguments). Repeat for
          several

      --dry-run
          Validate and estimate only; create nothing

      --wait
          Wait until it is running

      --timeout <DURATION>
          With --wait: give up after this long (exit 9)

      --idempotency-key <KEY>
          Make a retried command safe: the server answers a repeat with what the first one did.

          The command always sends an Idempotency-Key and reuses it across its own retries. Pass
          your own stable key (any string up to 128 characters) when you may run the whole command
          again, for example after exit 4. Keys are kept for 24 hours.

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark service create --name demo --image ada/demo:1 --port 8080 --cpu 1 --memory 1Gi
  quark service create --name api --image ada/api:3 --port 8000 --cpu 2 --memory 4Gi --persistent
  --health-path /healthz
  quark service create -f service.yaml --dry-run
```

### quark service list

List services

Your services, with state, replicas, rate, address and when a temporary one expires. --all shows
everyone's (admins).

```text
Usage: quark service list [OPTIONS]

Options:
      --state <STATE>
          deploying, running, degraded, stopped, suspended, expired or failed

      --pipeline <PIPELINE>
          Only services of this pipeline

      --user <USER>
          Another user's services (admins)

      --all
          Everyone's services

      --limit <N>
          Return at most this many items. 0 means all.

          Without it, a terminal shows the first 50 and the rest are fetched only when asked for;
          anywhere else every page is fetched, so nothing is cut off silently. When items are left
          behind, the JSON output carries next_cursor.

      --cursor <CURSOR>
          Start after this cursor, from the next_cursor of an earlier list

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark service list
  quark service list --state running -o name
```

### quark service get

Show a service: spec, state, addresses and cost.

Includes each replica's state, the private and public URLs, who may open them, and when a temporary
service expires.

```text
Usage: quark service get <SERVICE>

Arguments:
  <SERVICE>
          The service's id or name

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark service get demo
  quark service get demo -o yaml
```

### quark service logs

Print a service's logs

Prints the logs of every replica, or one with --replica. --follow keeps streaming and reconnects
when the stream drops.

```text
Usage: quark service logs [OPTIONS] <SERVICE>

Arguments:
  <SERVICE>


Options:
  -f, --follow
          Keep streaming until interrupted

      --tail <N>
          Only the last N lines

      --since <DURATION>
          Only lines from this long ago, like 15m

      --replica <N>
          Only this replica (0, 1, ...)

      --timestamps
          Prefix each line with its time

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark service logs demo --tail 100
  quark service logs demo --follow --replica 0
```

### quark service events

What happened to a service, oldest first.

Created, scaled, restarted, a replica crashed, exposed, extended, expired: each with its time and
reason.

```text
Usage: quark service events <SERVICE>

Arguments:
  <SERVICE>
          The service's id or name

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark service events demo
```

### quark service update

Change a service. A new image, resources or environment rolls the replicas.

--env adds or changes variables and keeps the others; --unset-env removes one. Resources not given
keep their current value.

```text
Usage: quark service update [OPTIONS] <SERVICE>

Arguments:
  <SERVICE>


Options:
      --image <IMAGE>
          A new image; rolls the replicas

      --replicas <N>
          Replicas

      --cpu <CPU>
          CPU per replica

      --memory <SIZE>
          Memory per replica

      --gpu <N>
          GPUs per replica

      --env <KEY=VALUE>
          Add or change an environment variable, KEY=VALUE. Repeat for several

      --unset-env <KEY>
          Remove an environment variable. Repeat for several

      --extend <DURATION>
          Push the expiry this far from now

      --persistent
          Keep it until deleted

      --temporary
          Make it temporary again

      --dry-run
          Show the change and its estimate without making it

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark service update demo --image ada/demo:2
  quark service update demo --memory 2Gi --env LOG_LEVEL=debug
  quark service update demo --persistent
```

### quark service scale

Set a service's replica count

Changes the number of replicas. Each replica is charged its rate. --dry-run shows the change and the
estimate of the scaled service.

```text
Usage: quark service scale [OPTIONS] <SERVICE> <REPLICAS>

Arguments:
  <SERVICE>


  <REPLICAS>


Options:
      --dry-run
          Show the change and its estimate without making it

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark service scale demo 3
```

### quark service stop

Stop a service's replicas and its charge, keeping its spec.

A stopped service costs nothing and answers nothing. quark service start brings it back with the
same spec and addresses.

```text
Usage: quark service stop <SERVICE>

Arguments:
  <SERVICE>
          The service's id or name

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark service stop demo
```

### quark service start

Start a stopped service again.

It comes back with the spec and addresses it had. A temporary service gets a fresh lifetime.

```text
Usage: quark service start <SERVICE>

Arguments:
  <SERVICE>
          The service's id or name

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark service start demo
  quark service start demo && quark service wait demo
```

### quark service restart

Restart a service's replicas one after another.

Replicas are replaced one at a time, so a service with more than one keeps answering. Use it after
changing a secret it reads.

```text
Usage: quark service restart <SERVICE>

Arguments:
  <SERVICE>
          The service's id or name

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark service restart demo
```

### quark service extend

Push a temporary service's expiry this far from now

A temporary service is deleted when its lifetime runs out. This sets the expiry to the given time
from now, within your policy's max_temporary_ttl.

```text
Usage: quark service extend <SERVICE> <DURATION>

Arguments:
  <SERVICE>


  <DURATION>


Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark service extend demo 4h
```

### quark service expose

Change how a service is reached: public or private, and who may open it.

With --access password the password lives in one of your secrets: name it with --password-secret, or
give the password on stdin with --password-stdin and it is stored in the secret \<service>-password
(or --password-secret) first. It never touches the command line.

```text
Usage: quark service expose [OPTIONS] <SERVICE>

Arguments:
  <SERVICE>


Options:
      --public
          Publish it on a public hostname

      --private
          Take it off its public hostname; it stays on the private gateway

      --hostname <HOSTNAME>
          The public hostname to use instead of <name>-<you>.<domain>

      --access <ACCESS>
          Who may open it: quark, password or open

          Possible values:
          - quark:    Signed-in Quark users: the owner, admins and --allow-user names
          - password: Anyone with the password kept in one of your secrets
          - open:     Anyone who can reach the URL. Needs the public_services permission

      --allow-user <USERNAME>
          With --access quark: another user who may open it. Repeat for several

      --password-secret <SECRET>
          With --access password: the secret that holds the password

      --password-stdin
          Read the password from stdin and store it in a secret

      --dry-run
          Show the change without making it

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark service expose demo --public
  printf '%s' "$PW" | quark service expose demo --public --access password --password-stdin
  quark service expose demo --access quark --allow-user grace --allow-user linus
  quark service expose demo --private
```

### quark service url

Print a service's URLs, one per line

Prints the service's addresses, one per line: any private gateway addresses and the public one if
published. --public or --private picks one.

```text
Usage: quark service url [OPTIONS] <SERVICE>

Arguments:
  <SERVICE>


Options:
      --public
          Only the public URL

      --private
          Only the private URL

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark service url demo
  quark service url demo --public
```

### quark service wait

Wait until a service is running (every replica ready).

Exit 0 when running, 1 when it failed, expired or was stopped, 9 on --timeout.

```text
Usage: quark service wait [OPTIONS] <SERVICE>

Arguments:
  <SERVICE>


Options:
      --timeout <DURATION>
          Give up after this long (30s, 10m, 2h) and exit 9. Nothing is cancelled. Default: no limit

      --interval <DURATION>
          How often to check, like 5s. Default 2s

          [default: 2s]

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark service wait demo --timeout 5m
```

### quark service delete

Delete a service

Stops the service and removes it, its addresses and its records. Volumes it mounted are kept.

```text
Usage: quark service delete [OPTIONS] <SERVICE>

Arguments:
  <SERVICE>


Options:
  -y, --yes
          Do it without asking. Required when no one is at a terminal to answer

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark service delete demo --yes
```

## quark apply

Apply a manifest: jobs, services, dashboards and controls, all or nothing.

In a manifest, jobs name each other in `after`, and dashboards and controls name its jobs and
services, by name. --dry-run prints the plan: each item's estimate, the total most it can cost, the
services' rate, and every violation with its field. --replace first cancels and removes what an
earlier apply of the same pipeline left unfinished. --wait waits for the pipeline to finish (exit 1
if it fails).

```text
Usage: quark apply [OPTIONS] --file <FILE>

Options:
  -f, --file <FILE>
          The manifest, YAML or JSON; `-` reads stdin

      --dry-run
          Validate and print the plan; create nothing

      --replace
          First cancel and remove what an earlier apply of this pipeline left unfinished

      --wait
          Wait for the pipeline to finish; exit 1 if it fails

      --timeout <DURATION>
          With --wait: give up after this long (exit 9)

      --idempotency-key <KEY>
          Make a retried command safe: the server answers a repeat with what the first one did.

          The command always sends an Idempotency-Key and reuses it across its own retries. Pass
          your own stable key (any string up to 128 characters) when you may run the whole command
          again, for example after exit 4. Keys are kept for 24 hours.

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark apply -f pipeline.yaml --dry-run
  quark apply -f pipeline.yaml
  quark apply -f pipeline.yaml --replace --wait --timeout 6h
  cat pipeline.json | quark apply -f -

Manifest fields: quark explain manifest
```

## quark pipeline

List, watch and stop pipelines: what one manifest created

```text
Usage: quark pipeline <COMMAND>

Commands:
  list    List pipelines [alias: ls]
  get     Show a pipeline with its jobs, services, dashboards and controls
  cancel  Cancel a pipeline's unfinished jobs and stop its services
  delete  Remove everything a pipeline created [alias: rm]
  wait    Wait until a pipeline finishes. Exit 0 succeeded, 1 failed or cancelled, 9 timeout
  help    Print this message or the help of the given subcommand(s)

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark pipeline list
  quark pipeline get nightly
  quark pipeline wait nightly --timeout 6h
  quark pipeline cancel nightly --yes
```

### quark pipeline list

List pipelines

Each pipeline with its state (running until every job finished), how many jobs and services it has,
and what it has cost.

```text
Usage: quark pipeline list [OPTIONS]

Options:
      --limit <N>
          Return at most this many items. 0 means all.

          Without it, a terminal shows the first 50 and the rest are fetched only when asked for;
          anywhere else every page is fetched, so nothing is cut off silently. When items are left
          behind, the JSON output carries next_cursor.

      --cursor <CURSOR>
          Start after this cursor, from the next_cursor of an earlier list

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark pipeline list
  quark pipeline list --json
```

### quark pipeline get

Show a pipeline with its jobs, services, dashboards and controls

Its jobs with their states and reasons, its services, dashboards and controls.

```text
Usage: quark pipeline get <NAME>

Arguments:
  <NAME>


Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark pipeline get sweep
  quark pipeline get sweep -o yaml
```

### quark pipeline cancel

Cancel a pipeline's unfinished jobs and stop its services

Finished jobs keep their results. Re-applying the manifest starts the pipeline again.

```text
Usage: quark pipeline cancel [OPTIONS] <NAME>

Arguments:
  <NAME>


Options:
  -y, --yes
          Do it without asking. Required when no one is at a terminal to answer

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark pipeline cancel sweep --yes
```

### quark pipeline delete

Remove everything a pipeline created

Removes its jobs' records, its services, dashboards and controls. A pipeline with unfinished work
must be cancelled first.

```text
Usage: quark pipeline delete [OPTIONS] <NAME>

Arguments:
  <NAME>


Options:
  -y, --yes
          Do it without asking. Required when no one is at a terminal to answer

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark pipeline delete sweep --yes
```

### quark pipeline wait

Wait until a pipeline finishes. Exit 0 succeeded, 1 failed or cancelled, 9 timeout

Exit 0 when all succeeded, 1 when one failed or was cancelled (the failed jobs are listed), 9 when
--timeout passed first. Nothing is cancelled by a timeout.

```text
Usage: quark pipeline wait [OPTIONS] <NAME>

Arguments:
  <NAME>


Options:
      --timeout <DURATION>
          Give up after this long (30s, 10m, 2h) and exit 9. Nothing is cancelled. Default: no limit

      --interval <DURATION>
          How often to check, like 5s. Default 2s

          [default: 2s]

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark pipeline wait sweep --timeout 6h
```

## quark image

Push and manage images in Quark's registry.

Repositories are \<owner>/\<name>; you push to your own. In a spec, `image: ada/train:1` names a tag
here.

```text
Usage: quark image <COMMAND>

Commands:
  push       Push an image to Quark's registry, with no Docker daemon in the path of the bytes
  list       List repositories [alias: ls]
  get        Show a repository
  tags       List a repository's tags, newest first
  delete     Delete a tag (owner/name:tag) or a whole repository (owner/name) [alias: rm]
  retention  Show or set which tags of a repository are kept
  help       Print this message or the help of the given subcommand(s)

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark image push ada/train:1 --docker train:latest
  quark image push ada/train:1 --from train.tar
  quark image list
  quark image tags ada/train
  quark image retention ada/train --keep-last 5
  quark image delete ada/train:old --yes
```

### quark image push

Push an image to Quark's registry, with no Docker daemon in the path of the bytes.

The source is a `docker save` or `podman save` archive, an OCI layout directory or archive (--from),
or a local Docker image (--docker, which runs `docker save` for you and streams it to a temporary
file). The command speaks the registry protocol itself: it checks which blobs the registry has,
mounts them from your other repositories when it can, uploads the rest in chunks that resume after a
failure (also across runs), verifies every digest, and pushes the manifest and, for a multi-platform
image, the index.

Before anything is uploaded, the image's platforms are compared with the cluster's node
architectures; an image no node can run is refused unless --force.

```text
Usage: quark image push [OPTIONS] <REFERENCE>

Arguments:
  <REFERENCE>
          Where to push: owner/name:tag (the tag defaults to latest). A registry host in front is
          allowed

Options:
      --from <PATH>
          An image archive (docker save, podman save, OCI tar, optionally gzipped) or an OCI layout
          directory

      --docker <IMAGE>
          A local Docker image to save and push, like train:latest

      --force
          Push even if no node of the cluster can run the image's platforms

      --registry <URL>
          Push to this registry address instead of the server's own (/v2/ on the server)

      --mount-from <REPOSITORY>
          Also try to mount existing blobs from this repository. Repeat for several

      --chunk-size <SIZE>
          Upload chunk size. Default 16Mi

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark image push ada/train:1 --docker train:latest
  docker save train:latest -o train.tar && quark image push ada/train:1 --from train.tar
  quark image push ada/train:1 --from ./oci-layout
  podman save --format oci-archive train -o train.tar && quark image push ada/train:1 --from
  train.tar

The JSON result: {"reference", "repository", "tag", "digest", "media_type", "platforms",
"size_bytes", "blobs": {"uploaded", "mounted", "existing"}}
```

### quark image list

List repositories

Repositories with their tag count, size, and when they were last pushed and pulled.

```text
Usage: quark image list [OPTIONS]

Options:
      --user <USER>
          Only this user's repositories

      --limit <N>
          Return at most this many items. 0 means all.

          Without it, a terminal shows the first 50 and the rest are fetched only when asked for;
          anywhere else every page is fetched, so nothing is cut off silently. When items are left
          behind, the JSON output carries next_cursor.

      --cursor <CURSOR>
          Start after this cursor, from the next_cursor of an earlier list

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark image list
  quark image list --user grace
```

### quark image get

Show a repository

Shows the repository's owner, tags, size, timestamps and the retention rule that prunes it.

```text
Usage: quark image get <REPOSITORY>

Arguments:
  <REPOSITORY>
          owner/name

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark image get ada/train
```

### quark image tags

List a repository's tags, newest first

Each tag with its digest, size, platforms, when it was pushed, and how many queued or running
workloads use it (a tag in use is never pruned). The reference column is what to write in a spec.

```text
Usage: quark image tags <REPOSITORY>

Arguments:
  <REPOSITORY>
          owner/name

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark image tags ada/train
  quark image tags ada/train --json
```

### quark image delete

Delete a tag (owner/name:tag) or a whole repository (owner/name)

Deleting a tag removes the name; the layers go at the next garbage collection unless another tag
uses them. A tag in use by a queued or running workload cannot be deleted.

```text
Usage: quark image delete [OPTIONS] <REFERENCE>

Arguments:
  <REFERENCE>
          owner/name:tag, or owner/name for the whole repository

Options:
  -y, --yes
          Do it without asking. Required when no one is at a terminal to answer

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark image delete ada/train:1 --yes
  quark image delete ada/train --yes
```

### quark image retention

Show or set which tags of a repository are kept.

A tag is kept if any rule keeps it: the newest --keep-last, those pushed or pulled within
--keep-within, and those matching a --keep-tag pattern (\* matches anything). Untagged images go
after --untagged-after. Tags in use are never removed. With no flags, prints the rule.

```text
Usage: quark image retention [OPTIONS] <REPOSITORY>

Arguments:
  <REPOSITORY>


Options:
      --keep-last <N>
          Keep the N most recently pushed tags

      --keep-within <DURATION>
          Keep tags pushed or pulled within this long, like 14d

      --keep-tag <PATTERN>
          Always keep tags matching this pattern (`*` matches anything). Repeat for several

      --untagged-after <DURATION>
          Remove images no tag points to after this long. Default 24h

      --clear
          Remove the repository's own rule; the platform default applies

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark image retention ada/train
  quark image retention ada/train --keep-last 5 --keep-within 14d --keep-tag 'release-*'
  quark image retention ada/train --clear
```

## quark registry

Registry storage, garbage collection, and docker login

```text
Usage: quark registry <COMMAND>

Commands:
  status  Storage used, repositories, tags, and the last garbage collection
  gc      Run garbage collection now (admins)
  login   Configure `docker login` for Quark's registry with your token
  help    Print this message or the help of the given subcommand(s)

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark registry status
  quark registry login
  quark registry gc
```

### quark registry status

Storage used, repositories, tags, and the last garbage collection

Repositories, tags and bytes stored, the platform's quota if any, and the last garbage collection.

```text
Usage: quark registry status

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark registry status
```

### quark registry gc

Run garbage collection now (admins)

Applies retention rules and removes layers no tag references. Runs on a schedule anyway; this runs
it now and prints what it removed. Admins only.

```text
Usage: quark registry gc

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark registry gc --json
```

### quark registry login

Configure `docker login` for Quark's registry with your token.

Runs `docker login <push host> --username <you> --password-stdin` and passes the token on stdin, so
it never appears in a process list. The token needs the registry scope.

```text
Usage: quark registry login [OPTIONS]

Options:
      --dry-run
          Print the docker command instead of running it (the token is not printed)

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark registry login
  quark registry login --dry-run
```

## quark secret

Manage secrets: values workloads get as environment variables.

Values are write-only: set here, used by workloads, never read back. A value is read from stdin (the
default), a file, or an environment variable, never from the command line.

```text
Usage: quark secret <COMMAND>

Commands:
  set     Set a secret's value, creating it if needed
  list    List secrets (names only) and what uses them [alias: ls]
  delete  Delete a secret. [alias: rm]
  help    Print this message or the help of the given subcommand(s)

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  printf '%s' "$HF_TOKEN" | quark secret set hf-token
  quark secret set tls-key --from-file key.pem
  quark secret set api-key --from-env API_KEY
  quark secret list
  quark secret delete hf-token --yes
```

### quark secret set

Set a secret's value, creating it if needed

The value comes from stdin (the default), --from-file or --from-env, never from the command line,
where it would land in shell history and process lists. One trailing newline is dropped unless
--keep-newline. Running workloads see the new value after a restart.

```text
Usage: quark secret set [OPTIONS] <NAME>

Arguments:
  <NAME>


Options:
      --from-file <PATH>
          Read the value from this file

      --from-env <VAR>
          Read the value from this environment variable

      --keep-newline
          Keep a trailing newline read from stdin or a file (it is dropped by default)

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  printf '%s' "$HF_TOKEN" | quark secret set hf-token
  quark secret set tls-key --from-file key.pem --keep-newline
  quark secret set api-key --from-env API_KEY
```

### quark secret list

List secrets (names only) and what uses them

Each secret with its size and when it was last changed. Workloads get a secret through `secrets` in
their spec (--secret NAME\[:ENV\]).

```text
Usage: quark secret list

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark secret list
  quark secret list --json
```

### quark secret delete

Delete a secret.

Workloads that name it in their spec fail to start until it exists again.

```text
Usage: quark secret delete [OPTIONS] <NAME>

Arguments:
  <NAME>


Options:
  -y, --yes
          Do it without asking. Required when no one is at a terminal to answer

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark secret delete hf-token --yes
```

## quark volume

List and delete volumes. A volume is created the first time a spec mounts it

```text
Usage: quark volume <COMMAND>

Commands:
  list    List your volumes. [alias: ls]
  delete  Delete a volume and its data. Refused while it is mounted [alias: rm]
  help    Print this message or the help of the given subcommand(s)

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark volume list
  quark volume delete scratch --yes
```

### quark volume list

List your volumes.

Each volume with its size, the workloads using it, and when it was created. A volume is created the
first time a spec mounts it and kept until deleted.

```text
Usage: quark volume list

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark volume list
  quark volume list --json
```

### quark volume delete

Delete a volume and its data. Refused while it is mounted

Removes the volume and its data. A volume mounted by a queued or running workload cannot be deleted.

```text
Usage: quark volume delete [OPTIONS] <NAME>

Arguments:
  <NAME>


Options:
  -y, --yes
          Do it without asking. Required when no one is at a terminal to answer

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark volume delete data --yes
```

## quark dashboard

Create and open metrics dashboards.

A dashboard is a list of charts, each a PromQL query. $job, $service and $pipeline in a query are
replaced by the dashboard's target. Members' queries only see their own series.

```text
Usage: quark dashboard <COMMAND>

Commands:
  create  Create a dashboard from flags or a file
  list    List dashboards. [alias: ls]
  get     Show a dashboard's spec and addresses.
  update  Replace a dashboard's spec from a file
  delete  Delete a dashboard. [alias: rm]
  url     Print the dashboard's address
  help    Print this message or the help of the given subcommand(s)

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark dashboard create --name train --job train \
      --chart 'title=Loss;query=train_loss{quark_id="$job"}' \
      --chart 'title=GPU;query=avg(gpu_utilization{quark_id="$job"});kind=gauge;unit=percentunit'
  quark dashboard create -f dashboard.yaml
  quark dashboard url train

Fields: quark explain dashboards
```

### quark dashboard create

Create a dashboard from flags or a file

From a file (-f) or flags. Targets (--job, --service, --pipeline) scope the dashboard's queries;
each --chart is title=...;query=...;kind;unit;legend;width (see quark explain dashboards). Include
at least one chart.

```text
Usage: quark dashboard create [OPTIONS]

Options:
  -f, --file <FILE>
          A DashboardSpec in YAML or JSON; `-` reads stdin

      --name <NAME>
          Unique among your dashboards

      --title <TITLE>
          The heading people see. Default: the name

      --job <JOB>
          The job its $job stands for, by id or name

      --service <SERVICE>
          The service its $service stands for

      --pipeline <PIPELINE>
          The pipeline its $pipeline stands for

      --chart <CHART>
          A chart:
          title=...;query=...[;kind=timeseries|stat|gauge|bar|table][;unit=...][;legend=...][;width=1-24]

      --idempotency-key <KEY>
          Make a retried command safe: the server answers a repeat with what the first one did.

          The command always sends an Idempotency-Key and reuses it across its own retries. Pass
          your own stable key (any string up to 128 characters) when you may run the whole command
          again, for example after exit 4. Keys are kept for 24 hours.

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark dashboard create --name loss --job train --chart
  'title=Loss;query=train_loss{quark_id="$job"}'
  quark dashboard create -f dashboard.yaml
```

### quark dashboard list

List dashboards.

Your dashboards and the platform's, with what they chart.

```text
Usage: quark dashboard list

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark dashboard list
```

### quark dashboard get

Show a dashboard's spec and addresses.

With -o yaml the spec can be edited and given back to quark dashboard update -f.

```text
Usage: quark dashboard get <DASHBOARD>

Arguments:
  <DASHBOARD>
          The dashboard's id or name

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark dashboard get train
  quark dashboard get train -o yaml > train.yaml
```

### quark dashboard update

Replace a dashboard's spec from a file

Replaces the dashboard's spec with the file's. Start from quark dashboard get NAME -o yaml.

```text
Usage: quark dashboard update --file <FILE> <DASHBOARD>

Arguments:
  <DASHBOARD>


Options:
  -f, --file <FILE>
          The whole DashboardSpec in YAML or JSON; `-` reads stdin. It replaces the current one

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark dashboard update train -f train.yaml
```

### quark dashboard delete

Delete a dashboard.

Removes the dashboard. The metrics it charted are kept.

```text
Usage: quark dashboard delete [OPTIONS] <DASHBOARD>

Arguments:
  <DASHBOARD>


Options:
  -y, --yes
          Do it without asking. Required when no one is at a terminal to answer

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark dashboard delete train --yes
```

### quark dashboard url

Print the dashboard's address

Prints the dashboard's address. --embed prints the address for embedding in another page.

```text
Usage: quark dashboard url [OPTIONS] <DASHBOARD>

Arguments:
  <DASHBOARD>


Options:
      --embed
          The embedded Grafana view instead of the dashboard page

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark dashboard url train
  quark dashboard url train --embed
```

## quark metrics

Query metrics with PromQL

```text
Usage: quark metrics <COMMAND>

Commands:
  query  Run an instant query, or a range query with --since or --start/--end
  help   Print this message or the help of the given subcommand(s)

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark metrics query 'train_loss'
  quark metrics query 'rate(requests_total[5m])' --since 1h --step 1m
  quark metrics query 'up' --start 2026-01-01T00:00:00Z --end 2026-01-01T06:00:00Z --step 5m --json
```

### quark metrics query

Run an instant query, or a range query with --since or --start/--end

Runs a PromQL query over the metrics you may see: your workloads' own metrics and the platform's
figures about them. --since (default 1h) or --start/--end set the range; --step defaults to about a
hundredth of it. --job, --service and --pipeline take your name for a thing (or its id) and let the
query say $job, $service and $pipeline: the first two stand for the id, to match with quark_id.

```text
Usage: quark metrics query [OPTIONS] <QUERY>

Arguments:
  <QUERY>


Options:
      --since <DURATION>
          A range query over the last DURATION

      --start <TIME>
          Range start, RFC 3339

      --end <TIME>
          Range end, RFC 3339

      --step <DURATION>
          Seconds between points of a range query. Default: about 100 points

      --job <JOB>
          The job that `$job` in the query stands for: its id, or your name for it

      --service <SERVICE>
          The service that `$service` in the query stands for: its id, or your name for it

      --pipeline <PIPELINE>
          The pipeline that `$pipeline` in the query stands for

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark metrics query 'rate(steps_total[5m])' --since 2h
  quark metrics query 'pod_memory_working_set_bytes{quark_id="$job"}' --job train --start
  2026-01-05T09:00:00Z --end 2026-01-05T12:00:00Z --json
```

## quark control

Create control pages: buttons that start, stop or restart chosen jobs and services.

A control lets someone without a Quark account act on exactly those workloads and nothing else. It
is always behind Quark sign-in or a password.

```text
Usage: quark control <COMMAND>

Commands:
  create  Create a control page from flags or a file
  list    List control pages. [alias: ls]
  get     Show a control page.
  delete  Delete a control page. [alias: rm]
  url     Print the control page's URLs
  help    Print this message or the help of the given subcommand(s)

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark control create --name demo-ctl --service demo --access password --password-secret demo-pw
  --public
  quark control create --name train-ctl --job train --action start --action stop --action logs --ttl
  1d
  quark control url demo-ctl
```

### quark control create

Create a control page from flags or a file

A control page lets people who do not use Quark start, stop, restart or watch chosen jobs and
services. Name targets with --job and --service; limit what it may do with --action. Access works as
for services (quark explain service-spec).

```text
Usage: quark control create [OPTIONS]

Options:
  -f, --file <FILE>
          A ControlSpec in YAML or JSON; `-` reads stdin

      --name <NAME>
          Unique among your control pages

      --title <TITLE>
          The heading people see. Default: the name

      --job <JOB>
          A job it acts on, by id or name. Repeat for several

      --service <SERVICE>
          A service it acts on, by id or name. Repeat for several

      --action <ACTION>
          What its buttons may do. Default: everything that applies

          [possible values: start, stop, restart, logs]

      --access <ACCESS>
          quark (default) or password

          [possible values: quark, password]

      --allow-user <USERNAME>
          With --access quark: another user who may use it. Repeat for several

      --password-secret <SECRET>
          With --access password: the secret that holds the password

      --public
          Also publish it on a public hostname under an integration's domain

      --hostname <HOSTNAME>
          The public hostname to use instead of the default

      --ttl <DURATION>
          Remove the page after this long

      --idempotency-key <KEY>
          Make a retried command safe: the server answers a repeat with what the first one did.

          The command always sends an Idempotency-Key and reuses it across its own retries. Pass
          your own stable key (any string up to 128 characters) when you may run the whole command
          again, for example after exit 4. Keys are kept for 24 hours.

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark control create --name demo-control --service demo --action start --action stop --ttl 7d
  quark control create --name sweep --job train --public --access password --password-secret
  demo-password
```

### quark control list

List control pages.

Each page with the jobs and services it controls, the actions it offers, its addresses and when it
expires. Yours by default; --all shows everyone's to an admin.

```text
Usage: quark control list [OPTIONS]

Options:
      --all
          Everyone's control pages (admins)

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark control list
  quark control list --all
```

### quark control get

Show a control page.

Its spec, addresses, access and expiry.

```text
Usage: quark control get <CONTROL>

Arguments:
  <CONTROL>
          The control's id or name

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark control get demo -o yaml
```

### quark control delete

Delete a control page.

Removes the page. The jobs and services it controlled are not touched.

```text
Usage: quark control delete [OPTIONS] <CONTROL>

Arguments:
  <CONTROL>


Options:
  -y, --yes
          Do it without asking. Required when no one is at a terminal to answer

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark control delete demo --yes
```

### quark control url

Print the control page's URLs

Prints the control page's addresses, one per line.

```text
Usage: quark control url <CONTROL>

Arguments:
  <CONTROL>
          The control's id or name

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark control url demo
```

## quark integration

Connect domains so services can be published on public hostnames

```text
Usage: quark integration <COMMAND>

Commands:
  list        List the domains services can be published under. [alias: ls]
  get         Show an integration.
  check       Test it again: the token, the zone and the tunnel, or that the domain leads to Quark
  remove      Remove an integration. A tunnel and DNS records Quark made for it go with it [alias:
              rm]
  cloudflare  Cloudflare integrations
  domain      Domains whose route to Quark is made outside it
  help        Print this message or the help of the given subcommand(s)

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark integration cloudflare add --name main --account-id 0123abcd --zone example.com --token-file
  cf.token
  quark integration domain add --name main --domain apps.example.com --tunnel-token-file
  tunnel.token --platform
  quark integration list
  quark integration check int-4kz7n2qf8m
  quark integration remove int-4kz7n2qf8m --yes
```

### quark integration list

List the domains services can be published under.

Each integration with its domain, scope (yours or the platform's), status and how many hostnames it
carries.

```text
Usage: quark integration list

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark integration list
```

### quark integration get

Show an integration.

Its kind, domain, tunnel, whether Quark runs the tunnel's connector, its status and how many
hostnames it carries.

```text
Usage: quark integration get <ID>

Arguments:
  <ID>


Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark integration get int-4kz7n2qf8m
```

### quark integration check

Test it again: the token, the zone and the tunnel, or that the domain leads to Quark

Tests it again and prints the result: the token, the zone and the tunnel of a Cloudflare
integration, and for every kind that a name under the domain leads to this Quark. Exit 1 when the
integration does not work, with the reason.

```text
Usage: quark integration check <ID>

Arguments:
  <ID>


Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark integration check int-4kz7n2qf8m
```

### quark integration remove

Remove an integration. A tunnel and DNS records Quark made for it go with it

Removes the integration with the tunnel and the DNS records Quark created for it; a route made
outside Quark is left alone. Refused while services are published through it.

```text
Usage: quark integration remove [OPTIONS] <ID>

Arguments:
  <ID>


Options:
  -y, --yes
          Do it without asking. Required when no one is at a terminal to answer

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark integration remove int-4kz7n2qf8m --yes
```

### quark integration cloudflare

Cloudflare integrations

```text
Usage: quark integration cloudflare <COMMAND>

Commands:
  add   Connect a Cloudflare zone. The API token is read from stdin, a file or a variable
  help  Print this message or the help of the given subcommand(s)

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  printf '%s' "$CF_TOKEN" | quark integration cloudflare add --name main --account-id ACCOUNT --zone
  example.com
```

### quark integration cloudflare add

Connect a Cloudflare zone. The API token is read from stdin, a file or a variable.

The token needs Cloudflare Tunnel edit for the account, and DNS edit and Zone read for the zone. It
is stored encrypted and never returned. Quark makes the tunnel, its routes and its DNS records, and
runs the tunnel's connector.

```text
Usage: quark integration cloudflare add [OPTIONS] --name <NAME> --account-id <ACCOUNT_ID> --zone <ZONE>

Options:
      --name <NAME>
          What to call the integration

      --account-id <ACCOUNT_ID>
          The Cloudflare account id (on the account's overview page)

      --zone <ZONE>
          The zone (domain) its DNS records go in, like example.com

      --domain <DOMAIN>
          Publish under this domain (the zone or a subdomain). Default: the zone

      --platform
          For every user (admins). Default: your own

      --token-file <PATH>
          A file holding the API token. Without it or --token-env the token is read from stdin

      --token-env <VAR>
          An environment variable holding the API token

      --idempotency-key <KEY>
          Make a retried command safe: the server answers a repeat with what the first one did.

          The command always sends an Idempotency-Key and reuses it across its own retries. Pass
          your own stable key (any string up to 128 characters) when you may run the whole command
          again, for example after exit 4. Keys are kept for 24 hours.

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark integration cloudflare add --name main --account-id 0123abcd --zone example.com --token-file
  cf.token
  printf '%s' "$CF_TOKEN" | quark integration cloudflare add --name main --account-id 0123abcd
  --zone example.com --domain apps.example.com --platform
```

### quark integration domain

Domains whose route to Quark is made outside it

```text
Usage: quark integration domain <COMMAND>

Commands:
  add   Publish services under a domain that already leads to Quark's public gateway
  help  Print this message or the help of the given subcommand(s)

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark integration domain add --name main --domain apps.example.com --tunnel-token-file
  tunnel.token --platform
```

### quark integration domain add

Publish services under a domain that already leads to Quark's public gateway.

For a tunnel, or any proxy, whose routes and DNS records are kept outside Quark: a wildcard for the
domain must lead to the gateway, and Quark changes nothing outside the cluster. Given the tunnel's
token, Quark runs the tunnel's connector itself. The token is stored encrypted and never returned.

```text
Usage: quark integration domain add [OPTIONS] --name <NAME> --domain <DOMAIN>

Options:
      --name <NAME>
          What to call the integration

      --domain <DOMAIN>
          The domain to publish under, like apps.example.com

      --platform
          For every user (admins). Default: your own

      --tunnel-token-file <PATH>
          A file holding the tunnel's token, for Quark to run the tunnel's connector

      --tunnel-token-env <VAR>
          An environment variable holding the tunnel's token

      --tunnel-token-stdin
          Read the tunnel's token from stdin

      --idempotency-key <KEY>
          Make a retried command safe: the server answers a repeat with what the first one did.

          The command always sends an Idempotency-Key and reuses it across its own retries. Pass
          your own stable key (any string up to 128 characters) when you may run the whole command
          again, for example after exit 4. Keys are kept for 24 hours.

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark integration domain add --name main --domain apps.example.com --platform
  quark integration domain add --name main --domain apps.example.com --tunnel-token-file
  tunnel.token --platform
  printf '%s' "$TUNNEL_TOKEN" | quark integration domain add --name mine --domain ada.example.com
  --tunnel-token-stdin
```

## quark node

See and adjust the cluster's nodes

```text
Usage: quark node <COMMAND>

Commands:
  list  List the cluster's nodes. [alias: ls]
  get   Show a node.
  set   Change a node's pool, reserve, or whether Quark places new work there (admins)
  help  Print this message or the help of the given subcommand(s)

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark node list
  quark node get gpu-1
  quark node set gpu-1 --pool gpu --reserve-cpu 2 --reserve-memory 4Gi
  quark node set cpu-3 --schedulable false
```

### quark node list

List the cluster's nodes.

Each node with its pool, state, architecture, free and total resources, and the rate of what runs on
it.

```text
Usage: quark node list

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark node list
  quark node list --json
```

### quark node get

Show a node.

Capacity, what is allocatable, the reserve Quark keeps back, what other pods and Quark workloads
hold, live usage, labels and the workloads on it.

```text
Usage: quark node get <NAME>

Arguments:
  <NAME>


Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark node get worker-1
```

### quark node set

Change a node's pool, reserve, or whether Quark places new work there (admins)

Admins only. --schedulable false drains a node: running work stays, nothing new goes there. --pool
moves it to another pool. The --reserve-\* flags change what Quark keeps back for the machine; flags
not given keep their values.

```text
Usage: quark node set [OPTIONS] <NAME>

Arguments:
  <NAME>


Options:
      --pool <POOL>
          Put it in this pool. Policies can limit who uses a pool

      --schedulable <BOOL>
          false drains it: running work stays, new work goes elsewhere

          [possible values: true, false]

      --reserve-cpu <CPU>
          CPU held back from Quark on this node

      --reserve-memory <SIZE>
          Memory held back from Quark on this node

      --reserve-gpu <N>
          GPUs held back from Quark on this node

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark node set worker-1 --schedulable false
  quark node set worker-2 --pool gpu --reserve-cpu 2 --reserve-memory 8Gi
```

## quark capacity

Show the platform's capacity: what is free, held and queued

Per pool: total, reserved, held and free resources, the rate in use, and the queued work waiting for
room.

```text
Usage: quark capacity

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark capacity
  quark capacity --json
```

## quark usage

Show compute-unit usage: yours, a user's, every user's or every node's.

Usage is the rate each workload was admitted with times how long it ran; reservations are what
running work has set aside. --by breaks usage down over time.

```text
Usage: quark usage [OPTIONS]

Options:
      --user <USER>
          Another user's usage (admins)

      --users
          Every user's usage (admins)

      --nodes
          Every node's usage

      --by <GROUP>
          A time series grouped by total, user, node, kind or workload

          [possible values: total, user, node, kind, workload]

      --from <TIME>
          Series start, RFC 3339. Default: 7 days ago

      --to <TIME>
          Series end, RFC 3339. Default: now

      --step <DURATION>
          Bucket size, at least 1h. Default 1d

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark usage
  quark usage --by kind --from 2026-01-01T00:00:00Z --step 1d
  quark usage --users
  quark usage --nodes
  quark usage --user grace
```

## quark user

Manage users and their policies (admins)

```text
Usage: quark user <COMMAND>

Commands:
  list       List users. [alias: ls]
  create     Create a user. Without a password the answer carries an invite link valid for 7 days
  get        Show a user, their policy and overrides.
  update     Change a user's email, display name or role.
  disable    Sign a user out everywhere and stop their work. Reversible with enable
  enable     Let a disabled user sign in again.
  delete     Delete a user. Refused while they have unfinished work unless --force [alias: rm]
  invite     Make a fresh invite link, ending earlier ones, and email it
  directory  Every active user's name and role (anyone may read it)
  policy     A user's policy: their role's defaults with their own overrides
  avatar     Set or remove a profile picture: your own, or anyone's for an admin
  help       Print this message or the help of the given subcommand(s)

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark user create grace --role member
  quark user policy set grace --max-priority urgent --cu-weekly 1000
  quark user policy set linus --unlimited cu-monthly --allow native-runtime
  quark user disable linus --yes

Policy fields: quark explain policy
```

### quark user list

List users.

Each user with role, status, and when they were created and last seen.

```text
Usage: quark user list [OPTIONS]

Options:
      --limit <N>
          Return at most this many items. 0 means all.

          Without it, a terminal shows the first 50 and the rest are fetched only when asked for;
          anywhere else every page is fetched, so nothing is cut off silently. When items are left
          behind, the JSON output carries next_cursor.

      --cursor <CURSOR>
          Start after this cursor, from the next_cursor of an earlier list

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark user list
  quark user list --json
```

### quark user create

Create a user. Without a password the answer carries an invite link valid for 7 days

With --password-stdin the account is ready to use; without, an invite link is printed for the user
to choose their password, and emailed to them when the server sends email and they have an address.
The output says whether the email went; the link works either way. The role defaults to member.

```text
Usage: quark user create [OPTIONS] <USERNAME>

Arguments:
  <USERNAME>


Options:
      --email <EMAIL>
          Their email address

      --display-name <DISPLAY_NAME>
          Their name as people see it

      --role <ROLE>
          admin, member (default) or viewer

      --password-stdin
          Read a password from stdin instead of sending an invite

      --no-email
          Do not email the invite link, even when the server sends email

      --idempotency-key <KEY>
          Make a retried command safe: the server answers a repeat with what the first one did.

          The command always sends an Idempotency-Key and reuses it across its own retries. Pass
          your own stable key (any string up to 128 characters) when you may run the whole command
          again, for example after exit 4. Keys are kept for 24 hours.

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark user create grace --email grace@example.com --role member
  quark user create grace --email grace@example.com --no-email
  printf '%s' "$PASSWORD" | quark user create linus --password-stdin
```

### quark user get

Show a user, their policy and overrides.

Their role, status and the effective policy, with the fields overridden for them marked.

```text
Usage: quark user get <USERNAME>

Arguments:
  <USERNAME>


Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark user get grace
```

### quark user update

Change a user's email, display name or role.

Users may change their own email and display name; the role is for admins.

```text
Usage: quark user update [OPTIONS] <USERNAME>

Arguments:
  <USERNAME>


Options:
      --email <EMAIL>
          A new email address

      --display-name <DISPLAY_NAME>
          A new display name

      --role <ROLE>
          admin, member or viewer

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark user update grace --role admin
  quark user update grace --display-name 'Grace H.'
```

### quark user disable

Sign a user out everywhere and stop their work. Reversible with enable

A disabled user is signed out everywhere and refused at sign-in. Their queued and running work is
stopped; their records stay.

```text
Usage: quark user disable [OPTIONS] <USERNAME>

Arguments:
  <USERNAME>


Options:
  -y, --yes
          Do it without asking. Required when no one is at a terminal to answer

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark user disable linus --yes
```

### quark user enable

Let a disabled user sign in again.

Their work does not come back by itself; they submit it again.

```text
Usage: quark user enable <USERNAME>

Arguments:
  <USERNAME>


Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark user enable linus
```

### quark user delete

Delete a user. Refused while they have unfinished work unless --force

Refused while the user has unfinished work, unless --force, which cancels and removes it. Usage
figures keep their history.

```text
Usage: quark user delete [OPTIONS] <USERNAME>

Arguments:
  <USERNAME>


Options:
      --force
          Cancel and remove their unfinished jobs and live services first

  -y, --yes
          Do it without asking. Required when no one is at a terminal to answer

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark user delete linus --yes
  quark user delete linus --force --yes
```

### quark user invite

Make a fresh invite link, ending earlier ones, and email it

Prints a one-time link the user opens to choose a password, and emails it to them when the server
sends email. Use it for a user created without one, or to reset a forgotten password. Earlier links
stop working. The output says whether the email went.

```text
Usage: quark user invite [OPTIONS] <USERNAME>

Arguments:
  <USERNAME>


Options:
      --no-email
          Do not email the link, even when the server sends email

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark user invite grace
  quark user invite grace --no-email --json
```

### quark user directory

Every active user's name and role (anyone may read it)

Every user's username, display name and role, which everyone may see: use it to find names for
--allow-user.

```text
Usage: quark user directory

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark user directory
```

### quark user policy

A user's policy: their role's defaults with their own overrides

```text
Usage: quark user policy <COMMAND>

Commands:
  get   Show the effective policy and which fields are overridden
  set   Override single policy fields for one user
  help  Print this message or the help of the given subcommand(s)

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark user policy get grace
  quark user policy set grace --max-priority urgent --cu-weekly 1000
```

### quark user policy get

Show the effective policy and which fields are overridden

Every field of the effective policy, and whether it comes from the role or is overridden for this
user.

```text
Usage: quark user policy get <USERNAME>

Arguments:
  <USERNAME>


Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark user policy get grace
  quark user policy get grace --json
```

### quark user policy set

Override single policy fields for one user.

Fields not named keep their current override (or the role default). --unlimited lifts a limit that
can be lifted (cu-weekly, cu-monthly, registry-quota, pools); --inherit drops an override so the
role default applies again; --reset drops them all.

```text
Usage: quark user policy set [OPTIONS] <USERNAME>

Arguments:
  <USERNAME>


Options:
      --allow <PERMISSION>
          Grant a permission: submit-jobs, preempt, native-runtime, create-services,
          persistent-services, public-services, push-images, manage-dashboards, own-integrations

      --deny <PERMISSION>
          Take a permission away. Same names as --allow

      --max-priority <PRIORITY>
          The highest priority they may use: low, normal, high or urgent

      --max-cpu <CPU>
          CPU per worker or replica

      --max-memory <SIZE>
          Memory per worker or replica

      --max-gpu <N>
          GPUs per worker or replica

      --max-workers <N>
          Workers per job

      --max-replicas <N>
          Replicas per service

      --max-runtime <DURATION>
          A job's longest max_runtime

      --max-temporary-ttl <DURATION>
          A temporary service's longest ttl

      --max-running-jobs <N>
          Jobs running at once

      --max-queued-jobs <N>
          Jobs waiting in the queue at once

      --max-services <N>
          Services at once

      --pools <POOLS>
          Node pools their work may use, comma-separated

      --cu-weekly <CU>
          Compute units per week

      --cu-monthly <CU>
          Compute units per month

      --registry-quota <SIZE>
          Total size of their images

      --unlimited <FIELD>
          Lift a limit: cu-weekly, cu-monthly, registry-quota or pools

      --inherit <FIELD>
          Drop an override so the role default applies. Any field name

      --reset
          Drop every override first

      --dry-run
          Show the result without saving it

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark user policy set grace --max-priority urgent --max-gpu 4 --cu-weekly 1000
  quark user policy set grace --allow public-services --deny native-runtime
  quark user policy set grace --unlimited cu-monthly --inherit max-cpu
  quark user policy set grace --pools gpu,cpu
```

### quark user avatar

Set or remove a profile picture: your own, or anyone's for an admin

```text
Usage: quark user avatar <COMMAND>

Commands:
  set     Set a profile picture from a file.
  remove  Remove a profile picture. [alias: rm]
  help    Print this message or the help of the given subcommand(s)

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark user avatar set ./me.png
  quark user avatar remove --yes
  quark user avatar remove --user grace --yes
```

### quark user avatar set

Set a profile picture from a file.

The file is sent as it is: a PNG, JPEG or WebP of at most 512 KiB, checked here and again by the
server, which reads the kind from the file itself. It is shown round, so a square picture shows
best; the dashboard can crop one. Prints the user afterwards.

```text
Usage: quark user avatar set [OPTIONS] <FILE>

Arguments:
  <FILE>
          A PNG, JPEG or WebP file of at most 512 KiB. A square picture shows best

Options:
      --user <USERNAME>
          Whose picture to set. Default: yours. Someone else's needs an admin

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark user avatar set ./me.png
  quark user avatar set ./grace.webp --user grace
```

### quark user avatar remove

Remove a profile picture.

People are drawn with their initials again. Removing a picture that is not there is not an error.

```text
Usage: quark user avatar remove [OPTIONS]

Options:
      --user <USERNAME>
          Whose picture to remove. Default: yours. Someone else's needs an admin

  -y, --yes
          Do it without asking. Required when no one is at a terminal to answer

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark user avatar remove --yes
  quark user avatar remove --user grace --yes
```

## quark settings

Read and change platform settings (admins change them).

Settings hold the compute-unit weights, each role's default policy, the queue's behaviour and the
defaults for specs. `set` changes single fields by path; `edit` opens the whole document in $EDITOR.

```text
Usage: quark settings <COMMAND>

Commands:
  get    Print the platform settings.
  set    Change settings by path (KEY=VALUE, values read as YAML), or replace them from a file
  edit   Edit the settings in $EDITOR and save them. Needs a terminal
  email  How the server sends email: show, set, test or turn off (admins only)
  help   Print this message or the help of the given subcommand(s)

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark settings get
  quark settings set queue.backfill=false defaults.job_max_runtime=8h
  quark settings set roles.member.cu_weekly=800
  quark settings set -f settings.yaml
  quark settings edit

Fields: quark explain settings
```

### quark settings get

Print the platform settings.

Compute-unit weights, each role's default policy, queue behaviour and spec defaults, as YAML on a
terminal.

```text
Usage: quark settings get

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark settings get
  quark settings get --json
```

### quark settings set

Change settings by path (KEY=VALUE, values read as YAML), or replace them from a file

Changes single settings by dotted path (values are read as YAML: numbers, true, lists), or replaces
them all with -f. Every key on a path must exist, so a typo is refused. Admins only. --dry-run
prints the result without saving it.

```text
Usage: quark settings set [OPTIONS] [KEY=VALUE]...

Arguments:
  [KEY=VALUE]...
          Like queue.backfill=false or cu.gpu=12

Options:
  -f, --file <FILE>
          Replace the whole document from YAML or JSON; `-` reads stdin

      --dry-run
          Show the result without saving it

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark settings set queue.backfill=false
  quark settings set cu.gpu=8 roles.member.max_gpu=2
  quark settings set -f settings.yaml --dry-run
```

### quark settings edit

Edit the settings in $EDITOR and save them. Needs a terminal

Opens the settings as YAML in $VISUAL or $EDITOR and saves them when the editor exits. Needs a
person at a terminal; scripts use quark settings set.

```text
Usage: quark settings edit

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark settings edit
  EDITOR=nano quark settings edit
```

### quark settings email

How the server sends email: show, set, test or turn off (admins only).

Email carries invite links, password resets and confirmations of a new address. When the server's
environment configures it (QUARK_MAIL_\*), these settings are read-only. Secrets are read from a
file, a named environment variable or stdin, never from the command line, and never shown again.

```text
Usage: quark settings email [COMMAND]

Commands:
  get   Show how email is sent, and who set it. Never a secret
  set   Send email through Amazon SES or an SMTP server
  test  Send a test email to your own address
  off   Stop sending email. Links are still shown to copy by hand
  help  Print this message or the help of the given subcommand(s)

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark settings email
  quark settings email set ses --from 'Quark <noreply@example.com>' --region eu-west-1
  --access-key-id AKIAIOSFODNN7EXAMPLE --secret-file ses.key
  printf '%s' "$SMTP_PASSWORD" | quark settings email set smtp --from noreply@example.com --host
  smtp.example.com --username quark --password-stdin
  quark settings email test
  quark settings email off --yes
```

### quark settings email get

Show how email is sent, and who set it. Never a secret

Whether email is on, what it goes through, the from address and who set it. Secrets are never shown:
only whether one is saved.

```text
Usage: quark settings email get

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark settings email get
  quark settings email get --json
```

### quark settings email set

Send email through Amazon SES or an SMTP server

Saves the email settings, sealed under the server's master key. Leaving out the secret keeps the one
saved for the same provider. Refused when the server's environment configures email (QUARK_MAIL_\*).

```text
Usage: quark settings email set <COMMAND>

Commands:
  ses   Amazon SES, through its SMTP interface. Needs a verified identity and an IAM user allowed
        ses:SendRawEmail on it
  smtp  Any SMTP server
  help  Print this message or the help of the given subcommand(s)

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark settings email set ses --from 'Quark <noreply@example.com>' --region eu-west-1
  --access-key-id AKIAIOSFODNN7EXAMPLE --secret-file ses.key
  quark settings email set smtp --from noreply@example.com --host smtp.example.com --username quark
  --password-file smtp.pw
```

### quark settings email set ses

Amazon SES, through its SMTP interface. Needs a verified identity and an IAM user allowed
ses:SendRawEmail on it

Sends through Amazon SES's SMTP interface (email-smtp.\<region>.amazonaws.com). The identity of the
from address must be verified in that region, and the IAM user needs ses:SendRawEmail on it. Quark
derives the SMTP password from the secret access key; the key comes from --secret-file, --secret-env
or --secret-stdin, never the command line.

```text
Usage: quark settings email set ses [OPTIONS] --from <FROM> --region <REGION> --access-key-id <ACCESS_KEY_ID>

Options:
      --from <FROM>
          The address mail comes from, which may carry a name: 'Quark <noreply@example.com>'

      --region <REGION>
          The region of the verified identity, like eu-west-1

      --access-key-id <ACCESS_KEY_ID>
          The IAM user's access key ID

      --port <PORT>
          465 (TLS, the default) or 587 (STARTTLS)

          [default: 465]

      --secret-file <PATH>
          A file holding the secret

      --secret-env <VAR>
          An environment variable holding the secret

      --secret-stdin
          Read the secret from stdin

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark settings email set ses --from 'Quark <noreply@example.com>' --region eu-west-1
  --access-key-id AKIAIOSFODNN7EXAMPLE --secret-file ses.key
  quark settings email set ses --from noreply@example.com --region us-east-1 --access-key-id
  AKIAIOSFODNN7EXAMPLE --port 587 --secret-env SES_SECRET
```

### quark settings email set smtp

Any SMTP server

Sends through any SMTP server. --security is starttls (the default, on 587), tls (on 465) or none
(port 25, only for a relay on a trusted network). The password comes from --password-file,
--password-env or --password-stdin; with no username, Quark does not sign in.

```text
Usage: quark settings email set smtp [OPTIONS] --from <FROM> --host <HOST>

Options:
      --from <FROM>
          The address mail comes from, which may carry a name: 'Quark <noreply@example.com>'

      --host <HOST>
          The SMTP server's host name

      --port <PORT>
          The port: 587 by default, 465 for --security tls

      --security <SECURITY>
          starttls (default), tls, or none for a relay on a trusted network

          [default: starttls]
          [possible values: tls, starttls, none]

      --username <USERNAME>
          The login, if the server wants one

          [default: ""]

      --password-file <PATH>
          The password: --password-file, --password-env or --password-stdin

      --password-env <VAR>
          An environment variable holding the password

      --password-stdin
          Read the password from stdin

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark settings email set smtp --from noreply@example.com --host smtp.example.com --username quark
  --password-file smtp.pw
  quark settings email set smtp --from noreply@example.com --host smtp.example.com --security tls
```

### quark settings email test

Send a test email to your own address

Sends a test email to your own address through the saved settings. When it fails, the mail server's
answer is the error (exit 4); it is not retried.

```text
Usage: quark settings email test

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark settings email test
```

### quark settings email off

Stop sending email. Links are still shown to copy by hand

Forgets the saved settings. Invites and resets still make links for an admin to pass on;
forgotten-password requests are refused.

```text
Usage: quark settings email off [OPTIONS]

Options:
  -y, --yes
          Do it without asking. Required when no one is at a terminal to answer

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark settings email off --yes
```

## quark audit

Read the audit log: who did what to what.

Members see their own actions; admins see everyone's.

```text
Usage: quark audit [OPTIONS]

Options:
      --actor <ACTOR>
          Only what this user did (`system` for the platform itself)

      --action <ACTION>
          Only this action, like job.submit or user.policy

      --target <TARGET>
          Only what was done to this, like j-4kz7n2qf8m or a username

      --since <TIME>
          From this time, RFC 3339 like 2026-01-01T00:00:00Z

      --until <TIME>
          Up to this time, RFC 3339

      --limit <N>
          Return at most this many items. 0 means all.

          Without it, a terminal shows the first 50 and the rest are fetched only when asked for;
          anywhere else every page is fetched, so nothing is cut off silently. When items are left
          behind, the JSON output carries next_cursor.

      --cursor <CURSOR>
          Start after this cursor, from the next_cursor of an earlier list

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark audit --limit 20
  quark audit --actor grace --action job.submit --since 2026-01-01T00:00:00Z
```

## quark events

Follow the change stream: one JSON object per line, whatever the output format.

Each line says what changed ({"topic", "id", "owner"}), not its new state; fetch it again to see
that. Reconnects by itself until interrupted.

```text
Usage: quark events [OPTIONS]

Options:
      --topic <TOPIC>
          Only these topics: jobs, services, pipelines, queue, nodes, users, images, registry,
          secrets, volumes, dashboards, integrations, controls, routes, settings

      --count <N>
          Stop after this many events

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark events
  quark events --topic jobs --topic services
```

## quark api

Send an authenticated request to any API route and print the answer, like `gh api`.

The path is under /api/v1 unless it starts with /api/, /v2/, /healthz or /readyz. The body comes
from --input (a file, or - for stdin) or from --field pairs. Failures exit like every other command.

```text
Usage: quark api [OPTIONS] <METHOD> <PATH>

Arguments:
  <METHOD>
          GET, POST, PUT, PATCH or DELETE

  <PATH>


Options:
  -q, --query <KEY=VALUE>
          A query parameter, key=value. Repeat for several

  -F, --field <KEY=VALUE>
          A JSON body field, key=value (the value is read as YAML: numbers, true, null). Repeat for
          several

      --input <FILE>
          The body from a file, or - for stdin

  -H, --header <HEADER>
          A header, Name: value. Repeat for several

  -i, --include
          Print the status line and headers on stderr

      --idempotency-key <KEY>
          Make a retried command safe: the server answers a repeat with what the first one did.

          The command always sends an Idempotency-Key and reuses it across its own retries. Pass
          your own stable key (any string up to 128 characters) when you may run the whole command
          again, for example after exit 4. Keys are kept for 24 hours.

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark api GET /queue
  quark api GET /jobs --query state=running --query limit=10
  quark api POST /estimate --input spec.json
  quark api PATCH /jobs/j-4kz7n2qf8m --field priority=high
  quark api GET /healthz
```

## quark doctor

Check that everything works: configuration, server, credentials, clock, versions, registry login.

Prints one line per check with what to do about each problem, and says when a newer release of the
command is known. Exit 0 when nothing failed, otherwise the exit code of the first failure.

```text
Usage: quark doctor

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark doctor
  quark doctor --json
```

## quark version

Print the command's version and the server's

The command's version, operating system and architecture, and the server's version when one is
configured. --client does not ask the server.

```text
Usage: quark version [OPTIONS]

Options:
      --client
          Only the command's own version; do not ask the server

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark version
  quark version --client --json
```

## quark update

Update this command to the newest release, or say whether there is one.

Reads the feed of the newest release and, when it names a newer version than this one, installs it
the way this copy was installed. A Homebrew installation is upgraded by Homebrew (brew update, then
brew upgrade). A release binary is replaced where it is, once the download has the size and the
SHA-256 the release names. A copy built from source is left alone, and the command says how to build
the new one. Nothing is ever replaced by an older or an equal version.

quark also does this by itself: at most once a day a command starts the check in the background,
where it cannot slow the command down or print into its output, and the next command says `quark
updated itself: 0.2.0 -> 0.2.1.` on stderr when a person is at a terminal. That is off with --auto
off, with QUARK_NO_UPDATE=1, whenever CI is set, for a Homebrew installation under
HOMEBREW_NO_AUTO_UPDATE, and for a copy that cannot replace itself; `quark update` by hand works in
every case.

Exit 0 when this is the newest version or the update went through, 4 when the feed or the download
could not be reached, 1 when the download was refused or this copy has to be updated another way.

```text
Usage: quark update [OPTIONS]

Options:
      --check
          Only report: this version, the newest, how this copy was installed, and whether it updates
          itself. Changes nothing

      --auto <on|off>
          Turn automatic updates on or off for this user on this machine. They start out on

          Possible values:
          - on:  Check once a day and update without being asked
          - off: Update only when asked to, with quark update

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark update
  quark update --check
  quark update --check --json
  quark update --auto off
```

## quark completion

Print a shell completion script

Prints a completion script for bash, zsh, fish, elvish or powershell on stdout.

```text
Usage: quark completion <SHELL>

Arguments:
  <SHELL>
          [possible values: bash, elvish, fish, powershell, zsh]

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark completion zsh > "${fpath[1]}/_quark"
  quark completion bash > /etc/bash_completion.d/quark
  quark completion fish > ~/.config/fish/completions/quark.fish
```

## quark explain

Print reference text built into the command. Without a topic, list the topics

Specs, compute units, queue reasons and what to do about each, exit codes, environment variables,
output and retries, policy, images, dashboards and worked examples. Topics have aliases: quark
explain cu works.

```text
Usage: quark explain [TOPIC]

Arguments:
  [TOPIC]


Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark explain
  quark explain job-spec
  quark explain exit-codes
  quark explain queue
```

## quark skills

Install the agent skills that ship with this command into Claude Code, Codex and Muse.

A skill teaches a coding agent how to use Quark. `install` writes the skills this binary carries
into each agent's skills directory, at user scope (the default) or project scope; running it again
changes nothing unless the shipped skill changed. A skill you edited after it was installed is kept
unless --force. Every command reports what it wrote.

```text
Usage: quark skills <COMMAND>

Commands:
  list       The shipped skills, and where each agent has them [alias: ls]
  show       Print a shipped skill's SKILL.md (or another of its files)
  install    Install or update skills. Idempotent
  uninstall  Remove skills this command installed
  help       Print this message or the help of the given subcommand(s)

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark skills list
  quark skills show quark
  quark skills install
  quark skills install claude codex --scope project
  quark skills uninstall claude
```

### quark skills list

The shipped skills, and where each agent has them

The skills this binary carries, and for each agent whether it has them: absent, current, outdated
(an older copy quark wrote) or modified (edited, or not written by quark).

```text
Usage: quark skills list [OPTIONS] [AGENT]...

Arguments:
  [AGENT]...
          Agents: claude, codex, muse. Default: those found on this machine

Options:
      --scope <SCOPE>
          Possible values:
          - user:    The agent's directory in your home
          - project: The project's directory (.claude/skills, .codex/skills, .muse/skills)

          [default: user]

      --project-dir <DIR>
          The project root for --scope project. Default: the current directory

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark skills list
  quark skills list claude --scope project --json
```

### quark skills show

Print a shipped skill's SKILL.md (or another of its files)

Prints a skill's SKILL.md, or another of its files, exactly as it ships.

```text
Usage: quark skills show <NAME> [FILE]

Arguments:
  <NAME>


  [FILE]
          A file of the skill other than SKILL.md

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark skills show quark
  quark skills show quark reference/jobs.md
```

### quark skills install

Install or update skills. Idempotent

Writes the skills into each agent's skills directory: those found on this machine, or the ones
named. Running it again changes nothing unless a skill changed. Copies edited since they were
installed are kept unless --force. Each row reports what was done: installed, updated, unchanged,
kept or replaced.

```text
Usage: quark skills install [OPTIONS] [AGENT]...

Arguments:
  [AGENT]...
          Agents: claude, codex, muse. Default: those found on this machine

Options:
      --scope <SCOPE>
          Possible values:
          - user:    The agent's directory in your home
          - project: The project's directory (.claude/skills, .codex/skills, .muse/skills)

          [default: user]

      --project-dir <DIR>
          The project root for --scope project. Default: the current directory

      --skill <NAME>
          Only this skill. Repeat for several. Default: all

      --force
          Overwrite (or remove) copies that were edited after they were installed

      --dry-run
          Report what would change without changing it

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark skills install
  quark skills install claude codex
  quark skills install --scope project --project-dir ~/work/train
  quark skills install --dry-run --json
```

### quark skills uninstall

Remove skills this command installed

Removes skills quark installed. Copies edited since they were installed are kept unless --force.

```text
Usage: quark skills uninstall [OPTIONS] [AGENT]...

Arguments:
  [AGENT]...
          Agents: claude, codex, muse. Default: those found on this machine

Options:
      --scope <SCOPE>
          Possible values:
          - user:    The agent's directory in your home
          - project: The project's directory (.claude/skills, .codex/skills, .muse/skills)

          [default: user]

      --project-dir <DIR>
          The project root for --scope project. Default: the current directory

      --skill <NAME>
          Only this skill. Repeat for several. Default: all

      --force
          Overwrite (or remove) copies that were edited after they were installed

      --dry-run
          Report what would change without changing it

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Examples:
  quark skills uninstall claude
  quark skills uninstall --skill quark --scope project
```
