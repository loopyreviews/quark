//! Help text for commands whose arguments are shared or too small to carry it as doc comments.
//!
//! Several commands take the same argument struct (`job hold` and `job release` both take a
//! job), so their summaries, paragraphs and examples live here, keyed by command path, and are
//! laid onto the clap command before parsing. A doc comment on the command itself wins over a
//! summary here; the paragraph and examples are added only where the command has none.

use clap::Command;

/// `(path, summary, paragraph, examples)`. An empty summary keeps the command's own.
type Entry = (&'static str, &'static str, &'static str, &'static str);

const HELP: &[Entry] = &[
    // auth, whoami, token, profile
    (
        "auth status",
        "",
        "Asks the server who the token belongs to, and says where the server address and the token came from (a profile, QUARK_SERVER, QUARK_TOKEN). Exit 5 when no token is configured or the server refuses it.",
        "quark auth status\n  quark auth status --json",
    ),
    (
        "auth token",
        "",
        "Prints the token of the current profile (or QUARK_TOKEN) and nothing else, so it can be piped into another program. Exit 5 when there is none.",
        "quark auth token | docker login quark.example.com -u ada --password-stdin",
    ),
    (
        "whoami",
        "",
        "Prints the server and the profile the answer is about, your username and role, the policy that applies to you (role defaults with your overrides), what you have used this week and month against your limits, and the token's scopes and expiry.",
        "quark whoami\n  quark whoami --json",
    ),
    (
        "token list",
        "",
        "Shows each token's id, name, first characters, scopes, and when it was created, expires and was last used. Secrets are never shown again after a token is created.",
        "quark token list\n  quark token list --json",
    ),
    (
        "token create",
        "",
        "The secret is printed once; store it straight away. Creating a token needs a token with the admin scope, or the dashboard. A token never grants more than its user's policy.",
        "quark token create --name ci --scope read --scope write --expires-in 30d\n  quark token create --name pusher --scope registry --json",
    ),
    (
        "token delete",
        "",
        "Revoking takes effect at once: requests with the token are refused from then on. Revoking the token this command is using signs this machine out.",
        "quark token delete t-4kz7n2qf8m --yes",
    ),
    (
        "profile list",
        "",
        "One row per profile: its name, its server, who it is signed in as and whether it holds a token. The profile in use is marked with *. Tokens are never printed. With --json: {current, items}, where current is the name of the profile in use and each item is {name, server, username, current, signed_in}.",
        "quark profile list\n  quark profile list --json",
    ),
    (
        "profile current",
        "",
        "Prints the name of the profile commands use right now: --profile, then QUARK_PROFILE, then the one that quark profile use or the last sign-in made current. It is one bare line even through a pipe, to fit a shell prompt or a script; --json adds the server and who is signed in. Exit 6 when no profile is selected.",
        "quark profile current\n  quark profile current --json",
    ),
    (
        "profile use",
        "",
        "Later commands talk to this profile's server with its token, until another is chosen. --profile picks one for a single command instead, and QUARK_PROFILE for a shell.",
        "quark profile use staging",
    ),
    (
        "profile add",
        "",
        "Saves a server under a name without signing in. Sign in to it with quark auth login --profile NAME, or give an existing token on stdin with --token-stdin (it is checked before it is saved). Changing a profile's server forgets its token, since a token belongs to the server that issued it. quark auth login adds a profile by itself; this is for setting one up from a script, or under a name of your choosing.",
        "quark profile add staging --server https://quark.staging.example.com\n  printf '%s' \"$TOKEN\" | quark profile add ci --server https://quark.example.com --token-stdin --use",
    ),
    (
        "profile rename",
        "",
        "The profile keeps its server and its token. If it was the current profile it still is, under the new name. Refused with exit 7 when the new name is taken.",
        "quark profile rename example work",
    ),
    (
        "profile remove",
        "",
        "Removes the profile and the token saved with it from this machine. The token keeps working on the server; sign out with quark auth logout first, or revoke it with quark token delete, if it should not. Removing the current profile leaves no profile current, rather than moving you to another server: choose one with quark profile use.",
        "quark profile remove staging",
    ),
    // jobs
    (
        "job get",
        "",
        "Shows the job's state and why it is in it, its spec, where it runs, its attempts, its queue position while queued, and what it has cost in compute units.",
        "quark job get train\n  quark job get j-4kz7n2qf8m --json",
    ),
    (
        "job events",
        "What happened to a job, oldest first.",
        "Queued, admitted, scheduled, pulled, started, retried, preempted, finished: each event with its time and reason. Use it to see why a job waited or failed.",
        "quark job events train\n  quark job events j-4kz7n2qf8m --json",
    ),
    (
        "job hold",
        "Keep a queued job from starting.",
        "A held job keeps its place in the queue but is skipped until it is released. Its reason becomes held.",
        "quark job hold train\n  quark job hold j-4kz7n2qf8m",
    ),
    (
        "job release",
        "Let a held job start again.",
        "The job goes back to waiting its turn from the place it held.",
        "quark job release train",
    ),
    (
        "job retry",
        "",
        "Submits the job's spec again as a new job, which waits in the queue like any other. A failed or stopped stage also brings back stages that failed waiting for it. After success, retry any later successful stage separately. --dry-run estimates the new attempt instead; --wait waits for it to finish.",
        "quark job retry train\n  quark job retry j-4kz7n2qf8m --wait --timeout 2h\n  quark job retry train --dry-run",
    ),
    (
        "job priority",
        "",
        "Only queued jobs can change priority. Raising it past your policy's max_priority is refused with exit 3.",
        "",
    ),
    (
        "job after",
        "",
        "The job will not start until the jobs it comes after have finished (succeeded, unless its after_policy is finished). --clear removes every dependency. Only queued jobs can change.",
        "quark job after train prep\n  quark job after j-4kz7n2qf8m j-7hd2k9xw3p j-2mf8q1zr6t\n  quark job after train --clear",
    ),
    (
        "job delete",
        "",
        "Removes a finished job's record and logs. An unfinished job must be cancelled first. Its compute units stay in the usage figures.",
        "quark job delete train --yes",
    ),
    // services
    (
        "service list",
        "",
        "Your services, with state, replicas, rate, address and when a temporary one expires. --all shows everyone's (admins).",
        "quark service list\n  quark service list --state running --json",
    ),
    (
        "service get",
        "Show a service: spec, state, addresses and cost.",
        "Includes each replica's state, the private and public URLs, who may open them, and when a temporary service expires.",
        "quark service get demo\n  quark service get demo -o yaml",
    ),
    (
        "service logs",
        "",
        "Prints the logs of every replica, or one with --replica. --follow keeps streaming and reconnects when the stream drops.",
        "quark service logs demo --tail 200\n  quark service logs demo --follow --replica 1",
    ),
    (
        "service events",
        "What happened to a service, oldest first.",
        "Created, scaled, restarted, a replica crashed, exposed, extended, expired: each with its time and reason.",
        "quark service events demo",
    ),
    (
        "service scale",
        "",
        "Changes the number of replicas. Each replica is charged its rate. --dry-run shows the change and the estimate of the scaled service.",
        "quark service scale demo 3\n  quark service scale demo 0\n  quark service scale demo 4 --dry-run",
    ),
    (
        "service stop",
        "Stop a service's replicas and its charge, keeping its spec.",
        "A stopped service costs nothing and answers nothing. quark service start brings it back with the same spec and addresses.",
        "quark service stop demo",
    ),
    (
        "service start",
        "Start a stopped service again.",
        "It comes back with the spec and addresses it had. A temporary service gets a fresh lifetime.",
        "quark service start demo\n  quark service start demo && quark service wait demo",
    ),
    (
        "service restart",
        "Restart a service's replicas one after another.",
        "Replicas are replaced one at a time, so a service with more than one keeps answering. Use it after changing a secret it reads.",
        "quark service restart demo",
    ),
    (
        "service extend",
        "",
        "A temporary service is deleted when its lifetime runs out. This sets the expiry to the given time from now, within your policy's max_temporary_ttl.",
        "",
    ),
    (
        "service url",
        "",
        "Prints the service's addresses, one per line: any private gateway addresses and the public one if published. --public or --private picks one.",
        "quark service url demo\n  open \"$(quark service url demo --public)\"",
    ),
    (
        "service delete",
        "",
        "Stops the service and removes it, its addresses and its records. Volumes it mounted are kept.",
        "quark service delete demo --yes",
    ),
    // pipelines
    (
        "pipeline list",
        "List pipelines: the groups of work that quark apply created.",
        "Each pipeline with its state (running until every job finished), how many jobs and services it has, and what it has cost.",
        "quark pipeline list\n  quark pipeline list --json",
    ),
    (
        "pipeline get",
        "Show a pipeline and everything in it.",
        "Its jobs with their states and reasons, its services, dashboards and controls.",
        "quark pipeline get sweep\n  quark pipeline get sweep -o yaml",
    ),
    (
        "pipeline wait",
        "Wait until every job of a pipeline has finished.",
        "Exit 0 when all succeeded, 1 when one failed or was cancelled (the failed jobs are listed), 9 when --timeout passed first. Nothing is cancelled by a timeout.",
        "quark pipeline wait sweep --timeout 6h",
    ),
    (
        "pipeline cancel",
        "Cancel every unfinished job of a pipeline and stop its services.",
        "Finished jobs keep their results. Re-applying the manifest starts the pipeline again.",
        "quark pipeline cancel sweep --yes",
    ),
    (
        "pipeline delete",
        "Delete a finished pipeline and everything it created.",
        "Removes its jobs' records, its services, dashboards and controls. A pipeline with unfinished work must be cancelled first.",
        "quark pipeline delete sweep --yes",
    ),
    // images and registry
    (
        "image list",
        "",
        "Repositories with their tag count, size, and when they were last pushed and pulled.",
        "",
    ),
    (
        "image get",
        "",
        "Shows the repository's owner, tags, size, timestamps and the retention rule that prunes it.",
        "quark image get ada/train",
    ),
    (
        "image tags",
        "",
        "Each tag with its digest, size, platforms, when it was pushed, and how many queued or running workloads use it (a tag in use is never pruned). The reference column is what to write in a spec.",
        "quark image tags ada/train\n  quark image tags ada/train --json",
    ),
    (
        "image delete",
        "",
        "Deleting a tag removes the name; the layers go at the next garbage collection unless another tag uses them. A tag in use by a queued or running workload cannot be deleted.",
        "quark image delete ada/train:1 --yes\n  quark image delete ada/train --yes",
    ),
    (
        "registry status",
        "",
        "Repositories, tags and bytes stored, the platform's quota if any, and the last garbage collection.",
        "quark registry status",
    ),
    (
        "registry gc",
        "",
        "Applies retention rules and removes layers no tag references. Runs on a schedule anyway; this runs it now and prints what it removed. Admins only.",
        "quark registry gc --json",
    ),
    // secrets and volumes
    (
        "secret list",
        "List your secrets. Values are never shown.",
        "Each secret with its size and when it was last changed. Workloads get a secret through `secrets` in their spec (--secret NAME[:ENV]).",
        "quark secret list\n  quark secret list --json",
    ),
    (
        "secret set",
        "",
        "The value comes from stdin (the default), --from-file or --from-env, never from the command line, where it would land in shell history and process lists. One trailing newline is dropped unless --keep-newline. Running workloads see the new value after a restart.",
        "printf '%s' \"$HF_TOKEN\" | quark secret set hf-token\n  quark secret set tls-key --from-file key.pem --keep-newline\n  quark secret set api-key --from-env API_KEY",
    ),
    (
        "secret delete",
        "Delete a secret.",
        "Workloads that name it in their spec fail to start until it exists again.",
        "quark secret delete hf-token --yes",
    ),
    (
        "volume list",
        "List your volumes.",
        "Each volume with its size, the workloads using it, and when it was created. A volume is created the first time a spec mounts it and kept until deleted.",
        "quark volume list\n  quark volume list --json",
    ),
    (
        "volume delete",
        "",
        "Removes the volume and its data. A volume mounted by a queued or running workload cannot be deleted.",
        "quark volume delete data --yes",
    ),
    // dashboards, metrics, controls
    (
        "dashboard list",
        "List dashboards.",
        "Your dashboards and the platform's, with what they chart.",
        "quark dashboard list",
    ),
    (
        "dashboard get",
        "Show a dashboard's spec and addresses.",
        "With -o yaml the spec can be edited and given back to quark dashboard update -f.",
        "quark dashboard get train\n  quark dashboard get train -o yaml > train.yaml",
    ),
    (
        "dashboard create",
        "",
        "From a file (-f) or flags. Targets (--job, --service, --pipeline) scope the dashboard's queries; each --chart is title=...;query=...;kind;unit;legend;width (see quark explain dashboards). Include at least one chart.",
        "quark dashboard create --name loss --job train --chart 'title=Loss;query=train_loss{quark_id=\"$job\"}'\n  quark dashboard create -f dashboard.yaml",
    ),
    (
        "dashboard update",
        "",
        "Replaces the dashboard's spec with the file's. Start from quark dashboard get NAME -o yaml.",
        "quark dashboard update train -f train.yaml",
    ),
    (
        "dashboard url",
        "",
        "Prints the dashboard's address. --embed prints the address for embedding in another page.",
        "quark dashboard url train\n  quark dashboard url train --embed",
    ),
    (
        "dashboard delete",
        "Delete a dashboard.",
        "Removes the dashboard. The metrics it charted are kept.",
        "quark dashboard delete train --yes",
    ),
    (
        "metrics query",
        "",
        "Runs a PromQL query over the metrics you may see: your workloads' own metrics and the platform's figures about them. --since (default 1h) or --start/--end set the range; --step defaults to about a hundredth of it. --job, --service and --pipeline take your name for a thing (or its id) and let the query say $job, $service and $pipeline: the first two stand for the id, to match with quark_id.",
        "quark metrics query 'rate(steps_total[5m])' --since 2h\n  quark metrics query 'pod_memory_working_set_bytes{quark_id=\"$job\"}' --job train --start 2026-01-05T09:00:00Z --end 2026-01-05T12:00:00Z --json",
    ),
    (
        "control list",
        "List control pages.",
        "Each page with the jobs and services it controls, the actions it offers, its addresses and when it expires. Yours by default; --all shows everyone's to an admin.",
        "quark control list\n  quark control list --all",
    ),
    (
        "control get",
        "Show a control page.",
        "Its spec, addresses, access and expiry.",
        "quark control get demo -o yaml",
    ),
    (
        "control create",
        "",
        "A control page lets people who do not use Quark start, stop, restart or watch chosen jobs and services. Name targets with --job and --service; limit what it may do with --action. Access works as for services (quark explain service-spec).",
        "quark control create --name demo-control --service demo --action start --action stop --ttl 7d\n  quark control create --name sweep --job train --public --access password --password-secret demo-password",
    ),
    (
        "control url",
        "",
        "Prints the control page's addresses, one per line.",
        "quark control url demo",
    ),
    (
        "control delete",
        "Delete a control page.",
        "Removes the page. The jobs and services it controlled are not touched.",
        "quark control delete demo --yes",
    ),
    // integrations, nodes, capacity
    (
        "integration list",
        "List the domains services can be published under.",
        "Each integration with its domain, scope (yours or the platform's), status and how many hostnames it carries.",
        "quark integration list",
    ),
    (
        "integration get",
        "Show an integration.",
        "Its kind, domain, tunnel, whether Quark runs the tunnel's connector, its status and how many hostnames it carries.",
        "quark integration get int-4kz7n2qf8m",
    ),
    (
        "integration check",
        "",
        "Tests it again and prints the result: the token, the zone and the tunnel of a Cloudflare integration, and for every kind that a name under the domain leads to this Quark. Exit 1 when the integration does not work, with the reason.",
        "quark integration check int-4kz7n2qf8m",
    ),
    (
        "integration remove",
        "",
        "Removes the integration with the tunnel and the DNS records Quark created for it; a route made outside Quark is left alone. Refused while services are published through it.",
        "quark integration remove int-4kz7n2qf8m --yes",
    ),
    (
        "integration cloudflare",
        "",
        "",
        "printf '%s' \"$CF_TOKEN\" | quark integration cloudflare add --name main --account-id ACCOUNT --zone example.com",
    ),
    (
        "integration domain",
        "",
        "",
        "quark integration domain add --name main --domain apps.example.com --tunnel-token-file tunnel.token --platform",
    ),
    (
        "node list",
        "List the cluster's nodes.",
        "Each node with its pool, state, architecture, free and total resources, and the rate of what runs on it.",
        "quark node list\n  quark node list --json",
    ),
    (
        "node get",
        "Show a node.",
        "Capacity, what is allocatable, the reserve Quark keeps back, what other pods and Quark workloads hold, live usage, labels and the workloads on it.",
        "quark node get worker-1",
    ),
    (
        "node set",
        "",
        "Admins only. --schedulable false drains a node: running work stays, nothing new goes there. --pool moves it to another pool. The --reserve-* flags change what Quark keeps back for the machine; flags not given keep their values.",
        "quark node set worker-1 --schedulable false\n  quark node set worker-2 --pool gpu --reserve-cpu 2 --reserve-memory 8Gi",
    ),
    (
        "capacity",
        "",
        "Per pool: total, reserved, held and free resources, the rate in use, and the queued work waiting for room.",
        "quark capacity\n  quark capacity --json",
    ),
    // users
    (
        "user list",
        "List users.",
        "Each user with role, status, and when they were created and last seen.",
        "quark user list\n  quark user list --json",
    ),
    (
        "user get",
        "Show a user, their policy and overrides.",
        "Their role, status and the effective policy, with the fields overridden for them marked.",
        "quark user get grace",
    ),
    (
        "user create",
        "",
        "With --password-stdin the account is ready to use; without, an invite link is printed for the user to choose their password, and emailed to them when the server sends email and they have an address. The output says whether the email went; the link works either way. The role defaults to member.",
        "quark user create grace --email grace@example.com --role member\n  quark user create grace --email grace@example.com --no-email\n  printf '%s' \"$PASSWORD\" | quark user create linus --password-stdin",
    ),
    (
        "user update",
        "Change a user's email, display name or role.",
        "Users may change their own email and display name; the role is for admins.",
        "quark user update grace --role admin\n  quark user update grace --display-name 'Grace H.'",
    ),
    (
        "user disable",
        "",
        "A disabled user is signed out everywhere and refused at sign-in. Their queued and running work is stopped; their records stay.",
        "quark user disable linus --yes",
    ),
    (
        "user enable",
        "Let a disabled user sign in again.",
        "Their work does not come back by itself; they submit it again.",
        "quark user enable linus",
    ),
    (
        "user delete",
        "",
        "Refused while the user has unfinished work, unless --force, which cancels and removes it. Usage figures keep their history.",
        "quark user delete linus --yes\n  quark user delete linus --force --yes",
    ),
    (
        "user invite",
        "",
        "Prints a one-time link the user opens to choose a password, and emails it to them when the server sends email. Use it for a user created without one, or to reset a forgotten password. Earlier links stop working. The output says whether the email went.",
        "quark user invite grace\n  quark user invite grace --no-email --json",
    ),
    (
        "user directory",
        "",
        "Every user's username, display name and role, which everyone may see: use it to find names for --allow-user.",
        "quark user directory",
    ),
    (
        "user policy",
        "",
        "",
        "quark user policy get grace\n  quark user policy set grace --max-priority urgent --cu-weekly 1000",
    ),
    (
        "user avatar set",
        "Set a profile picture from a file.",
        "The file is sent as it is: a PNG, JPEG or WebP of at most 512 KiB, checked here and again by the server, which reads the kind from the file itself. It is shown round, so a square picture shows best; the dashboard can crop one. Prints the user afterwards.",
        "quark user avatar set ./me.png\n  quark user avatar set ./grace.webp --user grace",
    ),
    (
        "user avatar remove",
        "Remove a profile picture.",
        "People are drawn with their initials again. Removing a picture that is not there is not an error.",
        "quark user avatar remove --yes\n  quark user avatar remove --user grace --yes",
    ),
    (
        "user policy get",
        "",
        "Every field of the effective policy, and whether it comes from the role or is overridden for this user.",
        "quark user policy get grace\n  quark user policy get grace --json",
    ),
    // settings
    (
        "settings get",
        "Print the platform settings.",
        "Compute-unit weights, each role's default policy, queue behaviour and spec defaults, as YAML on a terminal.",
        "quark settings get\n  quark settings get --json",
    ),
    (
        "settings set",
        "",
        "Changes single settings by dotted path (values are read as YAML: numbers, true, lists), or replaces them all with -f. Every key on a path must exist, so a typo is refused. Admins only. --dry-run prints the result without saving it.",
        "quark settings set queue.backfill=false\n  quark settings set cu.gpu=8 roles.member.max_gpu=2\n  quark settings set -f settings.yaml --dry-run",
    ),
    (
        "settings edit",
        "",
        "Opens the settings as YAML in $VISUAL or $EDITOR and saves them when the editor exits. Needs a person at a terminal; scripts use quark settings set.",
        "quark settings edit\n  EDITOR=nano quark settings edit",
    ),
    (
        "settings email get",
        "",
        "Whether email is on, what it goes through, the from address and who set it. Secrets are never shown: only whether one is saved.",
        "quark settings email get\n  quark settings email get --json",
    ),
    (
        "settings email set",
        "",
        "Saves the email settings, sealed under the server's master key. Leaving out the secret keeps the one saved for the same provider. Refused when the server's environment configures email (QUARK_MAIL_*).",
        "quark settings email set ses --from 'Quark <noreply@example.com>' --region eu-west-1 --access-key-id AKIAIOSFODNN7EXAMPLE --secret-file ses.key\n  quark settings email set smtp --from noreply@example.com --host smtp.example.com --username quark --password-file smtp.pw",
    ),
    (
        "settings email set ses",
        "",
        "Sends through Amazon SES's SMTP interface (email-smtp.<region>.amazonaws.com). The identity of the from address must be verified in that region, and the IAM user needs ses:SendRawEmail on it. Quark derives the SMTP password from the secret access key; the key comes from --secret-file, --secret-env or --secret-stdin, never the command line.",
        "quark settings email set ses --from 'Quark <noreply@example.com>' --region eu-west-1 --access-key-id AKIAIOSFODNN7EXAMPLE --secret-file ses.key\n  quark settings email set ses --from noreply@example.com --region us-east-1 --access-key-id AKIAIOSFODNN7EXAMPLE --port 587 --secret-env SES_SECRET",
    ),
    (
        "settings email set smtp",
        "",
        "Sends through any SMTP server. --security is starttls (the default, on 587), tls (on 465) or none (port 25, only for a relay on a trusted network). The password comes from --password-file, --password-env or --password-stdin; with no username, Quark does not sign in.",
        "quark settings email set smtp --from noreply@example.com --host smtp.example.com --username quark --password-file smtp.pw\n  quark settings email set smtp --from noreply@example.com --host smtp.example.com --security tls",
    ),
    (
        "settings email test",
        "",
        "Sends a test email to your own address through the saved settings. When it fails, the mail server's answer is the error (exit 4); it is not retried.",
        "quark settings email test",
    ),
    (
        "settings email off",
        "",
        "Forgets the saved settings. Invites and resets still make links for an admin to pass on; forgotten-password requests are refused.",
        "quark settings email off --yes",
    ),
    // tools
    (
        "version",
        "",
        "The command's version, operating system and architecture, and the server's version when one is configured. --client does not ask the server.",
        "",
    ),
    (
        "completion",
        "",
        "Prints a completion script for bash, zsh, fish, elvish or powershell on stdout.",
        "",
    ),
    (
        "explain",
        "",
        "Specs, compute units, queue reasons and what to do about each, exit codes, environment variables, output and retries, policy, images, dashboards and worked examples. Topics have aliases: quark explain cu works.",
        "",
    ),
    // skills
    (
        "skills list",
        "",
        "The skills this binary carries, and for each agent whether it has them: absent, current, outdated (an older copy quark wrote) or modified (edited, or not written by quark).",
        "quark skills list\n  quark skills list claude --scope project --json",
    ),
    (
        "skills show",
        "",
        "Prints a skill's SKILL.md, or another of its files, exactly as it ships.",
        "quark skills show quark\n  quark skills show quark reference/jobs.md",
    ),
    (
        "skills install",
        "",
        "Writes the skills into each agent's skills directory: those found on this machine, or the ones named. Running it again changes nothing unless a skill changed. Copies edited since they were installed are kept unless --force. Each row reports what was done: installed, updated, unchanged, kept or replaced.",
        "quark skills install\n  quark skills install claude codex\n  quark skills install --scope project --project-dir ~/work/train\n  quark skills install --dry-run --json",
    ),
    (
        "skills uninstall",
        "",
        "Removes skills quark installed. Copies edited since they were installed are kept unless --force.",
        "quark skills uninstall claude\n  quark skills uninstall --skill quark --scope project",
    ),
];

