# quark-registry

Open one `Registry` in a dedicated subdirectory of the persistent data volume.
Share clones of it between the API, job admission and maintenance. Merge
`registry.router()` at the root of the Axum application. The router owns
`/v2`, `/v2/` and the paths below them. Preserve authorization, range and
location headers through the proxy. Exempt these routes from JSON body caps,
compression and short API timeouts. Serve through TLS outside local development.

## Host responsibilities

- Implement `Authenticator` over the token store. Check the registry scope,
  account status, expiry and Basic username. Return `Ok(None)` for invalid
  credentials and `Err(Error::Unavailable)` when verification is unavailable.
  Set `Identity.push` and `Identity.delete` independently. Both are false for a
  pull credential. Set `token_name` to an audit label only. The optional
  `changed` callback runs after publication or deletion, once per object.
- Implement `Policy` over effective byte limits and unfinished workloads.
  Count references by their bare tag or digest within the full repository
  path. Override `tag_usage` to count each workload once when tracking both
  its original tag and its resolved digest. Policy
  calls can run inside a registry transaction. Avoid reentering the registry.
- Authorize management calls in the host. Only the distribution router checks
  credentials. Use `resolve` at admission and persist the digest with the
  workload. A successful resolution refreshes its grace period. The workload
  store owns the long-term pin. Coordinate admission with explicit deletes
  in the host if they must be atomic across the two databases.
- Schedule `gc()` for retention followed by collection. To run the two phases
  separately, use `run_retention()` and `garbage_collect()`. Defaults are one
  hour of grace and 24 hours of upload inactivity. Repository rules fall back
  to `Config::retention`. No background task runs automatically.

## Accounting and compatibility

The registry supports SHA-256, Docker schema 2 and OCI images and indexes.
Manifests are limited to 8 MiB. Downloads support a single byte range.
Multiple ranges receive the full representation. The server accepts up to
32 simultaneous POST, PATCH and PUT requests. Busy clients receive HTTP 429.

`usage()` counts published blob bytes once across the volume. `owner_usage()`
charges each digest once per owner until its last repository link disappears.
Repository and tag summaries count unique config and layer bytes reachable
from their tags, including nested indexes. Quotas apply to blob content.
Acknowledged staging bytes have a separate ceiling equal to the owner limit.
Allow volume headroom for in-flight requests, SQLite, manifests and its WAL.
Back up the database and both file directories as one consistent snapshot.

## Local checks

The standalone example reads comma-separated username and token pairs from
`QUARK_USERS`. The first user is an administrator. Use throwaway tokens.

```sh
export CARGO_BUILD_JOBS=4
export QUARK_USERS="ada:$(openssl rand -hex 24)"
cargo run -p quark-registry --example standalone -- --data "$(mktemp -d)" --listen localhost:5100
```

For the upstream distribution-spec v1.1.1 Go suite, build the test binary
with `go test -c` in its conformance directory. Set `OCI_ROOT_URL` to the
example URL, `OCI_USERNAME` and `OCI_PASSWORD` to the example credentials,
`OCI_NAMESPACE=ada/suite`, `OCI_CROSSMOUNT_NAMESPACE=ada/other` and
`OCI_AUTOMATIC_CROSSMOUNT=0`. Enable all four `OCI_TEST_*` workflows.
Use fresh repository names on every run.
