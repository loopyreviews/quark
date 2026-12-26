# Quickstart

From nothing to a finished job on Quark in a few minutes: install the `quark` command, sign in,
and run something small. You need the address of a Quark server and an account on it; an admin
gives you an invite link.

<!-- steps -->

1. **Install the command.** Homebrew installs it on macOS and Linux. Without Homebrew, unpack a
   release, build it from source, or on Linux copy it out of the server's image, and put `quark`
   on your `PATH`:

   <!-- tabs -->

   ```sh title="Homebrew"
   brew install breezyindustries/quark/quark
   ```

   ```sh title="From a release"
   # The newest version is at https://github.com/breezyindustries/quark/releases/latest
   version=0.2.1
   # Or x86_64-apple-darwin, aarch64-unknown-linux-musl, x86_64-unknown-linux-musl.
   target=aarch64-apple-darwin
   # Any directory of yours that is on your PATH.
   dir=~/.local/bin
   mkdir -p "$dir"
   curl -fsSL "https://github.com/breezyindustries/quark/releases/download/v$version/quark-$version-$target.tar.gz" \
       | tar -xzf - -C "$dir" quark
   ```

   ```sh title="From source"
   cargo install --locked --git https://github.com/breezyindustries/quark quark-cli
   ```

   ```sh title="From the image (Linux)"
   docker create --name quark-cli ghcr.io/breezyindustries/quark:latest
   docker cp quark-cli:/usr/local/bin/quark ./quark
   docker rm quark-cli
   ```

   Check it:

   ```sh
   quark version --client
   ```

   Installed with Homebrew or from a release, the command
   [keeps itself up to date](cli.md#updating).

2. **Sign in.** Open your invite link to set a password, then sign in from the command:

   ```sh
   quark auth login --server https://quark.example.com
   ```

   This opens your browser, shows a short code, and saves a token once you confirm it. The token
   is kept in a file only you can read, as a profile named after the server; `quark auth status`
   shows which server and user you are on. The same account signs in to the dashboard, and
   signing in to [another server](cli.md#more-than-one-server) adds a profile without touching
   this one.

   <picture>
     <source media="(prefers-color-scheme: dark)" srcset="../images/screens/signin-dark.webp">
     <img alt="The dashboard's sign-in page" src="../images/screens/signin-light.webp">
   </picture>

3. **Check everything.** `doctor` checks the configuration, the server, your token, the clock
   and the registry login. `whoami` shows your role, your limits, and the compute units you have
   used this week and this month.

   ```sh
   quark doctor
   quark whoami
   ```

4. **Estimate a job.** Ask what a job would cost and when it would start, before submitting it.
   Here one core for at most ten minutes: 1 CU per hour, so at most 0.17 CU.

   ```sh
   quark estimate --name hello --image docker.io/library/python:3.12-slim --cpu 1 --memory 512Mi \
       --max-runtime 10m
   ```

5. **Run it.** `--wait` waits for the job to finish and exits non-zero if it failed.

   ```sh
   quark job submit --name hello --image docker.io/library/python:3.12-slim --cpu 1 \
       --memory 512Mi --max-runtime 10m --wait -- python -c 'print("hello from Quark")'
   quark job logs hello
   ```

   `quark jobs` lists your jobs and `quark queue` shows what runs and what waits. The dashboard
   shows the same job with its log.

   <picture>
     <source media="(prefers-color-scheme: dark)" srcset="../images/screens/job-logs-dark.webp">
     <img alt="A job's page in the dashboard, its log following the newest line" src="../images/screens/job-logs-light.webp">
   </picture>

6. **Hand it to your coding agent.** This installs Quark's skills into Claude Code, Codex and
   Muse, wherever they are found on this machine. Your agent then knows how to size, estimate,
   submit and share work on Quark, and how to stay inside your limits.

   ```sh
   quark skills install
   ```

## Next

<!-- cards -->

- [Jobs](jobs.md): size, submit and watch real work.
- [Services](services.md): run something with a URL and share it.
- [Pipelines](pipelines.md): several jobs, services and dashboards from one file.
- [The CLI](cli.md): profiles for several servers, JSON output, exit codes and dry runs.