/// Adds the table's text to the command tree.
pub fn apply(cmd: Command) -> Command {
    fill(cmd, "")
}

fn fill(mut cmd: Command, path: &str) -> Command {
    if let Some((_, summary, paragraph, examples)) = HELP.iter().find(|e| e.0 == path) {
        let about = cmd.get_about().map(|s| s.to_string()).unwrap_or_default();
        let about = if about.trim().is_empty() {
            summary.to_string()
        } else {
            about
        };
        if !about.is_empty() {
            cmd = cmd.about(about.clone());
        }
        let has_long = cmd
            .get_long_about()
            .is_some_and(|s| !s.to_string().trim().is_empty());
        if !paragraph.is_empty() && !has_long {
            cmd = cmd.long_about(format!("{about}\n\n{paragraph}"));
        }
        let has_examples = cmd
            .get_after_help()
            .is_some_and(|s| s.to_string().contains("Examples:"));
        if !examples.is_empty() && !has_examples {
            cmd = cmd.after_help(format!("Examples:\n  {examples}"));
        }
    }
    let names: Vec<String> = cmd
        .get_subcommands()
        .map(|s| s.get_name().to_string())
        .collect();
    for name in names {
        let sub_path = if path.is_empty() {
            name.clone()
        } else {
            format!("{path} {name}")
        };
        cmd = cmd.mut_subcommand(&name, |s| fill(s, &sub_path));
    }
    cmd
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_entry_names_a_command() {
        let root = crate::cli::command();
        for (path, ..) in HELP {
            let mut cmd = &root;
            for part in path.split(' ') {
                cmd = cmd
                    .find_subcommand(part)
                    .unwrap_or_else(|| panic!("no command {path}"));
            }
        }
    }
}
