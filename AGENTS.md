# AGENTS.md

Rules for agents and people working in this repository.

## Sign off; never add AI attribution

Every commit ends with a sign-off from **your own configured git identity**:

```
Signed-off-by: Your Name <you@example.com>
```

`git commit -s` appends it from `user.name` / `user.email`, which is the only
correct source. A sign-off is an attestation by the committer, so never copy
another contributor's line from an existing commit.

**No `Co-Authored-By` and no AI attribution footers in commit messages or pull
request descriptions.** Some agent harnesses add those trailers by default, so
check your message before committing. For Claude Code, `.claude/settings.json`
turns its trailers off for everyone working in this repository.

## This repository is public

Never commit secrets, tokens, kubeconfigs, real hostnames, IP addresses, email
addresses or the names of real people. Examples, fixtures and seeds use
invented names (`ada`, `grace`, `linus`) and `example.com`. Cluster-specific
values live outside the repository and are passed in at deploy time.

## Layout

| Path | What |
|---|---|
| `crates/quark-model` | Wire types shared by the server and the CLI. The API contract: change it deliberately. |
| `crates/quark-store` | SQLite persistence (sqlx). `migrations/` is the schema. |
| `crates/quark-sched` | Pure queue, admission and compute-unit logic. No I/O. |
| `crates/quark-kube` | The Kubernetes adapter behind the `Cluster` trait, plus a fake for tests. |
| `crates/quark-registry` | The in-house OCI registry (router, storage, GC, retention). |
| `crates/quark-gateway` | The reverse proxy in front of services and controls: routing by host, access, expiry. |
| `crates/quark-cloudflare` | The Cloudflare API client: tunnels, ingress rules, DNS records. |
| `crates/quark-observe` | Prometheus and Grafana: scrape targets, pushed metrics, query confinement, dashboards. |
| `crates/quark-server` | The control plane binary: API, auth, controllers, gateway, observability. |
| `crates/quark-cli` | The `quark` command. |
| `web/` | The dashboard (React, Vite, TypeScript, plain CSS). The UI kit is `web/src/ui`. |
| `web/docs-site` | The generator for the docs site the server serves at `/docs`, built from `docs/`. |
| `skills/` | Agent skills shipped with the CLI. |
| `deploy/` | Container image and Helm chart, plus the release scripts and the Homebrew formula template for the `quark` command. |
| `taste/` | Taste canvases the UI is built from. |
| `docs/` | The documentation, readable on GitHub and served at `/docs`: guides, architecture, API and CLI reference. `docs/nav.yaml` lists its pages; `docs/images` holds its screenshots. |

## Working agreements

- `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings` and
  `cargo test --workspace` pass before a change is called done. For the
  dashboard: `npm run typecheck`, `npm test` and `npm run build` in `web/`. The build also
  builds the docs site and fails on a broken link in `docs/`.
- A change to `quark-observe`, or to what the server does with Prometheus and
  Grafana, also passes the telemetry tests against the real images, which
  `cargo test --workspace` skips and CI runs. They need Docker:
  `QUARK_OBSERVE_DOCKER=1 cargo test -p quark-observe --test sidecars` and
  `QUARK_OBSERVE_DOCKER=1 cargo test -p quark-server --test observability`.
- A change to a type in `quark-model` or to a route is a contract change:
  update `docs/api.md`, the CLI and the dashboard client in the same change.
- Schema changes are new files in `crates/quark-store/migrations/`. Never edit
  a migration that has shipped.
- Quark builds every pod spec itself from its own job and service specs. Never
  pass user-supplied Kubernetes fields through to the cluster: the runtime
  class, host paths, privileged mode and host networking are tenant
  boundaries.
- Compute-unit accounting is derived from admitted resources and lifecycle
  timestamps, never from sampled usage.
- Always pass an explicit `--kubeconfig` or `--context` to `kubectl` and
  `helm`. Never rely on the machine's current context.
- Before UI work, read the canvas in `taste/rex`: its `:root` values, header
  rules and the pieces of the kinds the work needs. Components, motion and
  conventions come from `web/src/ui`; extend the kit rather than styling
  one-off elements in pages.
