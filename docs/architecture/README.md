# Architecture docs

This folder tracks the design of the Rust rewrite (Axum + Tokio + HTMX),
built so that the Community Edition (CE) *is* the core the hosted
("Pro"/hosted) tier extends — not a parallel fork.

Guiding principle: **one codebase, two editions.** CE ships the core
module crates. The hosted build compiles the same core plus additional
commercial module crates behind a Cargo feature. Nothing about a
"community fork" exists; there is only the core, and modules that are or
aren't included in a given build.

## Status

Design stage. No code has been written yet. Documents here are the
contract the implementation will be checked against.

## Documents

- [`storage-and-db.md`](./storage-and-db.md) — repository trait, the two
  backend implementations (SQLite for CE, Postgres for hosted), tenancy
  shape, and image/QR artifact storage.
- `module-system.md` — *planned.* The `Module` trait: what a module
  contributes (routes, per-backend migrations, nav, config, lifecycle),
  and how CE-core vs. commercial modules are composed at compile time.
  To be written after 2–3 real modules exist, so the trait is extracted
  from working code rather than guessed upfront.
- `resolver.md` — *planned.* The public scan/redirect path: how
  `(host, identifier) -> target` resolution works in CE (same binary) vs.
  hosted (possibly a separate service), both calling into the same core.
- `auth.md` — *planned.* `AuthProvider` seam: CE cookie sessions now,
  hosted SSO/API-keys later, without touching core.

## Non-goals (for now)

- No gRPC / domain-management integration contract yet — that belongs to
  the hosted tier and is deliberately deferred until the core exists and
  the module system is proven.
- No decision on packaging format for the hosted build (binary feature
  flags vs. separate crate graph) beyond "it's a Cargo feature, not a
  runtime plugin" — Rust has no stable ABI, so modules are compile-time,
  not dynamically loaded `.so` files.
