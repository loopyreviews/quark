# syntax=docker/dockerfile:1
FROM node:24-bookworm-slim AS dashboard
WORKDIR /src/web
# The dashboard reads the logo and icons from brand/, beside it, and the docs site its pages from
# docs/ and skills/, so all keep their places. CI has checked the docs' links to the rest of the
# repository, which is not in this context. A bind mount also works in source distributions
# without the dashboard.
RUN --mount=type=bind,target=/source --mount=type=cache,target=/root/.npm \
    if [ -f /source/web/package.json ]; then \
        cp -a /source/web/. . && cp -a /source/brand /source/docs /source/skills /src/ && \
        npm ci && QUARK_DOCS_REPO_LINKS=unchecked npm run build; \
    else mkdir dist; fi

# Separate the workspace manifests so a source edit keeps the dependency layer.
FROM rust:1-slim-bookworm AS manifests
WORKDIR /src
RUN --mount=type=bind,target=/source \
    cd /source && cp --parents Cargo.toml Cargo.lock crates/*/Cargo.toml /src && \
    for file in crates/*/src/main.rs crates/*/src/lib.rs crates/*/build.rs; do \
        [ -f "$file" ] || continue; \
        mkdir -p "/src/$(dirname "$file")" && echo 'fn main() {}' > "/src/$file"; \
    done

FROM rust:1-slim-bookworm AS build
ENV CARGO_BUILD_JOBS=4
WORKDIR /src
COPY --from=manifests /src/ .
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/usr/local/cargo/git,sharing=locked \
    cargo build --locked --release -p quark-server -p quark-cli && \
    for package in crates/*; do cargo clean --release -p "${package##*/}" || exit 1; done
COPY . .
COPY --from=dashboard /src/web/dist/ web/dist/
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/usr/local/cargo/git,sharing=locked \
    cargo build --locked --release -p quark-server -p quark-cli && \
    mkdir /out && cp target/release/quark-server /out/ && \
    if [ -f target/release/quark ]; then cp target/release/quark /out/; \
    else cp target/release/quark-cli /out/quark; fi

FROM gcr.io/distroless/cc-debian12:nonroot
ARG REVISION=unknown
ARG VERSION=dev
LABEL org.opencontainers.image.title="Quark" \
      org.opencontainers.image.description="Compute and job manager for Kubernetes" \
      org.opencontainers.image.source="https://github.com/breezyindustries/quark" \
      org.opencontainers.image.licenses="MIT" \
      org.opencontainers.image.revision=$REVISION \
      org.opencontainers.image.version=$VERSION
COPY --from=build /out/ /usr/local/bin/
USER 65532:65532
EXPOSE 8080 8081 8082
ENTRYPOINT ["/usr/local/bin/quark-server"]
