# Module system

Status: **settled for V1** (extracted from the four CE modules: auth,
qrcodes, users, dashboard, plus the legacy-redirect module, and exercised
by the reference module `rust/modules/hello`). How to write one:
[writing-a-module.md](writing-a-module.md).

Modules are **compile-time** (Cargo crates + trait objects composed in a
binary), never runtime `.so` plugins: Rust has no stable ABI. The CE
binary composes the core module crates; the hosted binary composes the
same list plus the commercial module crates. That list difference is the
entire mechanism behind "CE is the core."

## The trait

```rust
pub trait Module: Send + Sync {
    fn name(&self) -> &'static str;                       // unique; migration + log id
    fn routes(&self) -> Router<AppState>;                 // behind session + TenantContext + CSRF
    fn public_routes(&self) -> Router<AppState> { .. }    // no auth stack (login, resolver)
    fn nav(&self) -> Vec<NavEntry> { vec![] }             // sidebar, optionally grouped
    fn migrations(&self) -> Migrations { none }           // SQL per backend
    fn depends_on(&self) -> &'static [&'static str] { &[] }          // must be listed earlier
    fn startup_check(&self, state: &AppState) -> Result<(), String> { Ok(()) }
}
```

What the real modules taught us:

- **`routes` vs `public_routes`** held up unchanged. It is the security
  boundary: the composer wraps only `routes()` in session-load ->
  `TenantContext` -> CSRF; a handler there cannot run unauthenticated. The
  resolver and login are public.
- **Per-module state is closure capture, not a trait feature.** `auth` keeps
  its login throttle in the module struct and captures it in handler
  closures; nothing else needed it. No `Module::state()` hook was added.
- **Nav needed grouping.** The PHP sidebar has collapsible trees, so
  `NavEntry::group(label, icon)` is part of the trait's data. Entries with
  the same group label render as one tree where the first sorts;
  `required_role` hides entries below a role. `badge("Pro")` adds a small
  pill. With `UI_LAYOUT=topnav` (`Config::layout`) the same entries render in
  a top bar instead of the sidebar: plain entries are links, groups are
  dropdowns, and entries marked `in_user_menu()` go in the user menu.
- **Hosted modules need services the core must not know about.** Instead of a
  field per feature on `AppState`, the binary registers typed services in
  `AppState::ext` (`Extensions`) and handlers take `Ext<T>`. Core crates
  never name hosted types.
- **Wiring mistakes should fail at boot.** `depends_on` (present and listed
  earlier, which also fixes migration order), unique names, and
  `startup_check` (e.g. "my service is registered") are verified by
  `qr_web::validate`, which `build` calls and panics on with a precise
  message.

## Shared state

```rust
#[derive(Clone)]
pub struct AppState {
    pub tenants: Arc<dyn TenantRepository>,   pub users: Arc<dyn UserRepository>,
    pub sessions: Arc<dyn SessionRepository>, pub remember: Arc<dyn RememberTokenRepository>,
    pub tokens: Arc<dyn AuthTokenRepository>,
    pub qrcodes: Arc<dyn QrcodeRepository>,   pub resolver: Arc<dyn ResolverRepository>,
    pub domains: Arc<dyn DomainRepository>,
    pub renderer: Arc<dyn QrRenderer>,        pub artifacts: Arc<dyn ArtifactStorage>,
    pub entitlements: Arc<dyn EntitlementsProvider>, // what each account may do (CE: AllowAll)
    pub mailer: Option<Arc<dyn Mailer>>,      // outgoing email (CE: None)
    pub geo: Option<Arc<dyn GeoLookup>>,      // IP -> country for scans (CE: None)
    pub config: Arc<Config>,
    pub ext: Extensions,                      // edition/module-specific services
}
```

Repositories are trait objects, so `AppState` is backend-agnostic: CE fills
it with SQLite, hosted with Postgres. `AppState` holds only what *every*
edition has; anything else goes in `ext`. Handlers get the acting user from
`AuthContext` / `PageContext` (built by the middleware), never from state.

## Composition

```rust
// qr-ce
fn modules() -> Vec<Box<dyn Module>> {
    vec![Box::new(AuthModule::default()), Box::new(QrcodesModule::default()),
         Box::new(UsersModule::default()), Box::new(DashboardModule::default()),
         Box::new(LegacyPhpModule::default())]
}
```

`qr_web::build(modules, state)`: validate the composition, merge every
`routes()` under the auth stack and every `public_routes()` without it,
collect and sort `nav()` by `(order, module name, label)`, and attach
state. Migrations are planned by `MigrationRunner::plan` (list order, then
version) and applied by the binary through its backend crate, so `qr-web`
stays free of sqlx. The hosted binary is the same call with its modules
appended and its services registered in `ext`.

Cross-cutting middleware (session, `TenantContext`, CSRF, security headers,
flash) belongs to the composer, never to a module.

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

## Still deferred (decided against building now)

- **Module-declared config sections.** A module that needs settings gets
  them through the service the binary builds and registers in `ext`; the
  binary owns its own configuration. Revisit if three modules want the same
  thing.
- **Runtime enable/disable.** Not a goal; composition is compile-time.
- **Host-based routing** (customer domains vs the platform domain). That is a
  hosted-tier contract and will be designed with `domains.md`; the
  `public_routes`/`routes` split is already the seam it will use.
