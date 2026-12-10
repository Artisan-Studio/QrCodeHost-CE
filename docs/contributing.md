# Working on the code

## Setup

You need a Rust toolchain at least as new as the workspace's
`rust-version` (1.97); `rust-toolchain.toml` selects stable with `rustfmt`
and `clippy`. SQLite is bundled, so the only system requirement is a C
compiler. Building never fetches from our registry: inside the workspace,
the crates depend on each other by path.

```sh
cargo build --workspace
```

## Run the app

```sh
ADMIN_USERNAME=admin ADMIN_PASSWORD='a-long-password' DATA_DIR=./data \
cargo run -p qr-ce
# http://localhost:8080
```

`ADMIN_*` only seed the first Super user, so they can be dropped once
`./data` exists. All settings are in the
[user guide](https://qrcrate.artisanstudio.net/#config).

## Test

What the release workflow runs, and what every change must pass:

```sh
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
```

Also run `cargo fmt`. Useful narrower runs:

- `cargo test -p qr-ce`: the whole app in-process, on a temporary SQLite
  database.
- `cargo test -p qr-db-sqlite`: the backend, including the shared
  repository conformance suite (`qr_core::test_support`). EE's Postgres
  backend runs the same suite, see
  [Supporting the hosted edition](hosted-edition.md).
- `cargo test -p qr-import --features qr-core/test-support`: the PHP
  importer; its MySQL test runs only with `QR_IMPORT_TEST_MYSQL_URL` set
  (see `qr-import/README.md`).

To preview the docs site: `python3 scripts/build-site.py /tmp/site` (needs
mdBook 0.5), then serve `/tmp/site`. See [Releasing](releasing.md).

## Where a change goes

| You are changing | Put it in |
|---|---|
| A domain type, or something every backend must do | `qr-core` (trait + conformance test), then `qr-db-sqlite` |
| How pages are wrapped (sessions, CSRF, layout, nav) | `qr-web` |
| A feature of the panel | the module that owns it under `modules/`, or a new module ([Writing a module](architecture/writing-a-module.md)) |
| SQLite only (queries, schema) | `qr-db-sqlite` |
| Which modules and backends CE runs with, CE-only behaviour | `qr-ce` |
| User-facing docs | `documentation/index.html` |
| Developer docs | `docs/` (add new pages to `SUMMARY.md`) |

Before changing anything in `qr-core`, `qr-web`, a module or the schema,
read [Supporting the hosted edition](hosted-edition.md): those crates are
also EE's, and some changes will be rejected for that reason alone.

## Before a change is merged

- Tests and clippy pass, as above.
- New behaviour has a test. A new or changed repository behaviour has a
  conformance test in `qr_core::test_support`, not only a SQLite test.
- Schema changes are new migrations; a released migration is never
  edited. Migrations are recorded by version and never run twice, so an
  edit would not reach existing databases.
- Docs that describe the change are updated in the same change.
- Do not bump versions in a feature change: releases do that with
  `scripts/release-version.py` (see [Releasing](releasing.md)).
