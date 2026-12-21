# Releasing

A release of the `quark` command is a tag. Pushing `vX.Y.Z` starts the
[release workflow](../.github/workflows/release.yml), which builds the command for macOS and
Linux, publishes the builds as a GitHub Release, and points the Homebrew formula at them.
Installed copies find the release through its feed and
[update themselves](guide/cli.md#updating).

## What a release publishes

| file | what |
|---|---|
| `quark-X.Y.Z-aarch64-apple-darwin.tar.gz` | macOS on Apple silicon |
| `quark-X.Y.Z-x86_64-apple-darwin.tar.gz` | macOS on Intel |
| `quark-X.Y.Z-aarch64-unknown-linux-musl.tar.gz` | Linux on arm64, statically linked |
| `quark-X.Y.Z-x86_64-unknown-linux-musl.tar.gz` | Linux on x86-64, statically linked |
| `SHA256SUMS` | the SHA-256 of each tarball, in the form `sha256sum --check` reads |
| `latest.json` | the feed `quark update` reads |

Each tarball holds one file, the `quark` executable. The feed names the version and, for each
system, where its tarball is, its SHA-256 and its size:

```json
{
  "version": "0.2.0",
  "assets": {
    "aarch64-apple-darwin": {
      "url": "https://github.com/loopyreviews/quark/releases/download/v0.2.0/quark-0.2.0-aarch64-apple-darwin.tar.gz",
      "sha256": "the tarball's SHA-256, 64 hex digits",
      "size": 3984512
    }
  }
}
```

The command asks for it at
`https://github.com/loopyreviews/quark/releases/latest/download/latest.json`, which GitHub
answers with the file of the release it calls the latest. So the release marked latest is the one
every installed copy moves to, and a copy only ever moves to a higher version than its own.

## Cut a release

<!-- steps -->

1. **Set the version.** The server, the chart and the command share one version. Change it in
   three places, in one commit:

   - `version` under `[workspace.package]` in `Cargo.toml`; a build then updates `Cargo.lock`.
   - `version` and `appVersion` in `deploy/chart/Chart.yaml`.
   - `version=` in the "From a release" tab of the [quickstart](guide/getting-started.md).

   `deploy/release/check.sh` holds the chart's `appVersion` to the version, and a test holds the
   quickstart to it, so CI fails on a change that forgets either.

2. **Rehearse it, if the workflow or the build changed.** Start the Release workflow by hand
   from the Actions page. It builds everything and keeps the tarballs, `SHA256SUMS`,
   `latest.json` and the formula as artifacts of the run. Started by hand it publishes nothing.

3. **Tag the commit on `main`** once CI has passed on it, and push the tag:

   ```sh
   git switch main
   git pull --ff-only
   git tag -a v0.2.1 -m "quark 0.2.1"
   git push origin v0.2.1
   ```

   The tag has to be `v` and the version in `Cargo.toml`. With any other tag the workflow stops
   before it builds anything, and says which of the two to change.

4. **Check what came out.** The run's summary lists the checksums and links the release. An
   installed copy sees the release at once, and a Homebrew installation can take it a minute
   later, when the tap has the formula:

   ```sh
   quark update --check
   quark update
   ```

The same tag also starts the image workflow, which publishes the server's image under the tag's
name, `ghcr.io/loopyreviews/quark:v0.2.1`.

## What the workflow does

| job | what |
|---|---|
| Version | Reads the version from `Cargo.toml` and holds the tag to it. |
| Build | Builds `quark` for the four systems, checks that each build runs, says its version and, on Linux, is static, and packs it. |
| Checksums, feed and formula | Writes `SHA256SUMS` and `latest.json` with `deploy/release/assemble.sh`, and the formula with `deploy/homebrew/formula.sh`. |
| Publish the release | Creates the GitHub Release with its six files. The only job that may write to the repository. |
| Update the Homebrew tap | Pushes the formula to the tap. |

- **Nothing is replaced.** The workflow refuses a tag that already has a published release:
  installed copies and the formula hold its checksums. A release that turns out bad is followed
  by a new version, which is also the only thing that moves the copies that took it.
- **A run that failed** can have its failed jobs run again from its page. A run that stopped
  half way through publishing leaves a draft release behind, which the next attempt removes and
  makes again. Once the release is published, run only the jobs after it again.
- **Pre-releases.** A version with a suffix, such as `0.3.0-rc.1` tagged `v0.3.0-rc.1`, is
  published as a pre-release. GitHub does not call it the latest, so no copy updates to it, and
  the tap stays as it is.
- **A fix for an older line**, such as `0.2.5` when `0.3.0` is out, is published without becoming
  the latest, and stays out of the tap for the same reason.

`deploy/release/check.sh` checks the scripts without building anything: from made-up tarballs it
writes the checksums, the feed and the formula, and checks that they agree with each other. CI
runs it on every change, and `cargo test -p quark-cli --test release` reads the same feed with
the command's own code.

## The Homebrew tap

`brew install loopyreviews/quark/quark` reads the formula `Formula/quark.rb` in the repository
`loopyreviews/homebrew-quark`: Homebrew finds the tap `loopyreviews/quark` in the repository of
that owner named `homebrew-quark`. The formula is written for each release from
[`deploy/homebrew/quark.rb.in`](../deploy/homebrew/quark.rb.in) and pushed by the workflow's last
job. A change made to it in the tap is lost with the next release: change the template.

The job pushes over SSH with a deploy key, which can write to the tap and to nothing else. The
private half is this repository's Actions secret `HOMEBREW_TAP_DEPLOY_KEY`. Without the secret
the release is still published; the job says in a notice on the run that the tap was left alone.

### Set the tap up

Once, before the first release:

```sh
gh repo create loopyreviews/homebrew-quark --public --add-readme \
    --description "Homebrew tap for the quark command"
ssh-keygen -t ed25519 -N "" -C "quark release workflow" -f tap-key
gh repo deploy-key add tap-key.pub --repo loopyreviews/homebrew-quark --allow-write \
    --title "quark release workflow"
gh secret set HOMEBREW_TAP_DEPLOY_KEY --repo loopyreviews/quark < tap-key
rm tap-key tap-key.pub
```

The tap needs a first commit, which `--add-readme` makes, and the key needs write access. The
key has no passphrase, so keep it nowhere but in the secret.

### When the tap is behind

Until the tap has the new formula, `quark update` on a Homebrew installation says that Homebrew
still has the old version. If the job did not run, run it again from the release's run within
seven days, while the run still has the formula. After that, write the formula from the release's
checksums and push it to the tap yourself:

```sh
curl -fsSLO https://github.com/loopyreviews/quark/releases/download/v0.2.1/SHA256SUMS
deploy/homebrew/formula.sh 0.2.1 SHA256SUMS > ../homebrew-quark/Formula/quark.rb
```
