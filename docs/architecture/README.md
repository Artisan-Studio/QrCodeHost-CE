# Architecture docs

This folder tracks the design of the Rust rewrite (Axum + Tokio + HTMX),
built so that the Community Edition (CE) *is* the core the hosted
("Pro"/hosted) tier extends — not a parallel fork.

Guiding principle: **one core, two editions, two repos.** The public
repo (AGPL) holds the core and the CE build. The private repo holds the
commercial modules and the hosted build, which is CE's crates plus more.
Nothing about a "community fork" exists; there is only the core, and
modules that are or aren't included in a given build. See
[`repo-structure.md`](./repo-structure.md).

## Status

The Community Edition is implemented: the crates in this repository follow
these documents. Pages marked *plan* or *planned* describe work that has
not been done yet.

## Documents

- [`repo-structure.md`](./repo-structure.md) — the two-repo open-core
  layout: which crates are public (AGPL/CE) vs. private (proprietary/
  hosted), the one-way dependency rule, AGPL rationale, and how the
  shared conformance suite spans both repos.
- [`storage-and-db.md`](./storage-and-db.md) — repository trait, the two
  backend implementations (SQLite for CE, Postgres for hosted), tenancy
  shape, and image/QR artifact storage.
- [`tenancy-and-auth.md`](./tenancy-and-auth.md) — tenants, users,
  roles, ownership, and load-balancer-safe server-side sessions. The
  largest net-new surface vs. the PHP app. Also records where the
  security-review fixes land.
- [`qrcode-domain-model.md`](./qrcode-domain-model.md) — the QR codes
  themselves: the dynamic/static split as one aggregate, the ~15 static
  content types, render options, the renderer seam, derived/cached
  images, and scan tracking.
- [`module-system.md`](./module-system.md) — *settled for V1.* The `Module`
  trait (routes vs. public_routes, grouped nav, per-backend migrations,
  `depends_on`, `startup_check`), shared `AppState` plus the `Extensions`
  service registry for edition-specific services, and compile-time
  composition. Extracted from the four CE modules.
- [`hosted-plan.md`](./hosted-plan.md) — *plan.* Every change the hosted
  edition needs (public seams vs private modules), in phases, with the
  open decisions. Pricing rationale: [`../business/how-not-to-be-evil.md`](../business/how-not-to-be-evil.md).
- [`writing-a-module.md`](./writing-a-module.md) — step-by-step guide, with
  `rust/modules/hello` as the tested reference module.
- `resolver.md` — *planned.* The public scan/redirect path: how
  `(host, identifier) -> target` resolution works in CE (same binary) vs.
  hosted (possibly a separate service), both calling into the same core.
- `domains.md` — *planned.* Custom/linked domain verification (the TXT
  record flow), certificate issuance, and the gRPC call to the existing
  Rust domain-management service. The storage shape is already defined
  in `tenancy-and-auth.md`; this covers the mechanics.

## Non-goals (for now)

- No gRPC / domain-management integration contract yet — that belongs to
  the hosted tier and is deliberately deferred until the core exists and
  the module system is proven.
- No decision on packaging format for the hosted build (binary feature
  flags vs. separate crate graph) beyond "it's a Cargo feature, not a
  runtime plugin" — Rust has no stable ABI, so modules are compile-time,
  not dynamically loaded `.so` files.
