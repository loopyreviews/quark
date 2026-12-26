# Releasing

A release of the `quark` command is a tag. Pushing `vX.Y.Z` starts the
[release workflow](../.github/workflows/release.yml), which builds the command for macOS and
Linux and publishes the builds as a GitHub Release, with the Homebrew formula that installs them.
Installed copies find the release through its feed and
[update themselves](guide/cli.md#updating), and the Homebrew tap fetches the formula.

## What a release publishes

| file | what |
|---|---|
| `quark-X.Y.Z-aarch64-apple-darwin.tar.gz` | macOS on Apple silicon |
| `quark-X.Y.Z-x86_64-apple-darwin.tar.gz` | macOS on Intel |
| `quark-X.Y.Z-aarch64-unknown-linux-musl.tar.gz` | Linux on arm64, statically linked |
| `quark-X.Y.Z-x86_64-unknown-linux-musl.tar.gz` | Linux on x86-64, statically linked |
| `SHA256SUMS` | the SHA-256 of each tarball, in the form `sha256sum --check` reads |
| `latest.json` | the feed `quark update` reads |
| `quark.rb` | the Homebrew formula of this release, which the tap fetches |

Each tarball holds one file, the `quark` executable. The feed names the version and, for each
system, where its tarball is, its SHA-256 and its size:

```json
{
  "version": "0.2.0",
  "assets": {
    "aarch64-apple-darwin": {
      "url": "https://github.com/breezyindustries/quark/releases/download/v0.2.0/quark-0.2.0-aarch64-apple-darwin.tar.gz",
      "sha256": "the tarball's SHA-256, 64 hex digits",
      "size": 3984512
    }
  }
}
```

The command asks for it at
`https://github.com/breezyindustries/quark/releases/latest/download/latest.json`, which GitHub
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
   installed copy sees the release at once. A Homebrew installation sees it when the tap has
   fetched the formula, which it does every hour, and at once when its workflow is started:

   ```sh
   gh workflow run update.yml --repo breezyindustries/homebrew-quark
   quark update --check
   quark update
   ```

The same tag also starts the image workflow, which publishes the server's image under the tag's
name, `ghcr.io/breezyindustries/quark:v0.2.1`.

## What the workflow does

| job | what |
|---|---|
| Version | Reads the version from `Cargo.toml` and holds the tag to it. |
| Build | Builds `quark` for the four systems, checks that each build runs, says its version and, on Linux, is static, and packs it. |
| Checksums, feed and formula | Writes `SHA256SUMS` and `latest.json` with `deploy/release/assemble.sh`, and the formula with `deploy/homebrew/formula.sh`. |
| Publish the release | Creates the GitHub Release with its seven files. The only job that may write to the repository. |

- **Nothing is replaced.** The workflow refuses a tag that already has a published release:
  installed copies and the formula hold its checksums. A release that turns out bad is followed
  by a new version, which is also the only thing that moves the copies that took it.
- **A run that failed** can have its failed jobs run again from its page. A run that stopped
  half way through publishing leaves a draft release behind, which the next attempt removes and
  makes again.
- **A macOS build that gets no runner.** GitHub is at times short of Apple silicon runners. The
  build then waits, and is cancelled after a quarter of an hour with "The job was not acquired
  by Runner of type hosted". Run the failed jobs again. When that keeps happening, build on an
  Intel Mac for this release: set the repository variable `RELEASE_MACOS_RUNNER`, run the failed
  jobs again, which read it, and remove it once the release is out. `gh run list --workflow
  release.yml` gives the run's number.

  ```sh
  gh variable set RELEASE_MACOS_RUNNER --body macos-26-intel
  gh run rerun 1234567890 --failed
  gh variable delete RELEASE_MACOS_RUNNER
  ```

  An Intel Mac builds for Apple silicon but cannot run what it built, so that build is checked
  for its architecture only. Run it on a Mac with Apple silicon before telling anyone about the
  release.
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

`brew install breezyindustries/quark/quark` reads the formula `Formula/quark.rb` in the repository
`breezyindustries/homebrew-quark`: Homebrew finds the tap `breezyindustries/quark` in the repository of
that owner named `homebrew-quark`. The formula is written for each release from
[`deploy/homebrew/quark.rb.in`](../deploy/homebrew/quark.rb.in) and published with it as
`quark.rb`. A change made to it in the tap is lost with the next release: change the template.

The tap fetches the formula itself. Its workflow,
[`update.yml`](../deploy/homebrew/tap/update.yml), runs every hour and whenever it is started by
hand. It downloads `quark.rb` from the release GitHub calls the latest, checks that it is the
formula of a release and installs only that release's files, and commits it when it is for a
higher version than the tap has. So this repository holds no key to the tap, and a pre-release or
a fix for an older line never reaches it.

### Set the tap up

Once, before the first release, from a checkout of this repository:

```sh
gh repo create breezyindustries/homebrew-quark --public --clone \
    --description "Homebrew tap for the quark command"
mkdir -p homebrew-quark/.github/workflows
cp deploy/homebrew/tap/README.md homebrew-quark/
cp deploy/homebrew/tap/update.yml homebrew-quark/.github/workflows/
git -C homebrew-quark add .
git -C homebrew-quark commit -m "Set the tap up"
git -C homebrew-quark push -u origin HEAD
```

[`README.md`](../deploy/homebrew/tap/README.md) and
[`update.yml`](../deploy/homebrew/tap/update.yml) are the tap's own files. After a change to
either, copy it to the tap again.

### When the tap is behind

Until the tap has the new formula, `quark update` on a Homebrew installation says that Homebrew
still has the old version. Start the tap's workflow and read what its run says:

```sh
gh workflow run update.yml --repo breezyindustries/homebrew-quark
gh run list --repo breezyindustries/homebrew-quark --limit 1
```

GitHub turns a repository's scheduled workflows off after 60 days without activity in it, which
a tap sees when releases are further apart than that. Turn the workflow on again before starting
it:

```sh
gh workflow enable update.yml --repo breezyindustries/homebrew-quark
```

The formula can also be put there by hand, from a clone of the tap:

```sh
curl -fsSLo Formula/quark.rb https://github.com/breezyindustries/quark/releases/download/v0.2.1/quark.rb
git commit -m "quark 0.2.1" Formula/quark.rb
git push
```
