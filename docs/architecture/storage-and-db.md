# Storage and database design

## Decision

- **Community Edition (CE):** SQLite, bundled (`libsqlite3-sys` with the
  `bundled` feature), no external DB dependency. CE distributes as a
  single binary plus a data directory.
- **Hosted edition:** PostgreSQL. Multi-tenant, scoped by `tenant_id`
  (shared database + tenant column, not database-per-tenant).

Rationale: CE's single-binary self-host story is a real adoption lever
(no Apache/MySQL/Docker sprawl like the current PHP app). Hosted needs
Postgres for concurrent multi-tenant write load and the richer
operational tooling. The two are reconciled through one repository
trait with two independent backend implementations — not through
dual-dialect SQL.

## The core rule: no SQL in `qr-core`

`qr-core` defines repository traits as plain async Rust methods with no
knowledge of SQL, sqlx, or any specific database. Example shape (names
illustrative, not final):

```rust
#[async_trait]
pub trait QrcodeRepository: Send + Sync {
    async fn create(&self, ctx: &TenantContext, new: NewQrcode) -> Result<Qrcode>;
    async fn get_by_identifier(&self, ctx: &TenantContext, identifier: &str) -> Result<Option<Qrcode>>;
    async fn increment_scan(&self, ctx: &TenantContext, identifier: &str) -> Result<()>;
    async fn list(&self, ctx: &TenantContext, page: Pagination) -> Result<Page<Qrcode>>;
    async fn update(&self, ctx: &TenantContext, id: QrcodeId, patch: QrcodePatch) -> Result<Qrcode>;
    async fn delete(&self, ctx: &TenantContext, id: QrcodeId) -> Result<()>;
}
```

~15–20 methods total across the app's repositories (qrcodes, users,
sessions). Every method takes a `&TenantContext`.

sqlx's `query!`/`query_as!` macros bind to one database at compile time
— this is *why* dual-dialect SQL inside a shared crate is a trap to
avoid, not just a style preference. The fix is structural: each backend
gets its own crate that owns its own SQL, its own migrations, and its
own sqlx target.

## Crate layout

The crates are split across two repositories (see
[`repo-structure.md`](./repo-structure.md)). The SQLite/filesystem
backends are public (CE); the Postgres/object backends are private
(hosted).

```
# public repo (AGPL)
qr-core/            # domain types + repository traits. Zero SQL. Zero sqlx.
qr-db-sqlite/        # impl of the repository traits, backend = SQLite. Used by CE.
qr-storage-fs/       # Storage trait impl, local filesystem. Used by CE.

# private repo (proprietary), depends on a pinned qr-core
qr-db-postgres/      # impl of the repository traits, backend = Postgres. Used by hosted.
qr-storage-object/   # Storage trait impl, S3-compatible object storage. Used by hosted.
```

CE's binary depends on `qr-db-sqlite` + `qr-storage-fs`. The hosted
binary depends on `qr-db-postgres` + `qr-storage-object`. Both depend on
the same `qr-core`. Neither backend crate depends on the other, and the
dependency direction between repos is strictly one-way: public never
depends on private.

## Conformance, not duplication

Because both backends implement the same trait, a single test suite
runs against both. Since the Postgres impl lives in the private repo and
Rust's `tests/` dir is not importable across crates, the generic
conformance functions live in a `pub`, feature-gated module in
`qr-core` (see [`repo-structure.md`](./repo-structure.md)):

```
qr-core/src/test_support.rs         # pub, feature = "test-support"; generic fns like
                                    #   fn test_create_and_fetch<R: QrcodeRepository>(repo: R)
qr-db-sqlite/tests/conformance.rs   # (public repo) runs the suite against in-memory SQLite
qr-db-postgres/tests/conformance.rs # (private repo) runs the suite against testcontainers Postgres
```

This is what keeps "two backends" cheap instead of "two implementations
that silently drift." If SQLite and Postgres ever disagree on behavior
(e.g. `NULL` ordering, case sensitivity on a `LIKE` search), the
conformance suite is where that surfaces — write the test before fixing
either backend.

## Tenancy: shaped into the trait now, inert in CE

`TenantContext` is a parameter (or ambient request extension) on every
repository and storage method from day one, even though:

- CE's SQLite implementation has exactly one tenant, always, and can
  ignore the field (or assert it's the sentinel "default" tenant).
- Hosted's Postgres implementation uses it to scope every query
  (`WHERE tenant_id = $1`, enforced at the repository layer, not left to
  callers to remember).

This is the one piece of hosted-shaped plumbing pulled forward into the
CE design. Retrofitting tenant scoping onto every query later is the
expensive version of this problem; threading an ambient context that's
a no-op in CE is nearly free now.

`TenantContext` lives in `qr-core`. It is not a hosted-only type.

## Storage: the DB row is the source of truth, not the file

The current PHP app persists rendered QR images as files on disk and
keys logic off filenames (`rename()`/`unlink()` on user-influenced
paths). That is the direct cause of the path-traversal and
filename-collision bugs found in the security review of the PHP code.

In the rewrite:

- The database row (identifier, content, options: size/ecc/colors/
  format) is the only source of truth.
- Rendered QR images are a **derived, cacheable artifact**, not
  authoritative state. Rendering is microseconds — on-demand generation
  with a cache is simpler and safer than persisted-file bookkeeping.
- The `Storage` trait exists for *caching* rendered artifacts (and for
  static-type outputs like `.ics` files), not for being the record of
  what a QR code is.

```rust
#[async_trait]
pub trait ArtifactStorage: Send + Sync {
    async fn get_cached(&self, ctx: &TenantContext, key: &ArtifactKey) -> Result<Option<Bytes>>;
    async fn put_cached(&self, ctx: &TenantContext, key: &ArtifactKey, bytes: Bytes) -> Result<()>;
}
```

- CE (`qr-storage-fs`): cache directory under the data dir, keyed by a
  hash of (identifier + render options), no user-controlled path
  components.
- Hosted (`qr-storage-object`): S3-compatible bucket, per-tenant prefix
  derived from `TenantContext`, same key scheme.

This removes an entire bug class by construction — there is no
filename derived from user input anywhere in the path.

## Migrations are per-backend, owned by the module

Each module (see `module-system.md`, planned) that needs schema ships
migrations per backend it supports:

```
modules/qrcodes/migrations/sqlite/...
modules/qrcodes/migrations/postgres/...
```

A CE/core module ships both. A hosted-only module (e.g. domain linking)
ships Postgres migrations only — and depending on `qr-db-sqlite` from a
hosted-only module would be a build error, not a convention to remember.

## Open questions (not blocking CE core work)

- Exact `ArtifactKey` shape (hash of what, exactly — render options
  versioning if the renderer changes defaults).
- Whether session storage (auth) lives behind the same repository
  pattern or is treated separately — likely its own small trait,
  deferred to `auth.md`.
- musl static linking for CE binary distribution — desirable, not
  decided.
