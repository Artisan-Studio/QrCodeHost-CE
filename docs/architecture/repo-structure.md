# Repository structure (open-core, two repos)

## Decision

Two repositories:

- **Public repo (AGPL-3.0)** — the core and the Community Edition. This
  is `qr-core`, the web app shell, the CE modules, the SQLite backend,
  the filesystem storage backend, and the CE binary. Everything needed
  to self-host a single-tenant instance lives here and is open source.
- **Private repo (proprietary)** — the hosted/commercial edition. The
  multi-tenant Postgres backend, object storage, the domain-linking
  module (gRPC client of the existing Rust domain service), billing,
  SSO, and the hosted binary. Depends on the public core as a versioned
  Cargo dependency.

The hosted binary is **CE's crates plus more** — this is the mechanism
that makes "CE is the core" literally true. There is no hosted
reimplementation of anything CE already does.

## Why AGPL for the public core

AGPL closes the "SaaS loophole": a competitor can't take the core, run
it as a rival hosted service, and keep their modifications private. They
either contribute back or negotiate a commercial license. The commercial
modules in the private repo are a separate work that depends on the core
through its public API; they are not a derivative that AGPL would compel
us to open (we are the copyright holder of both, so this is our call to
make regardless — but keeping the seam clean matters if we ever take
outside contributions to the core under a CLA).

## Crate split across the two repos

### Public repo (`qrcodehost`, AGPL)

```
qr-core/          # domain types + repository/storage traits + rendering.
                  #   Zero SQL. Tenancy-aware trait signatures.
                  #   Exposes a `test-support` feature (see below).
qr-web/           # axum app shell, HTMX/maud templates, module
                  #   composition, CSRF/session/flash middleware.
                  #   A library crate, consumed by both binaries.
qr-db-sqlite/      # repository trait impl, SQLite backend.
qr-storage-fs/     # ArtifactStorage impl, local filesystem.
modules/*          # the CE modules (qrcodes, users, dashboard, ...).
qr-ce/             # the CE binary: qr-web + CE modules + sqlite + fs.
```

### Private repo (`qrcodehost-hosted`, proprietary)

```
qr-db-postgres/    # repository trait impl, Postgres backend,
                   #   multi-tenant (scopes every query by tenant_id).
qr-storage-object/ # ArtifactStorage impl, S3-compatible.
modules/domain/    # BYOD domain linking; gRPC client (tonic) of the
                   #   existing Rust domain-management service.
modules/billing/   # etc.
qr-hosted/         # the hosted binary: qr-web + CE modules
                   #   + commercial modules + postgres + object.
```

Depends on the public crates by version from our own static Cargo
registry (a sparse index on GitHub Pages, published on every CE tag; see
[`../releasing.md`](../releasing.md)), not crates.io and not git. The
dependency direction is strictly one-way: **public never depends on
private.** A commercial module importing `qr-db-sqlite` (or vice versa)
is a build error, not a convention to remember.

## Consequence for the shared conformance suite

The repository-trait conformance tests must run against the Postgres
impl, which lives in the **private** repo. Rust's `tests/` directory is
not importable by other crates, so the generic conformance functions
cannot live there.

Instead they live in a public, importable module:

```
qr-core/src/test_support.rs   # pub, gated behind feature = "test-support"
                              #   generic fns: test_create_and_fetch<R: QrcodeRepository>(repo), ...
```

- Public repo: `qr-db-sqlite` dev-depends on `qr-core` with
  `features = ["test-support"]` and runs the suite against SQLite.
- Private repo: `qr-db-postgres` does the same against a testcontainers
  Postgres.

Both editions are therefore checked against the same behavioral
contract, even though the implementations live in different
repositories.

## What this means for scaffolding

We scaffold the **public** workspace first and build CE entirely within
it. The private workspace comes into existence only when we start the
hosted tier, and its first act is to depend on a tagged release of the
public core. Until then, the tenancy-aware trait signatures in
`qr-core` are exercised solely by the SQLite impl — which is fine; they
compile and are correct, they just have one consumer.
