# Module system (provisional)

Status: **provisional.** This is the minimum convention needed so the
first vertical slice has somewhere to plug in. The *final* `Module`
trait is still extracted later from 2–3 real modules (the rule of three)
— do not treat the shapes here as frozen. They exist to be built
against and then refined.

Modules are **compile-time** (Cargo crates + trait objects composed in a
binary), never runtime `.so` plugins — Rust has no stable ABI. CE's
binary composes the core module crates; the hosted binary composes the
same list plus the commercial module crates. That list difference is the
entire mechanism behind "CE is the core."

## What a module contributes

```rust
// qr-web

pub trait Module: Send + Sync {
    /// Stable short name; used for logging, nav grouping, migration order.
    fn name(&self) -> &'static str;

    /// Authenticated-app routes, merged under the platform-domain router
    /// (session + CSRF + TenantContext middleware applied by the composer).
    fn routes(&self) -> Router<AppState>;

    /// Public, unauthenticated routes (e.g. the resolver). Mounted
    /// WITHOUT the auth/CSRF stack. Default: none.
    fn public_routes(&self) -> Router<AppState> { Router::new() }

    /// Sidebar entries this module contributes. Default: none.
    fn nav(&self) -> Vec<NavEntry> { Vec::new() }

    /// Migrations this module owns, per backend. The composer applies the
    /// set matching the active backend at startup. Default: none.
    fn migrations(&self) -> Migrations { Migrations::none() }
}
```

### Routes vs. public_routes

This split enforces the security boundary from `tenancy-and-auth.md`:
the authenticated app lives on the platform domain behind the full
middleware stack; the resolver is public and runs on customer domains
with no auth cookie in play. A module declares routes into whichever
group it belongs to. In the 1:1 port, the qrcodes module puts CRUD in
`routes()` and the scan/redirect endpoint in `public_routes()`.

### Migrations are per-backend, embedded as SQL

```rust
pub struct Migrations {
    pub sqlite: &'static [Migration],   // embedded .sql
    pub postgres: &'static [Migration], // embedded .sql
}
```

A core/CE module ships both sets (they are just SQL text, so the public
repo carries the Postgres SQL even though it doesn't depend on the
Postgres backend crate). A hosted-only module ships Postgres only. The
composer applies `migrations().for_backend(BACKEND)` in
composition-list order, then per-module version order — a deterministic
total order. Migrate-on-startup gives CE its single-binary "just run it"
UX.

## Shared state

```rust
#[derive(Clone)] // Arc-backed; cloned into every handler
pub struct AppState {
    pub tenants:  Arc<dyn TenantRepository>,
    pub users:    Arc<dyn UserRepository>,
    pub sessions: Arc<dyn SessionRepository>,
    pub remember: Arc<dyn RememberTokenRepository>,
    pub qrcodes:  Arc<dyn QrcodeRepository>,
    pub resolver: Arc<dyn ResolverRepository>,
    pub renderer: Arc<dyn QrRenderer>,
    pub artifacts: Arc<dyn ArtifactStorage>,
    pub config:   Arc<Config>,
}
```

The repositories are trait objects, so `AppState` is backend-agnostic:
the CE binary fills it with the SQLite impls, the hosted binary with the
Postgres impls. Handlers get `TenantContext` from a request extractor
(built by the middleware after the session loads), never by reaching
into `AppState` for the acting user.

> **Provisional caveat.** A single shared `AppState` holding every core
> repo means adding a core repo edits this struct. That is fine for the
> known V1 core, but it is exactly the kind of coupling the rule-of-three
> extraction should revisit — likely toward modules declaring their own
> state/repo needs. Not solving that now, on purpose.

## Composition

```rust
// qr-ce (the CE binary)
fn modules() -> Vec<Box<dyn Module>> {
    vec![
        Box::new(AuthModule::default()),
        Box::new(QrcodesModule::default()),
        Box::new(UsersModule::default()),
        Box::new(DashboardModule::default()),
    ]
}
```

```rust
// qr-web: the composer
pub async fn build(modules: Vec<Box<dyn Module>>, state: AppState) -> Router {
    // 1. migrations: collect per-backend sets, apply in order, on startup
    // 2. authenticated app router: merge every module.routes(),
    //    wrap with [session-load -> TenantContext -> CSRF] middleware
    // 3. public router: merge every module.public_routes(), NO auth stack
    // 4. nav: collect module.nav(), sort by (order, name), inject into
    //    the template context so the sidebar renders from live modules
    // 5. attach AppState
}
```

The hosted binary is the same `build(...)` call with the commercial
modules appended to the list — nothing about the composer changes.

### Cross-cutting middleware is the composer's job, not a module's

Session loading, `TenantContext` construction, and CSRF enforcement are
applied once by the composer around the authenticated router. Modules do
not each re-implement them. The auth module *provides* login/logout
routes and the session-issuing logic; the composer *applies* the
session-loading layer globally.

## Nav entry

```rust
pub struct NavEntry {
    pub label: String,
    pub href: String,
    pub icon: Option<String>,     // icon name for the template
    pub order: i32,
    pub required_role: Option<Role>, // entry hidden when the actor lacks it
}
```

Rendered into the AdminLTE-style sidebar from the live module list, so
removing a module from the composition list removes its nav with it — no
central menu file to keep in sync.

## Where modules live

Per `repo-structure.md`:

```
# public repo
modules/auth/        # login, logout, session issuing, remember-me
modules/qrcodes/     # dynamic + static CRUD (routes) + resolver (public_routes)
modules/users/       # user management (CE multi-user)
modules/dashboard/   # stats/charts landing page
qr-ce/               # composes the above + sqlite + fs

# private repo (later)
modules/domain/      # BYOD domains (gRPC); hosted-only
modules/billing/     # hosted-only
qr-hosted/           # composes CE modules + commercial + postgres + object
```

Each module is a crate depending on `qr-core` + `qr-web`. The binary
depends on the module crates and nothing else wires them together.

## Explicitly deferred (do not build yet)

- Module-declared **config sections** — V1 uses one central `Config`
  that modules read from.
- Module-declared **state/repo extensions** — V1 uses the shared
  `AppState` above.
- **Inter-module dependencies** beyond composition-list order.
- Runtime enable/disable — not a goal; composition is compile-time.
- The **final trait shape** — extracted once auth + qrcodes +
  users/dashboard exist as real modules, then this doc is rewritten from
  provisional to settled.

## First slice this unblocks

Auth module (login/logout against `SessionRepository`) + the qrcodes
module carrying one dynamic and one static type end-to-end through
axum/tokio/sqlx-sqlite/maud/HTMX. That slice exercises the composer,
both route groups, per-backend migrations, the repository trait against
real SQLite, and the renderer — i.e. every moving part of the stack —
before the remaining ~14 static builders and the users/dashboard modules
are ported.
